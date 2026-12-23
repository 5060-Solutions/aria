/// Resolve a caller-supplied path and confirm it is inside `base`.
///
/// The webview is not trusted: a compromised renderer can invoke any command
/// with any argument, and these paths reach `std::fs::write` and
/// `std::process::Command`. `open` on macOS launches an arbitrary `.app`, so an
/// unconfined path turned an XSS into code execution.
///
/// Canonicalizes both sides first — comparing the raw strings would be
/// defeated by `..`, a symlink, or a `.` component.
pub(crate) fn confine_to(
    base: &std::path::Path,
    candidate: &str,
) -> Result<std::path::PathBuf, String> {
    let base = base
        .canonicalize()
        .map_err(|e| format!("Recordings directory unavailable: {e}"))?;
    let resolved = std::path::Path::new(candidate)
        .canonicalize()
        .map_err(|_| "Recording file not found".to_string())?;
    if !resolved.starts_with(&base) {
        return Err("Path is outside the recordings directory".to_string());
    }
    Ok(resolved)
}

/// The one directory recordings may be read from or written to.
pub(crate) fn recordings_root(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|d| d.join("recordings"))
        .map_err(|e| format!("Failed to get app data dir: {e}"))
}

/// Ask the user where to save an export, and return the path they chose.
///
/// The dialog is opened here rather than in the webview so the destination
/// never crosses the IPC boundary. The export commands used to take a `path`
/// argument, which let a compromised renderer write partly caller-controlled
/// content to any file the user can write — `~/.zshenv`, a LaunchAgent.
/// `title` and `filter_name` are display strings only, so the UI can still
/// translate them.
async fn ask_save_path(
    app: &tauri::AppHandle,
    title: Option<String>,
    default_name: String,
    filter_name: Option<String>,
    extension: &str,
) -> Option<std::path::PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file().set_file_name(default_name).add_filter(
        filter_name.unwrap_or_else(|| extension.to_uppercase()),
        &[extension],
    );
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    dialog.save_file(move |picked| {
        let _ = tx.send(picked);
    });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// A file name for an export made now, e.g. `aria-sip-1718000000000.pcap`.
fn export_file_name(prefix: &str, extension: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{prefix}-{now}.{extension}")
}

/// Quote one CSV field.
///
/// Doubles embedded quotes so a field cannot break out of the row, and
/// neutralises a leading formula character so a spreadsheet opening the file
/// treats the field as text. Remote display names come from the From header
/// of an incoming call, so a caller controls them.
fn csv_field(value: &str) -> String {
    let escaped = value.replace('"', "\"\"");
    let starts_formula = escaped
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r' | '\n'));
    if starts_formula {
        format!("\"'{escaped}\"")
    } else {
        format!("\"{escaped}\"")
    }
}

use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

use crate::audio_test::AudioTestManager;
use crate::sip::{self, SipManager};

// ── PCAP helpers ────────────────────────────────────────────────────────────

fn write_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}
fn write_u16le(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn write_u32le(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn write_i32le(buf: &mut Vec<u8>, v: i32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

/// Build a minimal PCAP file (LINKTYPE_IPV4 = 228) from SIP diagnostic logs.
/// Each SIP message is wrapped in a fake IPv4 + UDP header so Wireshark
/// dissects it correctly.
fn build_pcap(logs: &[sip::diagnostics::DiagnosticLog]) -> Vec<u8> {
    let mut buf = Vec::new();

    // Global header
    write_u32le(&mut buf, 0xa1b2c3d4); // magic
    write_u16le(&mut buf, 2); // version major
    write_u16le(&mut buf, 4); // version minor
    write_i32le(&mut buf, 0); // UTC offset
    write_u32le(&mut buf, 0); // timestamp accuracy
    write_u32le(&mut buf, 65535); // snaplen
    write_u32le(&mut buf, 228); // LINKTYPE_IPV4

    for log in logs {
        // App-level entries are not SIP and have no peer to attribute them to.
        if matches!(log.direction, sip::diagnostics::MessageDirection::App) {
            continue;
        }
        let payload = log.raw.as_bytes();
        let sip_len = payload.len();
        let udp_len = 8 + sip_len;
        let ip_len = 20 + udp_len;
        // The IPv4 and UDP length fields are 16 bits. A message over TCP/TLS
        // can be bigger than that; writing it would truncate the lengths and
        // give Wireshark a malformed frame it may stop dissecting at.
        if ip_len > u16::MAX as usize {
            log::warn!(
                "Skipping {}-byte SIP message in PCAP export: too large for one UDP frame",
                sip_len
            );
            continue;
        }

        // Parse remote addr; fall back to a placeholder if invalid
        let remote: std::net::SocketAddr = log
            .remote_addr
            .parse()
            .unwrap_or_else(|_| "1.2.3.4:5060".parse().unwrap());

        let remote_ip = match remote.ip() {
            std::net::IpAddr::V4(a) => a.octets(),
            std::net::IpAddr::V6(_) => [127, 0, 0, 1],
        };
        let localhost = [127u8, 0, 0, 1];
        let is_sent = matches!(log.direction, sip::diagnostics::MessageDirection::Sent);
        let (src_v4, src_port, dst_v4, dst_port) = if is_sent {
            (localhost, 5060u16, remote_ip, remote.port())
        } else {
            (remote_ip, remote.port(), localhost, 5060u16)
        };

        // Packet record header
        let ts_sec = (log.timestamp / 1000) as u32;
        let ts_usec = ((log.timestamp % 1000) * 1000) as u32;
        write_u32le(&mut buf, ts_sec);
        write_u32le(&mut buf, ts_usec);
        write_u32le(&mut buf, ip_len as u32);
        write_u32le(&mut buf, ip_len as u32);

        // IPv4 header (20 bytes, no options)
        write_u8(&mut buf, 0x45); // version=4, IHL=5
        write_u8(&mut buf, 0x00); // DSCP/ECN
        write_u16le(&mut buf, ip_len as u16); // total length
        write_u16le(&mut buf, 0); // identification
        write_u16le(&mut buf, 0x4000); // flags=DF, frag=0
        write_u8(&mut buf, 64); // TTL
        write_u8(&mut buf, 17); // protocol=UDP
        write_u16le(&mut buf, 0); // checksum (0 = unchecked)
        buf.extend_from_slice(&src_v4);
        buf.extend_from_slice(&dst_v4);

        // UDP header (8 bytes)
        write_u16le(&mut buf, src_port);
        write_u16le(&mut buf, dst_port);
        write_u16le(&mut buf, udp_len as u16);
        write_u16le(&mut buf, 0); // checksum (0 = unchecked)

        // SIP payload
        buf.extend_from_slice(payload);
    }

    buf
}

/// Check a dial target before it is built into a request line.
///
/// The target comes from the dialer, and the dialer can be filled by a
/// `sip:`/`tel:` link from any web page. A percent-encoded CRLF in such a
/// link decodes to a literal line break, which the builder would write
/// straight into the INVITE: header injection. Whitespace has no place in a
/// URI either.
pub(crate) fn checked_target(uri: &str) -> Result<&str, String> {
    let uri = uri.trim();
    if uri.is_empty() {
        return Err("No number or address to call".to_string());
    }
    if uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Address contains invalid characters".to_string());
    }
    if uri.contains('@') {
        if crate::sip::dial_target::parse(uri).is_none() {
            return Err("Invalid SIP address".into());
        }
    } else if let Some((scheme, number)) = uri.split_once(':') {
        // Keep legacy hostless numeric contacts, never a partial address.
        if !scheme.eq_ignore_ascii_case("sip")
            || number.is_empty()
            || !number
                .bytes()
                .all(|c| c.is_ascii_digit() || b"+*#".contains(&c))
        {
            return Err("Invalid SIP address".into());
        }
    }
    Ok(uri)
}

/// QR provisioning payload from the frontend
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QrProvisionPayload {
    pub server: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub display_name: Option<String>,
    pub transport: Option<String>,
}

/// The account a QR code or `aria://provision` link describes, held to the
/// same rules as a setup link (`provision.rs`): a plain host, a SIP user that
/// needs no escaping, a cleaned display name and a known transport.
fn qr_account(payload: QrProvisionPayload) -> Result<sip::AccountConfig, String> {
    let server = payload.server.trim().to_ascii_lowercase();
    if !crate::provision::is_host(&server) {
        return Err("The code's server is not a valid host name".to_string());
    }
    let username = payload.username.trim().to_string();
    if !crate::provision::is_sip_user(&username) {
        return Err("The code's extension or user name is not valid".to_string());
    }
    if payload.port == 0 {
        return Err("The code's port is not valid".to_string());
    }
    if payload.password.chars().any(char::is_control) {
        return Err("The code's password is not valid".to_string());
    }
    let transport = match payload.transport.as_deref().unwrap_or("udp") {
        "udp" => sip::TransportType::Udp,
        "tcp" => sip::TransportType::Tcp,
        "tls" => sip::TransportType::Tls,
        "auto" => sip::TransportType::Auto,
        _ => return Err("The code's transport is not one Aria knows".to_string()),
    };
    let display_name = payload
        .display_name
        .as_deref()
        .map(|d| crate::provision::clean_text(d, 100))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| username.clone());

    Ok(sip::AccountConfig {
        id: uuid::Uuid::new_v4().to_string(),
        display_name,
        username,
        domain: server.clone(),
        password: payload.password,
        transport,
        port: payload.port,
        registrar: Some(server),
        outbound_proxy: None,
        auth_username: None,
        auth_realm: None,
        tls_server_name: None,
        enabled: true,
        // QR provisioning carries no consent to record, so it must not enable
        // recording. The user can turn it on per-account in Settings.
        auto_record: false,
        recording_tone: false,
        recording_tone_repeat_secs: 0,
        // Always verify TLS on a provisioned account. Per AccountConfig's
        // contract this must never be settable from provisioning input, since
        // disabling it exposes digest credentials and SDES-SRTP keys to an
        // on-path attacker.
        tls_insecure: false,
        srtp_mode: Default::default(),
        codecs: sip::account::default_codec_preferences(),
    })
}

/// Provision an account from a scanned QR code or pasted aria:// URI.
/// The frontend parses the URI and sends the structured payload.
#[tauri::command]
pub async fn provision_from_qr(
    payload: QrProvisionPayload,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    // The server only: the user name and password stay out of the log.
    log::info!(
        "provision_from_qr: server={}, port={}, transport={:?}",
        payload.server,
        payload.port,
        payload.transport
    );

    let account = qr_account(payload)?;
    let account_id = account.id.clone();
    manager.register(account).await?;
    Ok(account_id)
}

/// The deep links Aria was launched with — once per run.
///
/// The deep-link plugin's own `getCurrent` keeps answering with the most
/// recent link (on macOS), so a webview reload replayed it: the last setup
/// link was previewed again and the last tel: link refilled the dialer.
#[tauri::command]
pub fn take_launch_links(app: tauri::AppHandle) -> Vec<String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri_plugin_deep_link::DeepLinkExt;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::SeqCst) {
        return Vec::new();
    }
    app.deep_link()
        .get_current()
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|u| u.to_string())
        .collect()
}

/// Codec configuration from frontend
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecConfigEntry {
    pub codec: String,
    pub enabled: bool,
    pub priority: u8,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SipAccountConfig {
    pub id: Option<String>,
    pub display_name: String,
    pub username: String,
    pub domain: String,
    pub password: String,
    pub transport: String,
    pub port: u16,
    pub registrar: Option<String>,
    pub outbound_proxy: Option<String>,
    pub auth_username: Option<String>,
    pub auth_realm: Option<String>,
    /// TLS certificate name when it is neither registrar nor domain. Absent
    /// for every account set up by hand, so they behave as before.
    #[serde(default)]
    pub tls_server_name: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_auto_record")]
    pub auto_record: bool,
    /// Off unless the user turns it on: the tone is opt-in.
    #[serde(default)]
    pub recording_tone: bool,
    #[serde(default)]
    pub recording_tone_repeat_secs: u32,
    #[serde(default)]
    pub srtp_mode: Option<String>,
    #[serde(default)]
    pub codecs: Option<Vec<CodecConfigEntry>>,
}

fn default_enabled() -> bool {
    true
}

/// Auto-record must default to OFF.
///
/// This is the fallback when a caller omits `autoRecord` from the payload, so
/// it decides the behaviour for any frontend that has not been updated. It
/// previously returned `true`, which meant an omitted field silently recorded
/// every call on every account regardless of the user's setting. In a
/// two-party-consent jurisdiction that is a legal exposure, so the safe value
/// is the only acceptable default here.
fn default_auto_record() -> bool {
    false
}

#[tauri::command]
pub async fn sip_register(
    config: SipAccountConfig,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    log::info!(
        "sip_register called: username={}, domain={}, transport={}, port={}, has_password={}",
        config.username,
        config.domain,
        config.transport,
        config.port,
        !config.password.is_empty(),
    );

    let account = account_from_config(config)?;
    manager.register(account).await
}

/// The status chip's "Retry now" / "Re-register": a refresh on a live
/// registration, the full path again on a failed one.
#[tauri::command]
pub async fn sip_register_now(
    config: SipAccountConfig,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    let account = account_from_config(config)?;
    manager.register_now(account).await
}

/// Sign out and back in (refresh only during a call). See `SipManager::reregister`.
#[tauri::command]
pub async fn sip_reregister(
    config: SipAccountConfig,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    let account = account_from_config(config)?;
    manager.reregister(account).await
}

fn codec_preferences(codecs: Option<Vec<CodecConfigEntry>>) -> Vec<sip::account::CodecPreference> {
    codecs
        .map(|codec_list| {
            let mut prefs: Vec<sip::account::CodecPreference> = codec_list
                .into_iter()
                .filter_map(|c| {
                    let codec = match c.codec.as_str() {
                        "pcmu" => Some(rtp_engine::CodecType::Pcmu),
                        "pcma" => Some(rtp_engine::CodecType::Pcma),
                        "g729" => Some(rtp_engine::CodecType::G729),
                        "opus" => Some(rtp_engine::CodecType::Opus),
                        _ => None,
                    };
                    codec.map(|ct| sip::account::CodecPreference {
                        codec: ct,
                        enabled: c.enabled,
                        priority: c.priority,
                    })
                })
                .collect();
            prefs.sort_by_key(|p| p.priority);
            prefs
        })
        .unwrap_or_else(sip::account::default_codec_preferences)
}

/// The backend's view of an account from what the UI holds.
fn account_from_config(config: SipAccountConfig) -> Result<sip::AccountConfig, String> {
    let transport = match config.transport.as_str() {
        "udp" => sip::TransportType::Udp,
        "tcp" => sip::TransportType::Tcp,
        "tls" => sip::TransportType::Tls,
        "auto" => sip::TransportType::Auto,
        _ => return Err("Invalid transport type".into()),
    };

    let codecs = codec_preferences(config.codecs);
    let srtp_mode = config
        .srtp_mode
        .as_ref()
        .map(|s| sip::account::SrtpMode::from_str(s))
        .unwrap_or_default();
    log::info!(
        "Registering account {} with SRTP mode: {:?} (from config: {:?})",
        config.username,
        srtp_mode,
        config.srtp_mode
    );

    let account = sip::AccountConfig {
        id: config
            .id
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        display_name: config.display_name,
        username: config.username,
        domain: config.domain,
        password: config.password,
        transport,
        port: config.port,
        registrar: config.registrar,
        outbound_proxy: config.outbound_proxy,
        auth_username: config.auth_username,
        auth_realm: config.auth_realm,
        tls_server_name: config.tls_server_name.filter(|s| !s.trim().is_empty()),
        enabled: config.enabled,
        auto_record: config.auto_record,
        recording_tone: config.recording_tone,
        recording_tone_repeat_secs: config.recording_tone_repeat_secs,
        // Secure by default. There is deliberately no path from the frontend
        // config to this flag; enabling it is an explicit, local-only escape
        // hatch for a private PBX certificate.
        tls_insecure: false,
        srtp_mode,
        codecs,
    };

    Ok(account)
}

#[tauri::command]
pub async fn sip_unregister(manager: State<'_, SipManager>) -> Result<(), String> {
    manager.unregister().await
}

#[tauri::command]
pub async fn sip_unregister_account(
    account_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.unregister_account(Some(&account_id)).await
}

#[tauri::command]
pub async fn sip_set_active_account(
    account_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.set_active_account(&account_id).await
}

#[tauri::command]
pub async fn sip_make_call(
    uri: String,
    call_id: Option<String>,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    let uri = checked_target(&uri)?;
    match call_id {
        Some(id) => manager.make_call_with_id(uri, &id).await,
        None => manager.make_call(uri).await,
    }
}

/// Direct calls can receive public identity and media preferences only.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirectSipIdentity {
    username: String,
    domain: String,
    display_name: String,
    srtp_mode: Option<String>,
    codecs: Option<Vec<CodecConfigEntry>>,
}

#[tauri::command]
pub async fn sip_set_direct_enabled(
    enabled: bool,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.set_direct_enabled(enabled).await;
    Ok(())
}

#[tauri::command]
pub async fn sip_make_direct_call(
    uri: String,
    call_id: String,
    identity: Option<DirectSipIdentity>,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    let identity = identity.map(Into::into);
    manager
        .make_direct_call(checked_target(&uri)?, &call_id, identity)
        .await
}

impl From<DirectSipIdentity> for sip::direct::Identity {
    fn from(i: DirectSipIdentity) -> Self {
        Self {
            username: i.username,
            domain: i.domain,
            display_name: i.display_name,
            codecs: codec_preferences(i.codecs),
            srtp_mode: i
                .srtp_mode
                .as_deref()
                .map(sip::account::SrtpMode::from_str)
                .unwrap_or_default(),
        }
    }
}

/// Camera commands are available only to the packaged main app. In debug
/// builds allow the same local Vite origin configured by tauri.conf.json.
fn video_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    let url = window.url().map_err(|_| "Window unavailable")?;
    let trusted = matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    ) || (cfg!(debug_assertions)
        && matches!(
            (url.scheme(), url.host_str(), url.port()),
            ("http", Some("localhost" | "127.0.0.1"), Some(1420))
        ));
    if window.label() != "main" || !trusted {
        return Err("Video requires the main Aria window".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn sip_video_configure(
    window: tauri::WebviewWindow,
    capabilities: sip::video::Capabilities,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    video_window(&window)?;
    manager.set_video_capabilities(capabilities).await;
    Ok(())
}

#[tauri::command]
pub async fn sip_video_call(
    window: tauri::WebviewWindow,
    uri: String,
    call_id: String,
    direct: bool,
    identity: Option<DirectSipIdentity>,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    video_window(&window)?;
    let target = checked_target(&uri)?;
    if !sip::dial_target::video_target(target) {
        return Err("Use an audio call for emergency numbers or feature codes".into());
    }
    if direct {
        manager
            .make_direct_call_with_media(target, &call_id, identity.map(Into::into), true)
            .await
    } else {
        manager.make_call_with_media(target, &call_id, true).await
    }
}

#[tauri::command]
pub async fn sip_video_answer(
    window: tauri::WebviewWindow,
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    video_window(&window)?;
    manager.answer_with_media(&call_id, true).await
}

#[tauri::command]
pub async fn sip_video_request(
    window: tauri::WebviewWindow,
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    video_window(&window)?;
    manager.request_video(&call_id).await
}

#[tauri::command]
pub async fn sip_video_respond(
    window: tauri::WebviewWindow,
    call_id: String,
    request_id: u32,
    accept: bool,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    video_window(&window)?;
    manager
        .answer_video_request(&call_id, request_id, accept)
        .await
}

#[tauri::command]
pub async fn sip_video_status(
    window: tauri::WebviewWindow,
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<sip::video::Status, String> {
    video_window(&window)?;
    Ok(manager.video_status(&call_id).await)
}

#[tauri::command]
pub async fn sip_video_camera(
    window: tauri::WebviewWindow,
    call_id: String,
    session: u32,
    enabled: bool,
    manager: State<'_, SipManager>,
) -> Result<u32, String> {
    video_window(&window)?;
    manager.video_camera(&call_id, session, enabled).await
}

#[tauri::command]
pub async fn sip_video_send(
    window: tauri::WebviewWindow,
    request: tauri::ipc::Request<'_>,
    manager: State<'_, SipManager>,
) -> Result<bool, String> {
    video_window(&window)?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("Binary video frame required".into());
    };
    manager.video_send(bytes).await
}

#[tauri::command]
pub async fn sip_video_read(
    window: tauri::WebviewWindow,
    call_id: String,
    session: u32,
    refresh: bool,
    manager: State<'_, SipManager>,
) -> Result<tauri::ipc::Response, String> {
    video_window(&window)?;
    Ok(tauri::ipc::Response::new(
        manager.video_receive(&call_id, session, refresh).await?,
    ))
}

/// "Move here" by pull: place call `call_id` (a UUID the frontend chose, as
/// for `sip_make_call`) to the PBX's `*11` naming `pull_id`, the PBX's id of
/// the call on another device. The id is checked before anything is sent; a
/// refusal arrives as the call's "ended" event with its `sipStatus`.
#[tauri::command]
pub async fn sip_pull_call(
    account_id: Option<String>,
    call_id: String,
    pull_id: String,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    manager
        .pull_call(account_id.as_deref(), &call_id, &pull_id)
        .await
}

#[tauri::command]
pub async fn sip_hangup(call_id: String, manager: State<'_, SipManager>) -> Result<(), String> {
    manager.hangup(&call_id).await
}

#[tauri::command]
pub async fn sip_answer(call_id: String, manager: State<'_, SipManager>) -> Result<(), String> {
    manager.answer(&call_id).await
}

#[tauri::command]
pub async fn sip_hold(
    call_id: String,
    hold: bool,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.hold(&call_id, hold).await
}

#[tauri::command]
pub async fn sip_mute(
    call_id: String,
    mute: bool,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.mute(&call_id, mute).await
}

#[tauri::command]
pub async fn sip_send_dtmf(
    call_id: String,
    digit: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.send_dtmf(&call_id, &digit).await
}

#[tauri::command]
pub async fn sip_start_recording(
    call_id: String,
    manager: State<'_, SipManager>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    // Prefer the directory resolved at startup so manual and automatic
    // recordings always land in the same place.
    let recordings_dir = match manager.recordings_dir().await {
        Some(dir) => dir,
        None => app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {}", e))?
            .join("recordings"),
    };

    manager.start_recording(&call_id, &recordings_dir).await
}

#[tauri::command]
pub async fn sip_stop_recording(
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<Option<String>, String> {
    manager.stop_recording(&call_id).await
}

#[tauri::command]
pub async fn sip_is_recording(
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<bool, String> {
    manager.is_recording(&call_id).await
}

#[tauri::command]
pub async fn get_default_recordings_dir(app: tauri::AppHandle) -> Result<String, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {}", e))?
        .join("recordings");
    Ok(dir.to_string_lossy().to_string())
}

/// Open the recordings directory in the system file browser.
///
/// Only ever the app's own recordings directory. This used to accept a path
/// from the webview and hand it to `open`, which on macOS launches whatever
/// the path is — see `confine_to`.
#[expect(
    clippy::disallowed_methods,
    reason = "The user explicitly asked to open the system file manager."
)]
#[tauri::command]
pub async fn open_recordings_folder(app: tauri::AppHandle) -> Result<(), String> {
    let dir = recordings_root(&app)?;

    // Create directory if it doesn't exist
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create dir: {}", e))?;

    // Open in file explorer
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
    }

    Ok(())
}

/// Check that a recording can be played, before the audio element is pointed
/// at it. Playback itself is served a range at a time by the `aria-rec`
/// scheme (see `recording_stream`), where a failure is only an HTTP status the
/// element reports as "cannot play"; this is where the person gets the reason
/// (the key is missing, the file is damaged).
#[tauri::command]
pub async fn probe_recording(
    app: tauri::AppHandle,
    path: String,
) -> Result<(), crate::at_rest::AtRestError> {
    use crate::at_rest::{AtRestError, Code};
    let path =
        confine_to(&recordings_root(&app)?, &path).map_err(|e| AtRestError::new(Code::Io, e))?;
    tokio::task::spawn_blocking(move || {
        let mut reader = match crate::at_rest::global() {
            Some(at_rest) => at_rest.open_recording(&path)?,
            None => crate::at_rest::open_plain(&path)?,
        };
        // The first chunk is enough to prove the key opens it.
        reader.read_range(0, 1).map(|_| ())
    })
    .await
    .map_err(|e| AtRestError::new(Code::Io, format!("read task failed: {e}")))?
}

/// Answer one request of the `aria-rec` scheme: a range of a recording's audio.
pub(crate) fn serve_recording(
    app: &tauri::AppHandle,
    uri_path: &str,
    range: Option<&str>,
) -> crate::recording_stream::Served {
    use crate::at_rest::{AtRestError, Code};
    let refuse = |status: u16, why: &str| crate::recording_stream::Served {
        status,
        headers: vec![("Content-Type", "text/plain".to_string())],
        body: why.as_bytes().to_vec(),
    };
    let Some(requested) = crate::recording_stream::requested_path(uri_path) else {
        return refuse(400, "bad request");
    };
    // The same confinement as every other recording command: the webview
    // names a path, and only files inside the recordings folder are served.
    let path = match recordings_root(app).and_then(|root| confine_to(&root, &requested)) {
        Ok(p) => p,
        Err(e) => return refuse(404, &AtRestError::new(Code::Io, e).message),
    };
    crate::recording_stream::serve(crate::at_rest::global(), &path, range)
}

/// Move data this device cannot open aside, make a new key if the old one is
/// gone, and carry on. Nothing is deleted. See `AtRest::start_fresh`.
#[tauri::command]
pub async fn at_rest_start_fresh(
    app: tauri::AppHandle,
) -> Result<crate::at_rest::FreshReport, crate::at_rest::AtRestError> {
    use crate::at_rest::{AtRestError, Code};
    let dir = recordings_root(&app).ok();
    tokio::task::spawn_blocking(move || store()?.start_fresh(dir.as_deref()))
        .await
        .map_err(|e| AtRestError::new(Code::Io, e.to_string()))?
}

/// Save a decrypted copy of a recording where the person chooses.
///
/// The one place a recording's plaintext is written, and only to a file the
/// person picked in a dialog the backend opened. `false` when they cancelled.
#[tauri::command]
pub async fn export_recording(
    app: tauri::AppHandle,
    path: String,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<bool, crate::at_rest::AtRestError> {
    use crate::at_rest::{AtRestError, Code};
    let source =
        confine_to(&recordings_root(&app)?, &path).map_err(|e| AtRestError::new(Code::Io, e))?;
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "recording.wav".to_string());
    let Some(dest) = ask_save_path(&app, title, name, filter_name, "wav").await else {
        return Ok(false);
    };
    tokio::task::spawn_blocking(move || match crate::at_rest::global() {
        Some(at_rest) => at_rest.export_recording(&source, &dest),
        None => std::fs::copy(&source, &dest)
            .map(|_| ())
            .map_err(|e| AtRestError::new(Code::Io, e.to_string())),
    })
    .await
    .map_err(|e| AtRestError::new(Code::Io, format!("export task failed: {e}")))??;
    Ok(true)
}

fn store() -> Result<&'static crate::at_rest::AtRest, crate::at_rest::AtRestError> {
    crate::at_rest::global().ok_or_else(|| {
        crate::at_rest::AtRestError::new(
            crate::at_rest::Code::KeyUnavailable,
            "Encrypted storage is not set up on this platform.",
        )
    })
}

/// Why local data cannot be protected right now, or `None` when it can.
/// The webview asks once at startup and tells the person if it is not.
#[tauri::command]
pub async fn at_rest_problem() -> Option<crate::at_rest::AtRestError> {
    tokio::task::spawn_blocking(|| store().err().or_else(|| store().ok()?.problem()))
        .await
        .ok()
        .flatten()
}

/// Read an entry of the encrypted store (call history, contacts, read marks).
#[tauri::command]
pub async fn secure_store_get(name: String) -> Result<Option<String>, crate::at_rest::AtRestError> {
    tokio::task::spawn_blocking(move || store()?.store_get(&name))
        .await
        .map_err(|e| crate::at_rest::AtRestError::new(crate::at_rest::Code::Io, e.to_string()))?
}

#[tauri::command]
pub async fn secure_store_set(
    name: String,
    value: String,
) -> Result<(), crate::at_rest::AtRestError> {
    tokio::task::spawn_blocking(move || store()?.store_set(&name, &value))
        .await
        .map_err(|e| crate::at_rest::AtRestError::new(crate::at_rest::Code::Io, e.to_string()))?
}

#[tauri::command]
pub async fn secure_store_remove(name: String) -> Result<(), crate::at_rest::AtRestError> {
    tokio::task::spawn_blocking(move || store()?.store_remove(&name))
        .await
        .map_err(|e| crate::at_rest::AtRestError::new(crate::at_rest::Code::Io, e.to_string()))?
}

#[tauri::command]
pub async fn get_registration_state(
    manager: State<'_, SipManager>,
) -> Result<serde_json::Value, String> {
    let (state, error) = manager.registration_state().await;
    Ok(serde_json::json!({
        "state": state,
        "error": error,
    }))
}

/// Every account's registration state as the status chip should show it,
/// read back by the frontend when the window comes forward.
#[tauri::command]
pub async fn sip_registration_states(
    manager: State<'_, SipManager>,
) -> Result<Vec<sip::RegistrationEvent>, String> {
    Ok(manager.registration_states().await)
}

/// The step-by-step connection picture behind the status chip.
#[tauri::command]
pub async fn get_connection_report(
    account_id: String,
    manager: State<'_, SipManager>,
) -> Result<Option<sip::connection::ConnectionReport>, String> {
    Ok(manager.connection_report(&account_id).await)
}

/// Probe registration health for all accounts: reconnect after a sleep or a
/// stranded registration, then an immediate OPTIONS ping; reconnect on failure.
/// Called by frontend on wake from sleep, network online, or window re-focus.
#[tauri::command]
pub async fn probe_registration_health(manager: State<'_, SipManager>) -> Result<(), String> {
    manager.probe_registration_health().await;
    Ok(())
}

/// Re-subscribe to BLF/presence targets that were active before a reconnect.
/// Called by frontend after registration state transitions to Registered.
#[tauri::command]
pub async fn process_pending_resubscriptions(
    manager: State<'_, SipManager>,
) -> Result<Vec<String>, String> {
    Ok(manager.process_pending_resubscriptions().await)
}

/// Audio device information returned to frontend
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// Available audio devices
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevicesResponse {
    pub input_devices: Vec<AudioDeviceInfo>,
    pub output_devices: Vec<AudioDeviceInfo>,
}

#[tauri::command]
pub async fn set_audio_devices(
    manager: State<'_, SipManager>,
    input_device: Option<String>,
    output_device: Option<String>,
) -> Result<(), String> {
    manager.set_audio_devices(input_device, output_device).await;
    Ok(())
}

#[tauri::command]
pub async fn get_audio_devices() -> Result<AudioDevicesResponse, String> {
    let devices = rtp_engine::list_all_devices()
        .map_err(|e| format!("Failed to list audio devices: {}", e))?;

    Ok(AudioDevicesResponse {
        input_devices: devices
            .input_devices
            .into_iter()
            .map(|d| AudioDeviceInfo {
                name: d.name,
                is_default: d.is_default,
            })
            .collect(),
        output_devices: devices
            .output_devices
            .into_iter()
            .map(|d| AudioDeviceInfo {
                name: d.name,
                is_default: d.is_default,
            })
            .collect(),
    })
}

/// Echo cancellation / noise suppression settings, as the UI sees them.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceProcessingSettings {
    /// Subtract the speaker signal from the microphone signal.
    pub echo_cancellation: bool,
    /// Attenuate steady background noise.
    pub noise_suppression: bool,
    /// Normalise a microphone that is too quiet or too loud.
    pub gain_control: bool,
}

/// What the UI needs to render the audio processing controls honestly.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceProcessingStatus {
    /// What the user asked for.
    pub settings: VoiceProcessingSettings,
    /// Whether this build can do any of it. False means the switches must be
    /// disabled rather than shown as on.
    pub available: bool,
    /// Whether it is running on the call in progress. `None` when there is no
    /// call. This can be false while `settings.echo_cancellation` is true —
    /// most often because the microphone and speaker run at different sample
    /// rates — and the UI should say so rather than imply it is working.
    pub active_on_call: Option<bool>,
}

#[tauri::command]
pub async fn set_voice_processing(
    manager: State<'_, SipManager>,
    settings: VoiceProcessingSettings,
) -> Result<VoiceProcessingStatus, String> {
    // Start from rtp-engine's desktop preset and set only what the user
    // controls, so a field rtp-engine adds later keeps the preset's value
    // rather than breaking this.
    let mut config = rtp_engine::audio_proc::VoiceProcessorConfig::desktop_default();
    config.echo_cancellation = settings.echo_cancellation;
    config.noise_suppression = settings.noise_suppression;
    config.noise_level = rtp_engine::audio_proc::NoiseLevel::Moderate;
    config.gain_control = settings.gain_control;
    rtp_engine::audio_proc::set_default_config(config);
    // Deliberately not applied to a call already in progress: swapping the
    // canceller mid-call throws away the echo path it has adapted to, which is
    // audible. It takes effect on the next call.
    get_voice_processing(manager).await
}

#[tauri::command]
pub async fn get_voice_processing(
    manager: State<'_, SipManager>,
) -> Result<VoiceProcessingStatus, String> {
    let config = rtp_engine::audio_proc::default_config();
    Ok(VoiceProcessingStatus {
        settings: VoiceProcessingSettings {
            echo_cancellation: config.echo_cancellation,
            noise_suppression: config.noise_suppression,
            gain_control: config.gain_control,
        },
        available: rtp_engine::audio_proc::is_available(),
        active_on_call: manager.voice_processing_active().await,
    })
}

/// What the About screen shows under the version.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildInfo {
    /// Short commit hash the binary was built from (see build.rs), or `None`
    /// for a build made outside a git checkout.
    pub commit: Option<&'static str>,
    /// `macos`, `windows` or `linux`.
    pub os: &'static str,
    /// `aarch64`, `x86_64`, ... — the binary's, which for an Intel build
    /// running under Rosetta is not the machine's.
    pub arch: &'static str,
    /// False for `tauri dev` and other debug builds.
    pub release: bool,
}

fn build_info() -> BuildInfo {
    let commit = env!("ARIA_GIT_COMMIT");
    BuildInfo {
        commit: (!commit.is_empty()).then_some(commit),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        release: !cfg!(debug_assertions),
    }
}

#[tauri::command]
pub fn app_build_info() -> BuildInfo {
    build_info()
}

#[tauri::command]
pub async fn open_debug_window(app: tauri::AppHandle) -> Result<(), String> {
    crate::diagnostics_window::open(&app)
}

#[tauri::command]
pub async fn diagnostics_docked(
    state: State<'_, crate::diagnostics_window::DiagnosticsWindow>,
) -> Result<bool, String> {
    Ok(state.docked())
}

#[tauri::command]
pub async fn diagnostics_set_docked(app: tauri::AppHandle, docked: bool) -> Result<(), String> {
    crate::diagnostics_window::set_docked(&app, docked);
    Ok(())
}

/// What the diagnostics header shows about this build.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub profile: &'static str,
    /// Whether on-device transcription is compiled in.
    pub transcription: bool,
}

#[tauri::command]
pub fn get_app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        transcription: cfg!(feature = "ai"),
    }
}

#[tauri::command]
pub async fn get_sip_diagnostics(
    manager: State<'_, SipManager>,
) -> Result<Vec<serde_json::Value>, String> {
    let logs = manager.get_diagnostics().await;
    Ok(logs
        .into_iter()
        .map(|l| serde_json::to_value(l).unwrap_or_default())
        .collect())
}

#[tauri::command]
pub async fn clear_sip_diagnostics(manager: State<'_, SipManager>) -> Result<(), String> {
    manager.clear_diagnostics().await;
    Ok(())
}

#[tauri::command]
pub async fn get_rtp_stats(manager: State<'_, SipManager>) -> Result<serde_json::Value, String> {
    match manager.get_rtp_stats().await {
        Some(stats) => Ok(serde_json::to_value(stats).unwrap_or_default()),
        None => Ok(serde_json::json!(null)),
    }
}

/// The live health of a call for the call screen's quality indicator and
/// stats panel; `null` when the call has no media yet.
#[tauri::command]
pub async fn get_call_health(
    manager: State<'_, SipManager>,
    call_id: String,
) -> Result<Option<sip::call_health::CallHealth>, String> {
    Ok(manager.get_call_health(&call_id).await)
}

/// Get live audio levels for the active call (mic TX and speaker RX, RMS 0.0-1.0).
/// Also returns levels from the audio test manager when a test is running.
#[tauri::command]
pub async fn get_audio_levels(
    manager: State<'_, SipManager>,
    test_manager: State<'_, AudioTestManager>,
) -> Result<serde_json::Value, String> {
    // First try active call levels
    if let Some((tx, rx)) = manager.get_audio_levels().await {
        return Ok(serde_json::json!({ "tx": tx, "rx": rx }));
    }

    // Fall back to test levels if a mic test is running
    if let Some(tx) = test_manager.get_test_level() {
        return Ok(serde_json::json!({ "tx": tx, "rx": 0.0 }));
    }

    Ok(serde_json::json!(null))
}

/// Make a second call while the first call is on hold (for three-way calling)
#[tauri::command]
pub async fn sip_add_call(
    uri: String,
    call_id: Option<String>,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    // This creates a second call - the frontend should have already put the first call on hold
    let uri = checked_target(&uri)?;
    match call_id {
        Some(id) => manager.make_call_with_id(uri, &id).await,
        None => manager.make_call(uri).await,
    }
}

/// Merge two or more calls into a local conference
#[tauri::command]
pub async fn sip_conference_merge(
    call_ids: Vec<String>,
    manager: State<'_, SipManager>,
) -> Result<String, String> {
    manager.conference_merge(&call_ids).await
}

/// Split a call from a conference
#[tauri::command]
pub async fn sip_conference_split(
    conference_id: String,
    call_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.conference_split(&conference_id, &call_id).await
}

/// End a conference (hangs up all calls in the conference)
#[tauri::command]
pub async fn sip_conference_end(
    conference_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.conference_end(&conference_id).await
}

/// Swap between two calls (put current on hold, resume other)
#[tauri::command]
pub async fn sip_swap_calls(
    hold_call_id: String,
    resume_call_id: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.swap_calls(&hold_call_id, &resume_call_id).await
}

#[tauri::command]
pub async fn sip_transfer_blind(
    call_id: String,
    target_uri: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager
        .transfer_blind(&call_id, checked_target(&target_uri)?)
        .await
}

#[tauri::command]
pub async fn sip_transfer_attended(
    call_id_a: String,
    call_id_b: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    manager.transfer_attended(&call_id_a, &call_id_b).await
}

#[tauri::command]
pub async fn sip_subscribe_blf(
    extensions: Vec<String>,
    manager: State<'_, SipManager>,
) -> Result<Vec<String>, String> {
    let domain = {
        let (state, _) = manager.registration_state().await;
        if state != sip::RegistrationState::Registered {
            return Err("Not registered".into());
        }
        manager.get_domain().await.ok_or("No account configured")?
    };

    let mut sub_ids = Vec::new();
    for ext in &extensions {
        let target_uri = format!("sip:{}@{}", ext, domain);
        match manager
            .subscribe_presence(&target_uri, sip::presence::EventType::Dialog)
            .await
        {
            Ok(id) => sub_ids.push(id),
            Err(e) => {
                log::error!("Failed to subscribe BLF for {}: {}", ext, e);
            }
        }
    }

    Ok(sub_ids)
}

#[tauri::command]
pub async fn sip_unsubscribe_blf(
    extension: String,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    let sub_id = manager.find_subscription_by_extension(&extension).await;
    match sub_id {
        Some(id) => manager.unsubscribe(&id).await,
        None => Err(format!("No subscription found for extension {}", extension)),
    }
}

#[tauri::command]
pub async fn export_sip_log_text(
    manager: State<'_, SipManager>,
    app: tauri::AppHandle,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<Option<String>, String> {
    let Some(file_path) = ask_save_path(
        &app,
        title,
        export_file_name("aria-sip", "txt"),
        filter_name,
        "txt",
    )
    .await
    else {
        return Ok(None);
    };
    let logs = manager.get_diagnostics().await;
    let mut out = String::new();
    for log in &logs {
        let dir = match log.direction {
            sip::diagnostics::MessageDirection::Sent => ">>> SENT",
            sip::diagnostics::MessageDirection::Received => "<<< RECEIVED",
            sip::diagnostics::MessageDirection::App => "--- APP",
        };
        let ts = chrono_format(log.timestamp);
        out.push_str(&format!(
            "── {} {} {} ──\n{}\n\n",
            dir, ts, log.remote_addr, log.raw
        ));
    }

    std::fs::write(&file_path, &out).map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(Some(file_path.to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn export_sip_log_pcap(
    manager: State<'_, SipManager>,
    app: tauri::AppHandle,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<Option<String>, String> {
    let Some(file_path) = ask_save_path(
        &app,
        title,
        export_file_name("aria-sip", "pcap"),
        filter_name,
        "pcap",
    )
    .await
    else {
        return Ok(None);
    };
    let logs = manager.get_diagnostics().await;
    std::fs::write(&file_path, build_pcap(&logs))
        .map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(Some(file_path.to_string_lossy().into_owned()))
}

fn chrono_format(ts_millis: u64) -> String {
    let secs = ts_millis / 1000;
    let ms = ts_millis % 1000;
    // Simple UTC formatting without external crate
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}.{:03}", h, m, s, ms)
}

#[tauri::command]
pub async fn get_system_status(
    manager: State<'_, SipManager>,
) -> Result<sip::SystemStatus, String> {
    Ok(manager.get_system_status().await)
}

#[tauri::command]
pub async fn get_blf_states(
    manager: State<'_, SipManager>,
) -> Result<Vec<sip::presence::BlfEntry>, String> {
    Ok(manager.get_blf_states().await)
}

// ── Secure Credential Storage ───────────────────────────────────────────────
//
// When `dev-insecure` feature is enabled, uses a plain JSON file instead of
// the OS keychain. This avoids constant keychain prompts during development.
// WARNING: Never use dev-insecure in production!

#[cfg(not(feature = "dev-insecure"))]
const KEYRING_SERVICE: &str = "aria-softphone";

/// Get the path to the insecure credentials file (dev only)
#[cfg(feature = "dev-insecure")]
fn insecure_creds_path() -> std::path::PathBuf {
    crate::app_data_root()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".dev-credentials.json")
}

/// Load credentials from insecure file storage (dev only)
#[cfg(feature = "dev-insecure")]
fn load_insecure_creds() -> std::collections::HashMap<String, String> {
    let path = insecure_creds_path();
    if path.exists() {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    }
}

/// Save credentials to insecure file storage (dev only)
#[cfg(feature = "dev-insecure")]
fn save_insecure_creds(creds: &std::collections::HashMap<String, String>) -> Result<(), String> {
    let path = insecure_creds_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create credentials directory: {}", e))?;
    }
    let json = serde_json::to_string_pretty(creds)
        .map_err(|e| format!("Failed to serialize credentials: {}", e))?;
    std::fs::write(&path, json).map_err(|e| format!("Failed to write credentials file: {}", e))?;
    Ok(())
}

/// Store a password securely in the OS keychain (or insecure file in dev mode)
#[tauri::command]
pub async fn store_credential(account_id: String, password: String) -> Result<(), String> {
    // The OS keychain can block on an unlock prompt (GNOME Keyring, KWallet,
    // a locked macOS keychain). A synchronous command runs on the main
    // thread, so the whole UI — including a live call's controls — froze
    // until the user answered it.
    tokio::task::spawn_blocking(move || store_credential_blocking(&account_id, &password))
        .await
        .map_err(|e| format!("keychain task failed: {e}"))?
}

pub(crate) fn store_credential_blocking(account_id: &str, password: &str) -> Result<(), String> {
    log::info!(
        "store_credential: account_id={}, has_password={}",
        account_id,
        !password.is_empty()
    );

    #[cfg(feature = "dev-insecure")]
    {
        log::warn!("⚠️  Using INSECURE file-based credential storage (dev mode)");
        let mut creds = load_insecure_creds();
        creds.insert(account_id.to_string(), password.to_string());
        save_insecure_creds(&creds)?;
        log::info!(
            "store_credential: successfully stored for account_id={}",
            account_id
        );
        return Ok(());
    }

    #[cfg(not(feature = "dev-insecure"))]
    {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account_id)
            .map_err(|e| format!("Failed to create keyring entry: {}", e))?;
        entry
            .set_password(password)
            .map_err(|e| format!("Failed to store credential: {}", e))?;
        log::info!(
            "store_credential: successfully stored for account_id={}",
            account_id
        );
        Ok(())
    }
}

/// Retrieve a password from the OS keychain (or insecure file in dev mode)
#[tauri::command]
pub async fn get_credential(account_id: String) -> Result<Option<String>, String> {
    // The OS keychain can block on an unlock prompt (GNOME Keyring, KWallet,
    // a locked macOS keychain). A synchronous command runs on the main
    // thread, so the whole UI — including a live call's controls — froze
    // until the user answered it.
    tokio::task::spawn_blocking(move || get_credential_blocking(&account_id))
        .await
        .map_err(|e| format!("keychain task failed: {e}"))?
}

fn get_credential_blocking(account_id: &str) -> Result<Option<String>, String> {
    log::info!("get_credential: account_id={}", account_id);

    #[cfg(feature = "dev-insecure")]
    {
        let creds = load_insecure_creds();
        let result = creds.get(account_id).cloned();
        if result.is_some() {
            log::info!(
                "get_credential: found password for account_id={}",
                account_id
            );
        } else {
            log::warn!(
                "get_credential: no entry found for account_id={}",
                account_id
            );
        }
        return Ok(result);
    }

    #[cfg(not(feature = "dev-insecure"))]
    {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account_id)
            .map_err(|e| format!("Failed to create keyring entry: {}", e))?;
        match entry.get_password() {
            Ok(password) => {
                log::info!(
                    "get_credential: found password for account_id={}",
                    account_id
                );
                Ok(Some(password))
            }
            Err(keyring::Error::NoEntry) => {
                log::warn!(
                    "get_credential: no entry found for account_id={}",
                    account_id
                );
                Ok(None)
            }
            Err(e) => {
                log::error!("get_credential: error for account_id={}: {}", account_id, e);
                Err(format!("Failed to retrieve credential: {}", e))
            }
        }
    }
}

/// Delete a password from the OS keychain (or insecure file in dev mode)
#[tauri::command]
pub async fn delete_credential(account_id: String) -> Result<(), String> {
    // The OS keychain can block on an unlock prompt (GNOME Keyring, KWallet,
    // a locked macOS keychain). A synchronous command runs on the main
    // thread, so the whole UI — including a live call's controls — froze
    // until the user answered it.
    tokio::task::spawn_blocking(move || delete_credential_blocking(&account_id))
        .await
        .map_err(|e| format!("keychain task failed: {e}"))?
}

fn delete_credential_blocking(account_id: &str) -> Result<(), String> {
    #[cfg(feature = "dev-insecure")]
    {
        let mut creds = load_insecure_creds();
        creds.remove(account_id);
        return save_insecure_creds(&creds);
    }

    #[cfg(not(feature = "dev-insecure"))]
    {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account_id)
            .map_err(|e| format!("Failed to create keyring entry: {}", e))?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()), // Already deleted, that's fine
            Err(e) => Err(format!("Failed to delete credential: {}", e)),
        }
    }
}

// ── System Contacts ─────────────────────────────────────────────────────────

/// Fetch contacts from the system contacts database (macOS only). Runs on a
/// blocking thread: the OS permission prompt needs the main thread free.
#[tauri::command]
pub async fn fetch_system_contacts(
) -> Result<Vec<crate::system_contacts::SystemContact>, crate::system_contacts::ContactsError> {
    use crate::system_contacts::{ContactsError, ContactsErrorKind};
    tokio::task::spawn_blocking(crate::system_contacts::fetch_contacts)
        .await
        .map_err(|e| {
            ContactsError::new(
                ContactsErrorKind::Failed,
                format!("contacts task failed: {e}"),
            )
        })?
}

/// Open the System Settings pane where Contacts access is granted, for a
/// user who refused the prompt once and cannot be asked again.
#[tauri::command]
pub fn open_contacts_privacy_settings(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url(crate::system_contacts::PRIVACY_SETTINGS_URL, None::<&str>)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("only macOS has a Contacts privacy pane".into())
    }
}

// ── Comprehensive Diagnostic Export ─────────────────────────────────────────

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallHistoryEntry {
    pub id: String,
    pub remote_uri: String,
    pub remote_name: Option<String>,
    pub direction: String,
    pub start_time: u64,
    pub duration: u64,
    pub missed: bool,
    pub recording_path: Option<String>,
}

/// The diagnostics window reads the encrypted history independently.
/// An older store may still contain private suffixes, including a gateway
/// echo in the display name, before the main window migrates it.
fn public_history(mut entries: Vec<CallHistoryEntry>) -> Vec<CallHistoryEntry> {
    for entry in &mut entries {
        let public = sip::diagnostics::redact_meetings(&entry.remote_uri);
        let echoed = entry.remote_name.as_deref().is_some_and(|name| {
            name.split_whitespace().any(|word| {
                // A display name may contain a dial string without a host.
                let token = format!("{word}@");
                sip::diagnostics::redact_meetings(&token) != token
            })
        });
        if public != entry.remote_uri || echoed {
            entry.remote_uri = public;
            entry.remote_name = None;
        }
    }
    entries
}

/// Export a comprehensive diagnostic report as JSON
#[tauri::command]
pub async fn export_diagnostic_report(
    manager: State<'_, SipManager>,
    app: tauri::AppHandle,
    call_history: Vec<CallHistoryEntry>,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<Option<String>, String> {
    let Some(file_path) = ask_save_path(
        &app,
        title,
        export_file_name("aria-diagnostic-report", "json"),
        filter_name,
        "json",
    )
    .await
    else {
        return Ok(None);
    };
    let system_status = manager.get_system_status().await;
    let sip_logs = manager.get_diagnostics().await;

    let call_history = public_history(call_history);
    let report = serde_json::json!({
        "exportedAt": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
        "version": env!("CARGO_PKG_VERSION"),
        "systemStatus": system_status,
        "sipMessageCount": sip_logs.len(),
        "callHistory": call_history,
        "callHistoryCount": call_history.len(),
    });

    let json_str = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("Failed to serialize report: {}", e))?;

    std::fs::write(&file_path, &json_str).map_err(|e| format!("Failed to write file: {}", e))?;

    Ok(Some(file_path.to_string_lossy().into_owned()))
}

/// Export PCAP for a specific call (filtered by SIP Call-ID)
#[tauri::command]
pub async fn export_call_pcap(
    manager: State<'_, SipManager>,
    app: tauri::AppHandle,
    sip_call_id: String,
    default_name: Option<String>,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<Option<String>, String> {
    let logs = manager.get_diagnostics().await;
    let filtered: Vec<_> = logs
        .into_iter()
        .filter(|l| l.call_id.as_deref() == Some(&sip_call_id))
        .collect();

    if filtered.is_empty() {
        return Err("No SIP messages found for this call".into());
    }

    // The suggested name is display-only: the dialog decides the real path.
    let default_name = default_name
        .filter(|n| {
            n.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
        .unwrap_or_else(|| export_file_name("aria-call", "pcap"));
    let Some(file_path) = ask_save_path(&app, title, default_name, filter_name, "pcap").await
    else {
        return Ok(None);
    };
    std::fs::write(&file_path, build_pcap(&filtered))
        .map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(Some(file_path.to_string_lossy().into_owned()))
}

/// Get SIP message trace for a specific call
#[tauri::command]
pub async fn get_call_sip_trace(
    manager: State<'_, SipManager>,
    sip_call_id: String,
) -> Result<Vec<serde_json::Value>, String> {
    let logs = manager.get_diagnostics().await;
    let filtered: Vec<_> = logs
        .into_iter()
        .filter(|l| l.call_id.as_deref() == Some(&sip_call_id))
        .map(|l| serde_json::to_value(l).unwrap_or_default())
        .collect();
    Ok(filtered)
}

/// Export call history as CSV
#[tauri::command]
pub async fn export_call_history_csv(
    app: tauri::AppHandle,
    call_history: Vec<CallHistoryEntry>,
    title: Option<String>,
    filter_name: Option<String>,
) -> Result<Option<String>, String> {
    let Some(file_path) = ask_save_path(
        &app,
        title,
        export_file_name("aria-call-history", "csv"),
        filter_name,
        "csv",
    )
    .await
    else {
        return Ok(None);
    };
    std::fs::write(&file_path, call_history_csv(call_history))
        .map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(Some(file_path.to_string_lossy().into_owned()))
}

fn call_history_csv(call_history: Vec<CallHistoryEntry>) -> String {
    let mut csv = String::from(
        "ID,Remote URI,Remote Name,Direction,Start Time,Duration (s),Missed,Recording Path\n",
    );
    for entry in public_history(call_history) {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            csv_field(&entry.id),
            csv_field(&entry.remote_uri),
            csv_field(entry.remote_name.as_deref().unwrap_or("")),
            csv_field(&entry.direction),
            entry.start_time,
            entry.duration,
            entry.missed,
            csv_field(entry.recording_path.as_deref().unwrap_or(""))
        ));
    }
    csv
}

// ── Audio Device Testing ─────────────────────────────────────────────────────

/// Start capturing from the selected input device and measuring RMS levels.
/// The levels are returned by `get_audio_levels` when no call is active.
#[tauri::command]
pub fn start_audio_test(
    test_manager: State<'_, AudioTestManager>,
    device_name: Option<String>,
) -> Result<(), String> {
    test_manager.start_input_test(device_name.as_deref())
}

/// Stop the input device test.
#[tauri::command]
pub fn stop_audio_test(test_manager: State<'_, AudioTestManager>) -> Result<(), String> {
    test_manager.stop_input_test();
    Ok(())
}

/// Play a brief test tone through the selected output device.
#[tauri::command]
pub fn play_test_tone(
    test_manager: State<'_, AudioTestManager>,
    device_name: Option<String>,
) -> Result<(), String> {
    test_manager.play_test_tone(device_name.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sip::diagnostics::{DiagnosticLog, MessageDirection};

    fn qr(
        server: &str,
        user: &str,
        name: Option<&str>,
        transport: Option<&str>,
    ) -> QrProvisionPayload {
        QrProvisionPayload {
            server: server.into(),
            port: 5060,
            username: user.into(),
            password: format!("pw-{}", uuid::Uuid::new_v4()),
            display_name: name.map(Into::into),
            transport: transport.map(Into::into),
        }
    }

    #[test]
    fn a_qr_account_keeps_valid_fields_and_cleans_the_name() {
        let a = qr_account(qr(
            "PBX.Example.com",
            "1001",
            Some("Front \"Desk\" <1>\r\n"),
            Some("tls"),
        ))
        .unwrap();
        assert_eq!(a.domain, "pbx.example.com");
        assert_eq!(a.registrar.as_deref(), Some("pbx.example.com"));
        assert_eq!(a.username, "1001");
        assert_eq!(a.display_name, "Front Desk 1");
        assert_eq!(a.transport, sip::TransportType::Tls);
        assert!(!a.tls_insecure && !a.auto_record);
        let b = qr_account(qr("10.0.0.5", "alice.smith", None, None)).unwrap();
        assert_eq!(b.display_name, "alice.smith");
        assert_eq!(b.transport, sip::TransportType::Udp);
    }

    #[test]
    fn a_qr_account_with_a_bad_field_is_refused() {
        for (server, user, transport) in [
            ("pbx.example.com\r\nVia: x", "1001", None),
            ("pbx.example.com:5061", "1001", None),
            ("sip:pbx.example.com", "1001", None),
            ("", "1001", None),
            ("pbx.example.com", "10 01", None),
            ("pbx.example.com", "1001@evil", None),
            ("pbx.example.com", "1001<", None),
            ("pbx.example.com", "", None),
            ("pbx.example.com", "1001", Some("sctp")),
        ] {
            assert!(
                qr_account(qr(server, user, None, transport)).is_err(),
                "accepted {server:?} {user:?} {transport:?}"
            );
        }
        let mut zero_port = qr("pbx.example.com", "1001", None, None);
        zero_port.port = 0;
        assert!(qr_account(zero_port).is_err());
        let mut bad_password = qr("pbx.example.com", "1001", None, None);
        bad_password.password = "a\r\nb".into();
        assert!(qr_account(bad_password).is_err());
    }

    #[test]
    fn build_info_serializes_for_the_about_screen() {
        let json = serde_json::to_value(build_info()).unwrap();
        assert_eq!(json["os"], std::env::consts::OS);
        assert_eq!(json["arch"], std::env::consts::ARCH);
        assert!(json["release"].is_boolean());
        // No commit is `null`, never an empty string the UI would print.
        assert!(json["commit"].is_null() || json["commit"].as_str().is_some_and(|c| !c.is_empty()));
    }

    fn make_log(call_id: Option<&str>, direction: MessageDirection, remote: &str) -> DiagnosticLog {
        DiagnosticLog {
            timestamp: 1710000000000,
            account_id: "test-account".to_string(),
            direction,
            remote_addr: remote.to_string(),
            summary: "INVITE sip:bob@example.com SIP/2.0".to_string(),
            raw: format!(
                "INVITE sip:bob@example.com SIP/2.0\r\n\
                 Call-ID: {}\r\n\
                 \r\n",
                call_id.unwrap_or("no-id")
            ),
            call_id: call_id.map(String::from),
        }
    }

    /// A payload with only the fields the frontend has always sent. Used to
    /// pin down what the optional fields fall back to.
    fn minimal_config_json() -> serde_json::Value {
        serde_json::json!({
            "displayName": "Test User",
            "username": "testuser",
            "domain": "example.com",
            "password": "secret",
            "transport": "udp",
            "port": 5060,
            "registrar": null,
            "outboundProxy": null,
            "authUsername": null,
        })
    }

    #[test]
    fn omitted_auto_record_defaults_to_off() {
        let config: SipAccountConfig = serde_json::from_value(minimal_config_json())
            .expect("minimal payload should deserialize");

        // Regression: this defaulted to true, so a payload that omitted
        // autoRecord recorded every call regardless of the user's setting.
        assert!(!config.auto_record);
    }

    #[test]
    fn auto_record_round_trips_when_present() {
        for enabled in [true, false] {
            let mut json = minimal_config_json();
            json["autoRecord"] = serde_json::Value::Bool(enabled);
            let config: SipAccountConfig =
                serde_json::from_value(json).expect("payload should deserialize");
            assert_eq!(config.auto_record, enabled);
        }
    }

    #[test]
    fn recording_tone_is_off_unless_asked_for() {
        let config: SipAccountConfig = serde_json::from_value(minimal_config_json())
            .expect("minimal payload should deserialize");
        assert!(!config.recording_tone);
        assert_eq!(config.recording_tone_repeat_secs, 0);
    }

    #[test]
    fn recording_tone_round_trips_when_present() {
        let mut json = minimal_config_json();
        json["recordingTone"] = serde_json::Value::Bool(true);
        json["recordingToneRepeatSecs"] = serde_json::json!(30);
        let config: SipAccountConfig =
            serde_json::from_value(json).expect("payload should deserialize");
        assert!(config.recording_tone);
        assert_eq!(config.recording_tone_repeat_secs, 30);
    }

    #[test]
    fn auth_realm_round_trips_when_present() {
        let mut json = minimal_config_json();
        json["authRealm"] = serde_json::Value::String("teliax.com".into());
        let config: SipAccountConfig =
            serde_json::from_value(json).expect("payload should deserialize");
        assert_eq!(config.auth_realm.as_deref(), Some("teliax.com"));

        // Absent means "no override", not a deserialization error — this is why
        // dropping the field from the payload failed silently instead of loudly.
        let absent: SipAccountConfig = serde_json::from_value(minimal_config_json()).unwrap();
        assert_eq!(absent.auth_realm, None);
    }

    /// Accounts saved before `tlsServerName` existed send no such field and
    /// must keep their old TLS name selection.
    #[test]
    fn tls_server_name_is_optional() {
        let absent: SipAccountConfig = serde_json::from_value(minimal_config_json()).unwrap();
        assert_eq!(absent.tls_server_name, None);
        let mut json = minimal_config_json();
        json["tlsServerName"] = serde_json::Value::String("sip.ariaroute.com".into());
        let config: SipAccountConfig = serde_json::from_value(json).unwrap();
        assert_eq!(config.tls_server_name.as_deref(), Some("sip.ariaroute.com"));
    }

    #[test]
    fn test_build_pcap_produces_valid_header() {
        let logs = vec![make_log(
            Some("call-1"),
            MessageDirection::Sent,
            "10.0.0.1:5060",
        )];
        let pcap = build_pcap(&logs);

        // PCAP magic number (little-endian): 0xa1b2c3d4
        assert_eq!(pcap[0..4], [0xd4, 0xc3, 0xb2, 0xa1]);
        // Version 2.4
        assert_eq!(pcap[4..6], 2u16.to_le_bytes());
        assert_eq!(pcap[6..8], 4u16.to_le_bytes());
        // Link type 228 (LINKTYPE_IPV4)
        assert_eq!(pcap[20..24], 228u32.to_le_bytes());
    }

    #[test]
    fn test_build_pcap_empty_logs() {
        let pcap = build_pcap(&[]);
        // Just global header (24 bytes)
        assert_eq!(pcap.len(), 24);
    }

    #[test]
    fn test_build_pcap_sent_vs_received_direction() {
        let sent = vec![make_log(
            Some("c1"),
            MessageDirection::Sent,
            "10.0.0.2:5060",
        )];
        let recv = vec![make_log(
            Some("c1"),
            MessageDirection::Received,
            "10.0.0.2:5060",
        )];

        let pcap_sent = build_pcap(&sent);
        let pcap_recv = build_pcap(&recv);

        // Both should produce valid PCAPs with different IP address ordering
        assert!(pcap_sent.len() > 24);
        assert!(pcap_recv.len() > 24);
        // The IP headers should differ (source/dest swapped)
        assert_ne!(pcap_sent[24..], pcap_recv[24..]);
    }

    #[test]
    fn test_build_pcap_multiple_packets() {
        let logs = vec![
            make_log(Some("call-1"), MessageDirection::Sent, "10.0.0.1:5060"),
            make_log(Some("call-1"), MessageDirection::Received, "10.0.0.1:5060"),
            make_log(Some("call-2"), MessageDirection::Sent, "10.0.0.2:5060"),
        ];
        let pcap = build_pcap(&logs);
        // Should have global header + 3 packets
        assert!(pcap.len() > 24 * 3);
    }

    #[test]
    fn test_build_pcap_filter_by_call_id() {
        let logs = vec![
            make_log(Some("call-A"), MessageDirection::Sent, "10.0.0.1:5060"),
            make_log(Some("call-B"), MessageDirection::Sent, "10.0.0.1:5060"),
            make_log(Some("call-A"), MessageDirection::Received, "10.0.0.1:5060"),
        ];

        // Filter to only call-A
        let filtered: Vec<_> = logs
            .into_iter()
            .filter(|l| l.call_id.as_deref() == Some("call-A"))
            .collect();
        assert_eq!(filtered.len(), 2);

        let pcap = build_pcap(&filtered);
        assert!(pcap.len() > 24);
    }

    #[test]
    fn test_chrono_format() {
        let formatted = chrono_format(1710000000000);
        // Should produce HH:MM:SS.mmm format
        assert_eq!(formatted.len(), 12);
        assert!(formatted.contains(':'));
        assert!(formatted.contains('.'));
    }
    #[test]
    fn csv_fields_cannot_break_out_of_their_cell() {
        assert_eq!(csv_field("Bob"), "\"Bob\"");
        assert_eq!(csv_field("Bob\", \"x"), "\"Bob\"\", \"\"x\"");
    }

    #[test]
    fn csv_fields_starting_like_a_formula_are_made_text() {
        assert_eq!(
            csv_field("=HYPERLINK(\"http://evil\")"),
            "\"'=HYPERLINK(\"\"http://evil\"\")\""
        );
        assert_eq!(csv_field("+15551234567"), "\"'+15551234567\"");
        assert_eq!(csv_field("-"), "\"'-\"");
        assert_eq!(csv_field("@x"), "\"'@x\"");
    }

    #[test]
    fn history_exports_drop_legacy_meeting_credentials_and_gateway_echoes() {
        let rows = || {
            vec![
                CallHistoryEntry {
                    id: "abc".into(),
                    remote_uri: "sips:123456789.passcode==..54321@gateway.test".into(),
                    remote_name: Some("Meeting 123456789.passcode==..54321".into()),
                    direction: "outbound".into(),
                    start_time: 1,
                    duration: 2,
                    missed: false,
                    recording_path: None,
                },
                CallHistoryEntry {
                    id: "def".into(),
                    remote_uri: "sip:123456789@gateway.test".into(),
                    remote_name: Some(
                        "Gateway <sip:123456789%2Epasscode..54321@gateway.test>".into(),
                    ),
                    direction: "inbound".into(),
                    start_time: 3,
                    duration: 4,
                    missed: false,
                    recording_path: None,
                },
            ]
        };
        let entries = public_history(rows());
        let report = serde_json::to_string(&entries).unwrap();
        assert!(!report.contains("passcode") && !report.contains("54321"));
        assert!(entries.iter().all(|e| e.remote_name.is_none()));
        let csv = call_history_csv(rows());
        assert!(!csv.contains("passcode") && !csv.contains("54321"));
        assert!(csv.contains("sips:123456789.REDACTED@gateway.test"));
    }

    #[test]
    fn call_history_csv_quotes_every_text_column() {
        let rows = vec![CallHistoryEntry {
            id: "abc".into(),
            remote_uri: "sip:1001@pbx".into(),
            remote_name: Some("=cmd|' /C calc'!A0".into()),
            direction: "inbound".into(),
            start_time: 1,
            duration: 2,
            missed: false,
            recording_path: None,
        }];
        let csv = call_history_csv(rows);
        let line = csv.lines().nth(1).unwrap();
        assert_eq!(
            line,
            "\"abc\",\"sip:1001@pbx\",\"'=cmd|' /C calc'!A0\",\"inbound\",1,2,false,\"\""
        );
    }

    #[test]
    fn validates_addressed_sip_targets_before_sending() {
        for valid in [
            "sip:Alice.Sales+2@pbx.example:5070",
            "sips:someone@pbx.example",
            "sip:101@[2001:db8::1]:5080",
            "alice@host",
            "sip:*123%23@host",
            "sip:101@host;user=phone",
            "sip:abc@host;transport=tcp",
        ] {
            assert_eq!(checked_target(valid), Ok(valid));
        }
        for invalid in [
            "sip:alice",
            "sips:1001",
            "sips:alice@host;transport=udp",
            "sip:@pbx",
            "sip:a@",
            "sip:alice@@host",
            "sip:a@host:0",
            "sip:a@host:65536",
            "sip:a@host:abc",
            "mailto:a@host",
            "sip:user:secret@host",
            "sip:user@host?Subject=test",
            "sip:a%0D%0A@host",
            "sip:a%00@host",
            "sip:a%zz@host",
            "sip:user@host;method=BYE",
            "sip:user@host>",
            "sip:a@host..org",
            "sip:a@[wrong]",
        ] {
            assert!(checked_target(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn dial_targets_with_line_breaks_or_spaces_are_rejected() {
        assert_eq!(
            checked_target("  sip:bob@pbx.example  "),
            Ok("sip:bob@pbx.example")
        );
        assert!(checked_target("sip:bob@pbx.example\r\nX-Injected: x").is_err());
        assert!(checked_target("1001 ").is_ok());
        assert!(checked_target("10 01").is_err());
        assert!(checked_target("").is_err());
    }
}

// ── On-device transcription ─────────────────────────────────────────────────
//
// Every one of these is `async` so Tauri runs it on a worker rather than the
// UI thread: `ai_transcribe_recording` in particular blocks for as long as
// inference takes, which is seconds to minutes.

#[tauri::command]
pub async fn ai_available() -> bool {
    crate::ai::ai_available()
}

#[tauri::command]
pub async fn ai_models() -> Result<Vec<crate::ai::AiModelDto>, String> {
    crate::ai::models()
}

#[tauri::command]
pub async fn ai_start_download(model_id: String) -> Result<(), String> {
    crate::ai::start_download(&model_id)
}

#[tauri::command]
pub async fn ai_download_progress(
    model_id: String,
) -> Result<Option<crate::ai::AiDownloadProgressDto>, String> {
    crate::ai::download_progress(&model_id)
}

#[tauri::command]
pub async fn ai_cancel_download(model_id: String) -> Result<(), String> {
    crate::ai::cancel_download(&model_id)
}

#[tauri::command]
pub async fn ai_delete_model(model_id: String) -> Result<u64, String> {
    crate::ai::delete_model(&model_id)
}

/// Transcribe a call recording that is already on disk.
#[tauri::command]
pub async fn ai_transcribe_recording(
    app: tauri::AppHandle,
    call_id: String,
    wav_path: String,
    remote_label: Option<String>,
) -> Result<crate::ai::AiInsightDto, String> {
    let path = confine_to(&recordings_root(&app)?, &wav_path)?;
    let remote_label = remote_label.unwrap_or_default();
    // Inference is CPU-bound and blocking, so it must not sit on an async
    // worker that other commands are waiting to use.
    tokio::task::spawn_blocking(move || {
        crate::ai::transcribe_recording(&call_id, &path, &remote_label)
    })
    .await
    .map_err(|e| format!("transcription task failed: {e}"))?
}

#[tauri::command]
pub async fn ai_insights(
    limit: u32,
    offset: u32,
) -> Result<Vec<crate::ai::AiInsightSummaryDto>, String> {
    crate::ai::insights(limit, offset)
}

#[tauri::command]
pub async fn ai_insight(call_id: String) -> Result<Option<crate::ai::AiInsightDto>, String> {
    crate::ai::insight(&call_id)
}

#[tauri::command]
pub async fn ai_delete_insight(call_id: String) -> Result<bool, String> {
    crate::ai::delete_insight(&call_id)
}

#[tauri::command]
pub async fn ai_clear_insights() -> Result<u64, String> {
    crate::ai::clear_insights()
}

#[tauri::command]
pub async fn ai_auto_transcribe() -> bool {
    crate::ai::auto_transcribe()
}

#[tauri::command]
pub async fn ai_set_auto_transcribe(enabled: bool) -> Result<(), String> {
    crate::ai::set_auto_transcribe(enabled)
}

// ── Visual voicemail (Aria PBX) ─────────────────────────────────────────────

use crate::pbx_binding::PbxBindings;
use crate::voicemail::{Mailbox, Message as VoicemailMessage, VoicemailError, VoicemailState};

/// The account's SIP password from the credential store, for signing in to
/// the PBX API. Read off the main thread like `get_credential`, since the
/// keychain can block on an unlock prompt.
async fn voicemail_password(account_id: &str) -> Result<String, VoicemailError> {
    let id = account_id.to_string();
    tokio::task::spawn_blocking(move || get_credential_blocking(&id))
        .await
        .map_err(|e| VoicemailError::Network(format!("keychain task failed: {e}")))?
        .map_err(VoicemailError::Network)?
        .filter(|p| !p.is_empty())
        .ok_or(VoicemailError::NoPassword)
}

/// The mailbox's messages, newest first.
#[tauri::command]
pub async fn voicemail_list(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<Vec<VoicemailMessage>, VoicemailError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = voicemail_password(&mailbox.account_id).await?;
    state.list(&mailbox, &password).await
}

/// Country and effective calling services for the active account.
#[tauri::command]
pub async fn pbx_account_info(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<crate::voicemail::AccountInfo, VoicemailError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = voicemail_password(&mailbox.account_id).await?;
    state.account_info(&mailbox, &password).await
}

#[tauri::command]
pub async fn voicemail_mark_read(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    message_id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), VoicemailError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = voicemail_password(&mailbox.account_id).await?;
    state.mark_read(&mailbox, &password, &message_id).await
}

#[tauri::command]
pub async fn voicemail_delete(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    message_id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), VoicemailError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = voicemail_password(&mailbox.account_id).await?;
    state.delete(&mailbox, &password, &message_id).await?;
    // The message is gone from the PBX, so its on-device transcript goes too.
    // A failure here leaves a stale row, which does no harm, so it is only logged.
    if let Err(e) = crate::ai::forget_voicemail_transcript(
        &mailbox.account_id,
        &message_id,
        crate::ai::delete_insight,
    ) {
        log::warn!("could not remove the transcript of a deleted voicemail: {e}");
    }
    Ok(())
}

/// The message's audio (WAV) as raw bytes over the binary IPC channel; the
/// frontend turns it into a `blob:` URL for an `<audio>` element.
#[tauri::command]
pub async fn voicemail_audio(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    message_id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<tauri::ipc::Response, VoicemailError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = voicemail_password(&mailbox.account_id).await?;
    let bytes = state.audio(&mailbox, &password, &message_id).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Transcribe a voicemail with the speech model on this device.
///
/// A transcript already stored is returned without fetching the audio again.
/// The audio is read from the PBX as it already is for playback, and the
/// transcription runs locally; nothing new is sent anywhere.
#[tauri::command]
pub async fn voicemail_transcribe_local(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    message_id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<crate::ai::AiInsightDto, String> {
    if !crate::ai::ai_available() {
        return Err("this build was made without transcription support".to_string());
    }
    let key = crate::ai::voicemail_call_id(&mailbox.account_id, &message_id);
    if let Some(stored) = crate::ai::insight(&key)? {
        if crate::ai::is_voicemail_transcript_cached(&stored) {
            return Ok(stored);
        }
    }
    let mailbox = bindings
        .resolve(&mailbox.account_id)
        .map_err(|e| e.to_string())?;
    let password = voicemail_password(&mailbox.account_id)
        .await
        .map_err(|e| e.to_string())?;
    let wav = state
        .audio(&mailbox, &password, &message_id)
        .await
        .map_err(|e| e.to_string())?;
    // Inference takes seconds to minutes, so it runs off the async runtime.
    let account_id = mailbox.account_id.clone();
    match tokio::task::spawn_blocking(move || {
        crate::ai::transcribe_voicemail(&account_id, &message_id, &wav)
    })
    .await
    {
        Ok(result) => result,
        Err(e) => Err(format!("transcription task failed: {e}")),
    }
}

/// The transcript already made for this voicemail on this device, or null.
/// Never fetches audio and never runs the model.
#[tauri::command]
pub fn voicemail_stored_transcript(
    mailbox: Mailbox,
    message_id: String,
) -> Result<Option<crate::ai::AiInsightDto>, String> {
    if !crate::ai::ai_available() {
        return Ok(None);
    }
    let key = crate::ai::voicemail_call_id(&mailbox.account_id, &message_id);
    Ok(crate::ai::insight(&key)?.filter(crate::ai::is_voicemail_transcript_cached))
}

/// Write an iCalendar file to the app's private cache folder and hand it to the
/// OS, which opens it in the user's calendar app. Going through the OS needs no
/// calendar permission, and the user confirms the event in their own app.
#[tauri::command]
pub fn open_calendar_file(
    app: tauri::AppHandle,
    file_name: String,
    contents: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join(crate::calendar_file::DIR_NAME);
    let stem = crate::ai::safe_file_stem(&file_name);
    let path = crate::calendar_file::write_new(&dir, &stem, &contents)?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

// ── Business texting (Aria PBX) ─────────────────────────────────────────────

use crate::messaging::{self, MessagingError, MessagingLive, Outgoing};
use tauri::Emitter;

async fn messaging_password(account_id: &str) -> Result<String, MessagingError> {
    Ok(voicemail_password(account_id).await?)
}

#[tauri::command]
pub async fn messaging_inboxes(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    messaging::inboxes(&state, &mailbox, &password).await
}

#[tauri::command]
pub async fn messaging_conversations(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    did_id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    messaging::conversations(&state, &mailbox, &password, &did_id).await
}

#[tauri::command]
pub async fn messaging_thread(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    did_id: String,
    number: String,
    before: Option<String>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    messaging::thread(
        &state,
        &mailbox,
        &password,
        &did_id,
        &number,
        before.as_deref(),
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn messaging_send(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    did_id: String,
    to: String,
    body: String,
    attachment_ids: Vec<String>,
    idempotency_key: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    let out = Outgoing {
        did_id: &did_id,
        to: &to,
        body: &body,
        attachment_ids: &attachment_ids,
        idempotency_key: &idempotency_key,
    };
    messaging::send(&state, &mailbox, &password, &out).await
}

/// Upload a picture for an MMS. The file is the raw request body (not a JSON
/// array of numbers); the mailbox and file name ride in headers.
#[tauri::command]
pub async fn messaging_upload(
    request: tauri::ipc::Request<'_>,
    bindings_state: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    let bad = |m: &str| MessagingError {
        kind: "malformed",
        message: m.to_string(),
        status: None,
        field: None,
    };
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(bad("The picture was not sent as raw bytes."));
    };
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mailbox: Mailbox =
        serde_json::from_str(&header("x-mailbox").ok_or_else(|| bad("No mailbox."))?)
            .map_err(|_| bad("Unreadable mailbox."))?;
    // The name travels percent-encoded: header values are ASCII.
    let file_name = header("x-file-name")
        .map(|n| percent_decode(&n))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "picture".to_string());
    let mailbox = bindings_state.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    messaging::upload(&state, &mailbox, &password, &file_name, bytes).await
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tauri::command]
pub async fn messaging_attachment(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    id: String,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<tauri::ipc::Response, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    let bytes = messaging::attachment(&state, &mailbox, &password, &id).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Open (or reopen) the account's live event stream. Emits `messaging-sms`
/// per arrived text and `messaging-live` as the stream goes up or down.
#[tauri::command]
pub async fn messaging_listen(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    app: tauri::AppHandle,
    state: State<'_, std::sync::Arc<VoicemailState>>,
    live: State<'_, MessagingLive>,
) -> Result<(), MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    let account_id = mailbox.account_id.clone();
    let (on_app, call_app, dir_app, live_app) = (app.clone(), app.clone(), app.clone(), app);
    let (call_id, dir_id, live_id) = (account_id.clone(), account_id.clone(), account_id.clone());
    let task = messaging::listen(
        state.inner().clone(),
        mailbox,
        password,
        move |event| {
            let _ = on_app.emit("messaging-sms", event);
        },
        move |event| {
            let _ = call_app.emit(
                "pbx-call-event",
                serde_json::json!({ "accountId": call_id, "event": event }),
            );
        },
        move |version| {
            let _ = dir_app.emit(
                "pbx-directory-changed",
                serde_json::json!({ "accountId": dir_id, "version": version }),
            );
        },
        move |up| {
            let _ = live_app.emit(
                "messaging-live",
                serde_json::json!({ "accountId": live_id, "live": up }),
            );
        },
    );
    live.start(&account_id, task);
    Ok(())
}

#[tauri::command]
pub fn messaging_stop(account_id: String, live: State<'_, MessagingLive>) {
    live.stop(&account_id);
}

// ── The company directory (Aria PBX) ───────────────────────────────────────

use crate::directory::{DirectoryReply, DirectoryState};

/// The directory as last fetched (memory, else the sealed copy on disk),
/// without asking the PBX: names for the first call after a restart.
#[tauri::command]
pub async fn directory_cached(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    directory: State<'_, std::sync::Arc<DirectoryState>>,
) -> Result<Option<DirectoryReply>, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let directory = directory.inner().clone();
    tokio::task::spawn_blocking(move || directory.cached(&mailbox))
        .await
        .map_err(|e| VoicemailError::Network(format!("cache task failed: {e}")).into())
}

/// Fetch the directory if it changed. `supported: false` is a PBX without
/// the route, which the app answers by hiding the Company list.
#[tauri::command]
pub async fn directory_refresh(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
    directory: State<'_, std::sync::Arc<DirectoryState>>,
) -> Result<DirectoryReply, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    directory.refresh(&state, &mailbox, &password).await
}

/// A person's photo (JPEG) at 96 or 192 pixels; an empty answer when they
/// have none.
#[tauri::command]
pub async fn directory_photo(
    mailbox: Mailbox,
    extension_id: String,
    size: u16,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
    directory: State<'_, std::sync::Arc<DirectoryState>>,
) -> Result<tauri::ipc::Response, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    let bytes = directory
        .photo(&state, &mailbox, &password, &extension_id, size)
        .await?;
    Ok(tauri::ipc::Response::new(bytes.unwrap_or_default()))
}

/// Set the signed-in user's photo. The picture is the raw request body; the
/// mailbox and the picture's type ride in headers (`x-mailbox`,
/// `x-content-type`).
#[tauri::command]
pub async fn me_photo_upload(
    request: tauri::ipc::Request<'_>,
    bindings_state: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), MessagingError> {
    let bad = |m: &str| MessagingError {
        kind: "malformed",
        message: m.to_string(),
        status: None,
        field: None,
    };
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(bad("The photo was not sent as raw bytes."));
    };
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mailbox: Mailbox =
        serde_json::from_str(&header("x-mailbox").ok_or_else(|| bad("No mailbox."))?)
            .map_err(|_| bad("Unreadable mailbox."))?;
    let content_type = header("x-content-type").unwrap_or_default();
    // Refuse before touching the keychain.
    crate::directory::check_photo(&content_type, bytes.len())?;
    let mailbox = bindings_state.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    crate::directory::put_my_photo(&state, &mailbox, &password, &content_type, bytes.clone()).await
}

/// Remove the signed-in user's photo.
#[tauri::command]
pub async fn me_photo_remove(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    crate::directory::delete_my_photo(&state, &mailbox, &password).await
}

// ── Moving calls between devices, proximity and handoff (Aria PBX) ──────────

/// One of the signed-in user's `/api/v1/me/...` routes (see `pbx_me`).
#[tauri::command]
pub async fn pbx_me_request(
    mailbox: Mailbox,
    method: String,
    path: String,
    body: Option<serde_json::Value>,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<serde_json::Value, MessagingError> {
    // Refuse before touching the keychain.
    crate::pbx_me::check(&method, &path, body.as_ref())?;
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    crate::pbx_me::request(&state, &mailbox, &password, &method, &path, body).await
}

/// Remember a move this app asked the PBX for, so the INVITE that carries its
/// `X-Aria-Move` is answered without ringing. Revoked by `callmove_forget`; expires after 35 seconds.
#[tauri::command]
pub fn callmove_expect(account_id: String, move_id: String) -> Result<(), String> {
    if crate::sip::call_move::pending().register(&account_id, &move_id, std::time::Instant::now()) {
        Ok(())
    } else {
        Err("not a move id".into())
    }
}

/// Revoke a move registered with `callmove_expect` (it failed or timed out in
/// the UI): its INVITE, if it still comes, rings rather than being answered.
#[tauri::command]
pub fn callmove_forget(account_id: String, move_id: String) {
    crate::sip::call_move::pending().forget(&account_id, &move_id);
}

/// A move request is about to be posted: an INVITE with `X-Aria-Move` that
/// arrives before its 202 is held (up to 2 s) instead of ringing.
#[tauri::command]
pub fn callmove_request_started(account_id: String) {
    let _ = account_id;
    crate::sip::call_move::pending().request_started(std::time::Instant::now());
}

/// The move request was answered or failed (always paired with the start).
#[tauri::command]
pub fn callmove_request_finished(account_id: String) {
    let _ = account_id;
    crate::sip::call_move::pending().request_finished();
}

/// This install's `+sip.instance` value, as the PBX matches it.
#[tauri::command]
pub fn sip_instance_urn() -> String {
    format!("urn:uuid:{}", crate::sip::instance_id())
}

/// Whether the screen is locked and how long the person has been idle.
#[tauri::command]
pub async fn desktop_context() -> crate::desktop_context::DesktopContext {
    tokio::task::spawn_blocking(crate::desktop_context::context)
        .await
        .unwrap_or(crate::desktop_context::DesktopContext {
            locked: false,
            idle_secs: 0,
        })
}

/// The contract's `network_hash` for this network, or null with no IPv4
/// default route. Salted by the signed-in user's extension id.
#[tauri::command]
pub async fn network_fingerprint(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<Option<String>, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    let extension_id = crate::pbx_me::extension_id(&state, &mailbox, &password).await?;
    Ok(tokio::task::spawn_blocking(move || {
        crate::desktop_context::network_fingerprint(&extension_id)
    })
    .await
    .ok()
    .flatten())
}

/// The signed-in user's extension id on the PBX, for the routes that name
/// it (the features of the extension, for Do Not Disturb).
#[tauri::command]
pub async fn pbx_me_extension_id(
    mailbox: Mailbox,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<String, MessagingError> {
    let mailbox = bindings.resolve(&mailbox.account_id)?;
    let password = messaging_password(&mailbox.account_id).await?;
    crate::pbx_me::extension_id(&state, &mailbox, &password).await
}

/// Whether this build and machine can do Bluetooth proximity (scan and advertise).
#[tauri::command]
pub fn ble_available(ble: State<'_, std::sync::Arc<crate::ble::BleState>>) -> bool {
    ble.available()
}

/// Start or stop hearing nearby devices' tokens (only while the person has
/// opted in to Bluetooth proximity and is signed in). Starting is what makes
/// the OS ask for Bluetooth permission.
#[tauri::command]
pub fn ble_set_scanning(
    on: bool,
    ble: State<'_, std::sync::Arc<crate::ble::BleState>>,
) -> Result<(), String> {
    ble.set_scanning(on).map_err(|e| e.to_string())
}

/// The tokens to send with the next proximity report: what was heard lately,
/// as `ble_seen` entries, or nothing when a report with tokens went out less
/// than ten seconds ago.
#[tauri::command]
pub fn ble_sightings(
    ble: State<'_, std::sync::Arc<crate::ble::BleState>>,
) -> Vec<crate::ble::Seen> {
    ble.sightings()
}

/// Where this device's token comes from: `GET /me/devices/current/ble-token`
/// for one account, through the same session as every other `me` route.
struct PbxTokenSource {
    mailbox: Mailbox,
    bindings: std::sync::Arc<PbxBindings>,
    state: std::sync::Arc<VoicemailState>,
}

impl crate::ble::TokenSource for PbxTokenSource {
    fn fetch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = crate::ble::FetchResult> + Send + '_>>
    {
        use crate::ble::FetchResult;
        Box::pin(async move {
            let Ok(mailbox) = self.bindings.resolve(&self.mailbox.account_id) else {
                return FetchResult::Failed;
            };
            let Ok(password) = messaging_password(&mailbox.account_id).await else {
                return FetchResult::Failed;
            };
            let path = format!(
                "/me/devices/current/ble-token?sip_instance={}",
                format!("urn:uuid:{}", crate::sip::instance_id()).replace(':', "%3A")
            );
            match crate::pbx_me::request(&self.state, &mailbox, &password, "GET", &path, None).await
            {
                Ok(v) => {
                    crate::ble::parse_issued(&v).map_or(FetchResult::Failed, FetchResult::Issued)
                }
                Err(e) => match e.status {
                    Some(403) => FetchResult::OptedOut,
                    Some(404) => FetchResult::Gone,
                    Some(429) => FetchResult::RateLimited,
                    _ => FetchResult::Failed,
                },
            }
        })
    }
}

/// Sends the proximity report (`POST /me/devices/current/proximity`) for one
/// account from the backend: the network hash and the Bluetooth tokens heard,
/// through the same session as every other `me` route. Run on a timer of the
/// backend, so a hidden or minimized window does not slow it.
struct PbxReporter {
    mailbox: Mailbox,
    bindings: std::sync::Arc<PbxBindings>,
    state: std::sync::Arc<VoicemailState>,
}

impl crate::ble::Reporter for PbxReporter {
    fn report(
        &self,
        seen: Vec<crate::ble::Seen>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = crate::ble::ReportOutcome> + Send + '_>>
    {
        use crate::ble::ReportOutcome;
        Box::pin(async move {
            let Ok(mailbox) = self.bindings.resolve(&self.mailbox.account_id) else {
                return ReportOutcome::Failed;
            };
            let Ok(password) = messaging_password(&mailbox.account_id).await else {
                return ReportOutcome::Failed;
            };
            // A network hash that cannot be made costs only itself.
            let hash = match crate::pbx_me::extension_id(&self.state, &mailbox, &password).await {
                Ok(extension_id) => tokio::task::spawn_blocking(move || {
                    crate::desktop_context::network_fingerprint(&extension_id)
                })
                .await
                .ok()
                .flatten(),
                Err(_) => None,
            };
            let mut body = serde_json::Map::new();
            if let Some(h) = hash {
                body.insert("network_hash".into(), h.into());
            }
            if !seen.is_empty() {
                body.insert(
                    "ble_seen".into(),
                    serde_json::to_value(&seen).unwrap_or_default(),
                );
            }
            if body.is_empty() {
                return ReportOutcome::Sent;
            }
            let path = format!(
                "/me/devices/current/proximity?sip_instance={}",
                format!("urn:uuid:{}", crate::sip::instance_id()).replace(':', "%3A")
            );
            match crate::pbx_me::request(
                &self.state,
                &mailbox,
                &password,
                "POST",
                &path,
                Some(serde_json::Value::Object(body)),
            )
            .await
            {
                Ok(_) => ReportOutcome::Sent,
                Err(e) if e.status == Some(403) => ReportOutcome::OptedOut,
                Err(_) => ReportOutcome::Failed,
            }
        })
    }
}

/// Start or stop reporting proximity from the backend for `mailbox` (while
/// the person has opted in and is signed in): every 12 seconds the tokens
/// heard, and at least every minute the network, whatever the window is doing.
#[tauri::command]
pub async fn ble_set_reporting(
    on: bool,
    mailbox: Option<Mailbox>,
    ble: State<'_, std::sync::Arc<crate::ble::BleState>>,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), String> {
    let reporter = mailbox.map(|mailbox| {
        std::sync::Arc::new(PbxReporter {
            mailbox,
            bindings: std::sync::Arc::clone(&bindings),
            state: std::sync::Arc::clone(&state),
        }) as std::sync::Arc<dyn crate::ble::Reporter>
    });
    ble.set_reporting(on, reporter).await;
    Ok(())
}

/// What the Bluetooth settings show of the radio: the last refusal of
/// scanning and advertising, and whether the PBX said the person opted out.
#[tauri::command]
pub fn ble_status(ble: State<'_, std::sync::Arc<crate::ble::BleState>>) -> crate::ble::BleStatus {
    ble.status()
}

/// The webview's own proximity report (on focus, say) reached the PBX with
/// the tokens `ble_sightings` gave: no more tokens for ten seconds.
#[tauri::command]
pub fn ble_mark_reported(ble: State<'_, std::sync::Arc<crate::ble::BleState>>) {
    ble.mark_reported();
}

/// Start or stop advertising this device's token, fetched from the PBX and
/// rotated every 15 minutes (only while the person has opted in and is signed
/// in). Starting is what makes the OS ask for Bluetooth permission.
#[tauri::command]
pub async fn ble_set_advertising(
    on: bool,
    mailbox: Option<Mailbox>,
    ble: State<'_, std::sync::Arc<crate::ble::BleState>>,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
    state: State<'_, std::sync::Arc<VoicemailState>>,
) -> Result<(), String> {
    let source = mailbox.map(|mailbox| {
        std::sync::Arc::new(PbxTokenSource {
            mailbox,
            bindings: std::sync::Arc::clone(&bindings),
            state: std::sync::Arc::clone(&state),
        }) as std::sync::Arc<dyn crate::ble::TokenSource>
    });
    ble.set_advertising(on, source).await;
    Ok(())
}

// ── Which PBX API an account's password may go to ───────────────────────────

/// Record the PBX API address for an account (from its Settings), after which
/// voicemail and texting use that address and no other. Binding an account
/// that has none, or the same address again, is silent; moving it to another
/// address is asked of the user in a native dialog the webview cannot answer.
#[tauri::command]
pub async fn pbx_bind(
    mailbox: Mailbox,
    app: tauri::AppHandle,
    bindings: State<'_, std::sync::Arc<PbxBindings>>,
) -> Result<(), VoicemailError> {
    use crate::pbx_binding::{binding_from, decide, Decision};
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let wanted = binding_from(&mailbox.api_url, &mailbox.extension, &mailbox.domain)?;
    let existing = bindings.get(&mailbox.account_id);
    match decide(existing.as_ref(), &wanted) {
        Decision::Unchanged => Ok(()),
        Decision::Add => {
            bindings.set(&mailbox.account_id, wanted);
            Ok(())
        }
        Decision::NeedsConfirmation => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .message(format!(
                    "Send this account's password to {} to sign in for voicemail and texting?\n\nIt was {}.",
                    wanted.api_url,
                    existing.map(|b| b.api_url).unwrap_or_default()
                ))
                .title("Change the PBX API address?")
                .buttons(MessageDialogButtons::OkCancelCustom("Change".into(), "Keep the old one".into()))
                .show(move |ok| {
                    let _ = tx.send(ok);
                });
            if rx.await.unwrap_or(false) {
                bindings.set(&mailbox.account_id, wanted);
                Ok(())
            } else {
                Err(VoicemailError::NotBound)
            }
        }
    }
}

// ── Live captions ───────────────────────────────────────────────────────────

use crate::captions::{CaptionManager, CaptionSettings, TauriSink};

#[tauri::command]
pub fn captions_settings(captions: State<'_, std::sync::Arc<CaptionManager>>) -> CaptionSettings {
    captions.settings()
}

/// Save the caption settings. Captions running under the old ones end; the
/// call screen starts them again under the new ones.
#[tauri::command]
pub fn captions_set_settings(
    settings: CaptionSettings,
    captions: State<'_, std::sync::Arc<CaptionManager>>,
) -> Result<CaptionSettings, String> {
    captions.set_settings(settings)
}

/// Start captions on a call. Refuses, with a code the call screen matches
/// on, unless the setting is on, the build has transcription, a speech model
/// is installed and the call has media.
#[tauri::command]
pub async fn captions_start(
    call_id: String,
    app: tauri::AppHandle,
    captions: State<'_, std::sync::Arc<CaptionManager>>,
    manager: State<'_, SipManager>,
) -> Result<(), String> {
    captions
        .start(
            &call_id,
            crate::ai::ai_available(),
            crate::ai::caption_transcriber,
            &*manager,
            std::sync::Arc::new(TauriSink { app }),
            tokio::runtime::Handle::current(),
        )
        .await
        .map_err(|e| e.code())
}

#[tauri::command]
pub fn captions_stop(call_id: String, captions: State<'_, std::sync::Arc<CaptionManager>>) {
    captions.stop(&call_id);
}
