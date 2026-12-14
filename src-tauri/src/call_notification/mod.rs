//! The desktop notification for a ringing call, taken away again once the
//! call stops ringing: answered here or on another device, hung up by the
//! caller, missed, declined, or moved. The notification plugin can show a
//! notification but cannot remove one on macOS or Windows (its
//! `remove_active` does nothing there), so a call left its notification in
//! Notification Center or the Action Center for good.
//!
//! Each call is known by a key (the call's id) from showing to dismissing:
//! - macOS: shown by the plugin, as before; removed from the delivered
//!   notifications by its title and text (see `macos.rs`).
//! - Windows: shown here as a toast tagged with the key, under the app id the
//!   plugin uses, and removed by that tag (see `toast.rs`).
//! - Linux: shown through `notify-rust`, whose handle closes it (see
//!   `linux.rs`).
//! - Elsewhere: shown by the plugin; dismissing does nothing.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tauri::{AppHandle, State};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod toast;

/// What is kept of a shown call notification until it is dismissed.
#[cfg(target_os = "linux")]
type Shown = linux::Handle;
#[cfg(target_os = "macos")]
type Shown = (String, String);
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
type Shown = ();

/// The call notifications shown and not yet dismissed, by key.
#[derive(Default)]
pub struct CallNotifications {
    shown: Mutex<HashMap<String, Shown>>,
}

impl CallNotifications {
    fn shown(&self) -> MutexGuard<'_, HashMap<String, Shown>> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The toast group of call notifications on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
const TOAST_GROUP: &str = "call";

/// A Windows toast tag holds at most 64 characters.
#[cfg_attr(not(windows), allow(dead_code))]
fn toast_tag(key: &str) -> String {
    key.chars().take(64).collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// The toast for a call: the title, then the text, with the default sound,
/// as `notify-rust` builds the plugin's toasts.
#[cfg_attr(not(windows), allow(dead_code))]
fn toast_xml(title: &str, body: &str) -> String {
    format!(
        r#"<toast duration="short"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        xml_escape(title),
        xml_escape(body)
    )
}

/// The app id the plugin sends toasts under: the PowerShell one while the
/// app runs from a Cargo target directory (not installed, so Windows knows no
/// app id for it), the bundle identifier otherwise. `dir` is the directory of
/// the executable.
#[cfg_attr(not(windows), allow(dead_code))]
fn toast_app_id<'a>(identifier: &'a str, dir: &str, sep: char) -> &'a str {
    let cargo = [
        format!("{sep}target{sep}debug"),
        format!("{sep}target{sep}release"),
    ];
    if cargo.iter().any(|end| dir.ends_with(end.as_str())) {
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe"
    } else {
        identifier
    }
}

#[cfg(windows)]
fn app_id(app: &AppHandle) -> String {
    let dir = tauri::utils::platform::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.display().to_string()))
        .unwrap_or_default();
    toast_app_id(&app.config().identifier, &dir, std::path::MAIN_SEPARATOR).to_owned()
}

/// Shows the notification of the ringing call `key`.
#[tauri::command]
pub async fn show_call_notification(
    app: AppHandle,
    state: State<'_, CallNotifications>,
    key: String,
    title: String,
    body: String,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let app_id = app_id(&app);
        let tag = toast_tag(&key);
        let xml = toast_xml(&title, &body);
        tauri::async_runtime::spawn_blocking(move || toast::show(&app_id, TOAST_GROUP, &tag, &xml))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        state.shown().insert(key, ());
    }
    #[cfg(target_os = "linux")]
    {
        let _ = &app;
        let shown = tauri::async_runtime::spawn_blocking(move || linux::show(&title, &body))
            .await
            .map_err(|e| e.to_string())?;
        if let Some(handle) = shown {
            state.shown().insert(key, handle);
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        use tauri_plugin_notification::NotificationExt;
        app.notification()
            .builder()
            .title(&title)
            .body(&body)
            .show()
            .map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        state.shown().insert(key, (title, body));
        #[cfg(not(target_os = "macos"))]
        state.shown().insert(key, ());
    }
    Ok(())
}

/// Removes the notification of the call `key`, which no longer rings. A key
/// with no notification is fine.
#[tauri::command]
pub async fn dismiss_call_notification(
    app: AppHandle,
    state: State<'_, CallNotifications>,
    key: String,
) -> Result<(), String> {
    let Some(shown) = state.shown().remove(&key) else {
        return Ok(());
    };
    #[cfg(windows)]
    {
        let () = shown;
        let app_id = app_id(&app);
        let tag = toast_tag(&key);
        tauri::async_runtime::spawn_blocking(move || toast::remove(&app_id, TOAST_GROUP, &tag))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        let _ = &app;
        tauri::async_runtime::spawn_blocking(move || linux::close(shown))
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        let (title, body) = shown;
        remove_on_macos(app, title, body, true);
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let () = shown;
        let _ = app;
    }
    Ok(())
}

/// How long after a dismissal that found nothing to look once more: the
/// plugin delivers in the background, so a call that stopped ringing at once
/// can be dismissed before its notification arrived.
#[cfg(target_os = "macos")]
const MACOS_RETRY: std::time::Duration = std::time::Duration::from_millis(1500);

/// The delivered-notification list belongs to the main thread.
#[cfg(target_os = "macos")]
fn remove_on_macos(app: AppHandle, title: String, body: String, retry: bool) {
    let main = app.clone();
    let _ = main.run_on_main_thread(move || {
        if macos::remove_delivered(&title, &body) == 0 && retry {
            std::thread::spawn(move || {
                std::thread::sleep(MACOS_RETRY);
                remove_on_macos(app, title, body, false);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_tag_is_the_key_cut_to_64_characters() {
        let id = "8f0c1a52-1e7b-4c55-9a2d-3b1f9e0c7d44";
        assert_eq!(toast_tag(id), id);
        let long = "x".repeat(80);
        assert_eq!(toast_tag(&long).chars().count(), 64);
        assert_eq!(toast_tag("é".repeat(70).as_str()).chars().count(), 64);
    }

    #[test]
    fn the_toast_carries_the_title_and_text_escaped() {
        let xml = toast_xml("Coming back", "Ann & Bob <Sales>\n+1 303 555 0100");
        assert_eq!(
            xml,
            "<toast duration=\"short\"><visual><binding template=\"ToastGeneric\">\
             <text>Coming back</text><text>Ann &amp; Bob &lt;Sales&gt;\n+1 303 555 0100</text>\
             </binding></visual></toast>"
        );
        assert_eq!(xml_escape(r#"a"b'c"#), "a&quot;b&apos;c");
    }

    #[test]
    fn toasts_go_under_the_app_id_the_plugin_uses() {
        let id = "com.5060solutions.aria";
        assert_eq!(toast_app_id(id, r"C:\Program Files\Aria", '\\'), id);
        assert!(
            toast_app_id(id, r"C:\src\aria\src-tauri\target\debug", '\\').contains("powershell")
        );
        assert!(
            toast_app_id(id, r"C:\src\aria\src-tauri\target\release", '\\').contains("powershell")
        );
        assert_eq!(toast_app_id(id, "/opt/aria/target/debugger", '/'), id);
    }
}
