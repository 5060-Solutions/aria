//! Moving a call's media when the far end's SDP changes mid-call.
//!
//! rtp-engine cannot redirect, re-key or re-codec a running session, so a
//! change means a new session. The PBX re-INVITEs Aria onto another relay
//! port (with a new SRTP key on an SRTP call) for every attended transfer
//! that lands on an Aria user; answering that 200 OK and carrying on with the
//! old session sent the user's audio to a released port and failed SRTP
//! authentication on everything coming back.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, RwLock};

use crate::sip::account::SrtpMode;
use crate::sip::builder;
use crate::sip::consent_tone;
use crate::sip::media::{self, MediaPlan};
use crate::sip::recording_parts;
use crate::sip::srtp_policy;
use crate::sip::{CallEvent, ManagerState, SipEvent};

/// How long a session that must keep its local port waits for the old one
/// to let go of it: rtp-engine's RTCP task only notices a stop on its next
/// five-second tick.
const SAME_PORT_RESTART_WINDOW: Duration = Duration::from_secs(6);

/// An answer may move a peer or re-key it after we have committed to a
/// local port. In either case re-bind just that pair, outside the state lock.
async fn start_on_offer_port(
    state: &Arc<RwLock<ManagerState>>,
    call_id: &str,
    plan: &MediaPlan,
    sdp: &str,
) -> Option<media::StartedMedia> {
    let deadline = tokio::time::Instant::now() + SAME_PORT_RESTART_WINDOW;
    loop {
        let alive = state
            .read()
            .await
            .find_call(call_id)
            .is_some_and(|(_, c)| c.is_established());
        if !alive {
            return None;
        }
        match media::start_call_media(plan, None, sdp).await {
            Ok(started) => {
                // Stay muted while waiting for the call lock. set_media
                // reapplies the latest hold and user mute state on attach.
                started.session.set_mute(true);
                return Some(started);
            }
            Err(e) if tokio::time::Instant::now() < deadline => {
                log::debug!(
                    "Media restart for call {} waiting for its port: {}",
                    call_id,
                    e
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => {
                log::error!("Could not restart media for call {}: {}", call_id, e);
                return None;
            }
        }
    }
}

/// Replace a call's media with a session on `plan`, on the same local port.
///
/// For the 200 OK that answers our offer differently from the 183 that came
/// before it: our offer named the port, so the new session must have it, and
/// waits (retrying) until the stopped early-media session has released it.
pub(crate) async fn restart_media_on_offer_port(
    state: Arc<RwLock<ManagerState>>,
    event_tx: mpsc::UnboundedSender<SipEvent>,
    call_id: String,
    plan: MediaPlan,
    sdp: String,
) {
    let Some(started) = start_on_offer_port(&state, &call_id, &plan, &sdp).await else {
        return;
    };
    let mut s = state.write().await;
    let (account_id, security_changed) = match s.find_call_mut(&call_id) {
        Some((account_id, call)) if call.is_established() && call.media().is_none() => {
            let security_changed = security_update(call, started.srtp_active);
            call.srtp_active = started.srtp_active;
            call.set_remote_rtp(plan.remote.addr);
            call.remote_media = Some(plan.remote.for_session(started.srtp_active));
            call.set_media(started.session);
            (account_id.to_string(), security_changed)
        }
        _ => {
            started.session.stop();
            return;
        }
    };
    let recording = s
        .find_call(&call_id)
        .and_then(|(_, call)| call.media())
        .and_then(|m| s.start_auto_record(&account_id, &call_id, m));
    drop(s);
    if let Some(event) = security_changed {
        let _ = event_tx.send(SipEvent::CallStateChanged(event));
    }
    if let Some(event) = recording {
        let _ = event_tx.send(SipEvent::RecordingStateChanged(event));
    }
}

/// The call event that moves the call screen's padlock, when a new session
/// changes whether `call`'s media is encrypted. It carries the call's state
/// as it is, so it changes nothing else on screen; the event forwarder adds
/// the signalling transport, as it does for every event with `srtp_active`.
fn security_update(call: &crate::sip::state::CallFSM, srtp_active: bool) -> Option<CallEvent> {
    (call.srtp_active != srtp_active).then(|| {
        let mut event = CallEvent::from_fsm(call, None);
        event.srtp_active = Some(srtp_active);
        event
    })
}

/// Answer a re-INVITE in an established call: the 200 OK (or a 488 when no
/// offered codec can be carried, or the new media cannot be started).
///
/// When the offer moves media — another address or port, codec, or SRTP key
/// — the call gets a new session on a new local port, and the answer names
/// that port. A plain session refresh (the same SDP again) leaves the running
/// session alone. The answer mirrors the offer's direction and keeps the
/// dialog's `o=` session id.
pub(crate) async fn answer_reinvite(
    state: &Arc<RwLock<ManagerState>>,
    event_tx: &mpsc::UnboundedSender<SipEvent>,
    call_id: &str,
    account_id: &str,
    text: &str,
    accept_video: bool,
) -> Option<String> {
    let offer = builder::request_body(text);
    let ctx = {
        let s = state.read().await;
        let account = s.get_account(account_id)?;
        let (_, call) = s.find_call(call_id)?;
        let la = account.local_addr?;
        let media_ip = call.sdp_public_ip.unwrap_or_else(|| {
            media::sdp_address(
                la.ip(),
                account.public_addr.map(|a| a.ip()),
                account.server_addr.map(|a| a.ip()),
            )
        });
        ReinviteContext {
            local_addr: la,
            username: account.config.username.clone(),
            codecs: account.config.codecs.clone(),
            srtp_mode: account.config.srtp_mode,
            media_ip: media_ip.to_string(),
            our_tag: call.dialog_tags().0,
            local_port: call.local_rtp_port,
            local_srtp_key: call.local_srtp_key.clone(),
            srtp_active: call.srtp_active,
            has_media: call.media().is_some(),
            current: call.remote_media.clone(),
            input_device: s.preferred_input_device.clone(),
            output_device: s.preferred_output_device.clone(),
        }
    };
    let ReinviteContext {
        local_addr,
        ref username,
        our_tag: ref tag,
        ..
    } = ctx;

    if !builder::has_media_sections(offer) {
        // Until a fresh video agreement, the offer below is voice only.
        let mut state = state.write().await;
        state.find_call_mut(call_id)?.1.video.disable();
        drop(state);
        // No offer: ours goes in the 200 and the answer comes in the ACK,
        // which nothing here reads yet. As before.
        let key = if ctx.srtp_active {
            ctx.local_srtp_key.as_deref()
        } else {
            None
        };
        return builder::build_200_ok_invite_srtp(
            text,
            local_addr,
            ctx.local_port,
            tag,
            Some(username),
            Some(&ctx.media_ip),
            key,
        );
    }

    let Some(mut next) = media::remote_media(offer, Some(&ctx.codecs)) else {
        log::warn!(
            "re-INVITE for call {} offers nothing this phone can carry; 488",
            call_id
        );
        return builder::build_final_response(text, 488, "Not Acceptable Here", tag);
    };
    let use_srtp = ctx.srtp_mode != SrtpMode::Disabled
        && builder::sdp_offers_savp(offer)
        && next.srtp_key.is_some();
    // A required account never moves a call to plain RTP, and a call that
    // was never encrypted is not renegotiated into one either.
    if !srtp_policy::allow_media_change(ctx.srtp_mode, use_srtp) {
        log::warn!(
            "re-INVITE for call {} would drop encryption on a required account; 488",
            call_id
        );
        return builder::build_final_response(text, 488, "Not Acceptable Here", tag);
    }
    if !use_srtp {
        next.srtp_key = None;
    }
    // A hold the old way (`c=0.0.0.0`) is not somewhere to send to.
    let unspecified = next.addr.ip().is_unspecified() || next.addr.port() == 0;
    if unspecified {
        if let Some(current) = &ctx.current {
            next.addr = current.addr;
        }
    }
    let restart = !unspecified
        && (!ctx.has_media
            || use_srtp != ctx.srtp_active
            || ctx
                .current
                .as_ref()
                .is_none_or(|c| c.needs_restart_for(&next)));
    let our_key = match (use_srtp, &ctx.local_srtp_key) {
        (false, _) => None,
        (true, Some(key)) => Some(key.clone()),
        (true, None) => rtp_engine::srtp::SrtpContext::generate()
            .ok()
            .map(|(_, key)| key),
    };
    if use_srtp && our_key.is_none() {
        log::error!(
            "Could not generate an SRTP key for call {}'s re-INVITE; 488",
            call_id
        );
        return builder::build_final_response(text, 488, "Not Acceptable Here", tag);
    }

    let mut local_port = ctx.local_port;
    let mut replaced = None;
    if restart {
        log::info!(
            "re-INVITE moves call {}'s media to {} ({:?} on {}); starting a new session",
            call_id,
            next.addr,
            next.audio.codec,
            next.audio.pt
        );
        // A new port, off the one the current session holds (its RTCP task
        // keeps that bound for up to five seconds after it stops), and held
        // until the new session starts on it.
        let started = match media::allocate_rtp_sockets().await {
            Ok(sockets) => {
                let port = sockets.port();
                let plan = MediaPlan {
                    local_port: port,
                    remote: next.clone(),
                    local_srtp_key: our_key.clone(),
                    input_device: ctx.input_device.clone(),
                    output_device: ctx.output_device.clone(),
                };
                media::start_call_media(&plan, Some(sockets), offer)
                    .await
                    .map(|s| (port, s))
            }
            Err(e) => Err(e),
        };
        match started {
            Ok((port, started)) => {
                local_port = port;
                replaced = Some(started);
            }
            Err(e) => {
                log::error!(
                    "Could not start the moved media for call {}: {}; 488",
                    call_id,
                    e
                );
                return builder::build_final_response(text, 488, "Not Acceptable Here", tag);
            }
        }
    }

    let caps = state.read().await.video_caps;
    let video_session = if accept_video {
        crate::sip::video::answer(offer, caps, use_srtp).await
    } else {
        None
    };
    let opts = builder::AnswerOptions {
        ip: ctx.media_ip.clone(),
        rtp_port: local_port,
        crypto_b64_key: our_key.as_deref(),
        codecs: Some(&ctx.codecs),
        origin: None,
    };
    let remote_hold = unspecified || !builder::offer_direction(offer).mirror().sends();

    let (answer, replacement) = {
        let mut s = state.write().await;
        let caps = s.video_caps;
        let (_, call) = s.find_call_mut(call_id)?;
        if !call.is_established() {
            return None;
        }
        let section = call
            .video
            .changed_offer(offer, caps, use_srtp, video_session);
        let answer = builder::build_sdp_answer_with_video(offer, &opts, section.as_ref())?;
        call.telephone_event = builder::parse_telephone_event(offer, next.audio.codec.clock_rate());
        if !unspecified {
            call.set_remote_rtp(next.addr);
        }
        call.set_remote_hold(remote_hold);
        let answer = call.stamp_local_sdp(&answer);
        let replacement = replaced.and_then(|started| {
            replace_media(
                &mut s,
                call_id,
                local_port,
                &next,
                our_key.as_deref(),
                started,
            )
        });
        (answer, replacement)
    };
    if let Some(change) = replacement {
        change.finish(call_id, event_tx).await;
    }
    builder::build_200_ok_invite_with_sdp(text, local_addr, tag, Some(username), &answer)
}

struct MediaChange {
    old: Option<media::MediaSession>,
    continued_in: Option<std::path::PathBuf>,
    tone_event: Option<crate::sip::RecordingEvent>,
    security_changed: Option<CallEvent>,
}

/// Install a session for a moved peer. Both sides of a re-INVITE share
/// mute, recording continuity, consent tones and caption-tap replacement.
fn replace_media(
    s: &mut ManagerState,
    call_id: &str,
    local_port: u16,
    next: &media::RemoteMedia,
    our_key: Option<&str>,
    started: media::StartedMedia,
) -> Option<MediaChange> {
    let mut tone_event = None;
    let mut continued_in = None;
    let recordings_dir = s.recordings_dir.clone();
    let (account, _) = s.find_call(call_id)?;
    let tone_setting = consent_tone::ConsentToneSetting::of(&account.config);
    let tone_account = account.config.id.clone();

    let (_, call) = s.find_call_mut(call_id)?;
    if !call.is_established() {
        return None;
    }
    let old = call.take_media();
    let detached = if old.is_none() {
        recording_parts::take_move(call_id)
    } else {
        None
    };
    let recording_path = detached.or_else(|| {
        let dir = recordings_dir.as_ref()?;
        old.as_ref().filter(|m| m.is_recording())?;
        Some(recording_parts::continuation_path(call_id, dir))
    });
    let security_changed = security_update(call, started.srtp_active);
    call.local_rtp_port = local_port;
    call.srtp_active = started.srtp_active;
    call.set_remote_rtp(next.addr);
    call.remote_media = Some(next.clone().for_session(started.srtp_active));
    call.local_srtp_key = our_key.map(str::to_string);
    // The recording carries on in the new session, and is joined
    // onto the part the old session saves below. Registered before
    // the lock goes, so a hangup that saves the new part first
    // still waits for the old one.
    if let Some(path) = recording_path {
        match started.session.start_recording(path.clone()) {
            Ok(()) => {
                if old.is_some() {
                    recording_parts::expect(&path);
                }
                // The new session has no tone of its own yet.
                if consent_tone::apply(
                    tone_setting,
                    consent_tone::Moment::MediaReplaced,
                    &started.session,
                )
                .is_err()
                {
                    tone_event = Some(crate::sip::RecordingEvent {
                        account_id: tone_account,
                        call_id: call_id.to_string(),
                        recording: true,
                        path: Some(path.to_string_lossy().to_string()),
                        tone_failed: true,
                    });
                }
                continued_in = Some(path);
            }
            Err(e) => {
                if old.is_none() {
                    // The first part is already saved. Seal it even if the
                    // replacement could not make a continuing recording.
                    let id = call_id.to_string();
                    tokio::task::spawn_blocking(move || {
                        let part = recording_parts::join(path);
                        if part.exists() {
                            crate::sip::finish_recording(&id, Some(part));
                        }
                    });
                }
                log::warn!(
                    "Could not keep recording call {} after its media moved: {}",
                    call_id,
                    e
                );
            }
        }
    }
    call.set_media(started.session);

    Some(MediaChange {
        old,
        continued_in,
        tone_event,
        security_changed,
    })
}

impl MediaChange {
    async fn finish(self, call_id: &str, event_tx: &mpsc::UnboundedSender<SipEvent>) {
        let Self {
            old,
            continued_in,
            tone_event,
            security_changed,
        } = self;
        if let Some(event) = security_changed {
            let _ = event_tx.send(SipEvent::CallStateChanged(event));
        }
        if let Some(event) = tone_event {
            let _ = event_tx.send(SipEvent::RecordingStateChanged(event));
        }
        let _ = event_tx.send(SipEvent::MediaReplaced {
            call_id: call_id.to_string(),
        });
        // Saving a recording writes it all to disk: not under the lock.
        match (old, continued_in) {
            (Some(old), Some(path)) => crate::sip::finish_replaced_media(old, path).await,
            // Not recording, or the recording could not carry on: the part so
            // far is all there will be. History only links the recording on
            // the call's "ended" event, so it is not reported here.
            (old @ Some(_), None) => {
                crate::sip::finish_call_media(call_id, old).await;
            }
            // A detached recording was already resolved before the rebind.
            (None, _) => {}
        }
    }
}

/// Preserve the audio port advertised in an outgoing video upgrade, even
/// when a PBX assigns a different audio relay or sends a fresh remote key.
/// Dropping the old session releases its RTP socket. Its recording can
/// still be claimed by hangup until the new session takes it over.
pub(in crate::sip) async fn move_answer_audio(
    state: Arc<RwLock<ManagerState>>,
    events: mpsc::UnboundedSender<SipEvent>,
    call_id: String,
    remote: media::RemoteMedia,
    answer: String,
) {
    let (plan, old, continuation) = {
        let mut s = state.write().await;
        let dir = s.recordings_dir.clone();
        let input_device = s.preferred_input_device.clone();
        let output_device = s.preferred_output_device.clone();
        let Some((_, call)) = s.find_call_mut(&call_id) else {
            return;
        };
        let Some(session) = call.take_media() else {
            call.video.changes.moving_audio = false;
            call.video.disable();
            return;
        };
        let continuation = dir.filter(|_| session.is_recording()).map(|dir| {
            let path = recording_parts::continuation_path(&call_id, &dir);
            recording_parts::begin_move(&call_id, &path);
            path
        });
        let plan = MediaPlan {
            local_port: call.local_rtp_port,
            remote,
            local_srtp_key: if call.srtp_active {
                call.local_srtp_key.clone()
            } else {
                None
            },
            input_device,
            output_device,
        };
        session.stop();
        (plan, session, continuation)
    };
    // Playout wakes every 20 ms. The RTCP task may sleep for five
    // seconds, so wake just its stopped socket with a loopback datagram.
    if let Ok(wake) = tokio::net::UdpSocket::bind("127.0.0.1:0").await {
        let _ = wake.send_to(&[], ("127.0.0.1", plan.local_port + 1)).await;
    }
    if let Some(path) = continuation {
        crate::sip::finish_replaced_media(old, path).await;
    } else {
        drop(old);
    }
    let started = start_on_offer_port(&state, &call_id, &plan, &answer).await;
    let change = {
        let mut s = state.write().await;
        let Some((_, call)) = s.find_call_mut(&call_id) else {
            return;
        };
        call.video.changes.moving_audio = false;
        if !call.is_established() || call.media().is_some() {
            return;
        }
        let Some(started) = started.filter(|s| s.srtp_active == call.srtp_active) else {
            call.video.disable();
            return;
        };
        call.video
            .complete(&answer, started.srtp_active, call.local_srtp_key.as_deref());
        call.set_remote_hold(!builder::offer_direction(&answer).mirror().sends());
        call.telephone_event =
            builder::parse_telephone_event(&answer, plan.remote.audio.codec.clock_rate());
        replace_media(
            &mut s,
            &call_id,
            plan.local_port,
            &plan.remote,
            plan.local_srtp_key.as_deref(),
            started,
        )
    };
    if let Some(change) = change {
        change.finish(&call_id, &events).await;
    }
}

/// What [`answer_reinvite`] reads from the call and account, under one lock.
struct ReinviteContext {
    local_addr: SocketAddr,
    username: String,
    codecs: Vec<crate::sip::account::CodecPreference>,
    srtp_mode: SrtpMode,
    media_ip: String,
    our_tag: String,
    local_port: u16,
    local_srtp_key: Option<String>,
    srtp_active: bool,
    has_media: bool,
    current: Option<media::RemoteMedia>,
    input_device: Option<String>,
    output_device: Option<String>,
}
