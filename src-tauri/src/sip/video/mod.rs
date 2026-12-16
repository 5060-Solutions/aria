//! One optional video track per SIP dialog. A negotiated sender is inert
//! until a user-approved preview opens it. Audio stays independently owned.
mod network;
mod sdp;
pub(super) mod upgrade;

use super::{account::SrtpMode, builder, state::CallFSM, SipManager};
use network::{Bridge, Session, Statistics};
use rtp_engine::RtpSockets;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Capabilities {
    h264: bool,
    vp8: bool,
}

impl Capabilities {
    pub(super) fn supported(self) -> bool {
        self.h264 || self.vp8
    }
    fn codecs(self) -> impl Iterator<Item = Codec> {
        [
            self.h264.then_some(Codec::H264),
            self.vp8.then_some(Codec::Vp8),
        ]
        .into_iter()
        .flatten()
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Codec {
    H264,
    Vp8,
}

pub(super) struct Offer {
    pair: RtpSockets,
    key: Option<Zeroizing<String>>,
    caps: Capabilities,
    layout: sdp::Layout,
}

fn fresh_key(secure: bool) -> Option<Option<Zeroizing<String>>> {
    if secure {
        Some(Some(Zeroizing::new(
            rtp_engine::srtp::SrtpContext::generate().ok()?.1,
        )))
    } else {
        Some(None)
    }
}

impl Offer {
    pub(super) fn enabled_for(&self, caps: Capabilities) -> bool {
        self.caps == caps
    }
    pub(super) async fn allocate(caps: Capabilities, secure: bool) -> Option<Self> {
        if !caps.supported() {
            return None;
        }
        Some(Self {
            pair: RtpSockets::allocate().await.ok()?,
            key: fresh_key(secure)?,
            caps,
            layout: sdp::Layout::default(),
        })
    }

    pub(super) fn section(&self) -> String {
        sdp::offer(
            self.pair.port(),
            self.caps,
            self.key.as_ref().map(|k| k.as_str()),
        )
    }

    fn accept(self, answer: &str, secure: bool, local_audio_key: Option<&str>) -> Option<Session> {
        if self.key.is_some() != secure {
            return None;
        }
        let peer = sdp::select(answer, self.caps, secure, Some(&self.layout))?;
        if secure {
            let peer_audio = builder::parse_sdp_crypto(answer)?;
            let peer_video = peer.key.as_ref()?.as_str();
            let our_audio = local_audio_key?;
            let our_video = self.key.as_ref()?.as_str();
            if peer_audio == our_video || peer_video == our_audio || peer_audio == our_audio {
                return None;
            }
        }
        Session::start(self.pair, peer, self.key)
    }
}

#[derive(Default)]
pub(crate) struct Dialog {
    pub(super) offer: Option<Offer>,
    pub(super) session: Option<Session>,
    pub(super) changes: upgrade::Changes,
}

impl Dialog {
    pub(super) fn offer_section(&self) -> Option<String> {
        self.offer.as_ref().map(Offer::section)
    }

    pub(super) fn complete(&mut self, answer: &str, secure: bool, local_audio_key: Option<&str>) {
        if let Some(local) = self.offer.take() {
            self.session = local.accept(answer, secure, local_audio_key);
        }
    }

    pub(super) fn pause(&self, held: bool) {
        if let Some(session) = &self.session {
            session.pause(held || session.peer.direction == builder::Direction::Inactive);
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn disable(&mut self) {
        self.session = None;
        self.offer = None;
        // Stop retransmission but retain the branch and CSeq to ACK any
        // late final response without reviving the camera or moving audio.
        self.changes.stop_local();
    }
}

impl Session {
    pub(super) fn section(&self) -> (usize, String) {
        (
            self.peer.index,
            sdp::answer(self.port, &self.peer, self.key.as_ref().map(|k| k.as_str())),
        )
    }
}

pub(super) async fn answer(offer: &str, caps: Capabilities, secure: bool) -> Option<Session> {
    if !caps.supported() {
        return None;
    }
    let remote = sdp::select(offer, caps, secure, None)?;
    Session::start(
        RtpSockets::allocate().await.ok()?,
        remote,
        fresh_key(secure)?,
    )
}

pub(super) fn available(sdp: &str, caps: Capabilities, mode: SrtpMode) -> bool {
    if !caps.supported() {
        return false;
    }
    let secure = mode != SrtpMode::Disabled && builder::sdp_offers_savp(sdp);
    if mode == SrtpMode::Required && !secure {
        return false;
    }
    sdp::select(sdp, caps, secure, None).is_some()
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    offered: bool,
    pending: bool,
    requested: bool,
    request_id: Option<u32>,
    session: Option<u32>,
    codec: Option<Codec>,
    encrypted: bool,
    paused: bool,
    can_send: bool,
    can_receive: bool,
    camera_open: bool,
    stats: Statistics,
}

fn pending(call: &CallFSM) -> bool {
    call.video.offer.is_some()
        || call.video.changes.negotiating()
        || (call.video.session.is_some() && call.pending_2xx.is_some())
}

fn active_session(call: &CallFSM, session_id: u32) -> Result<&Session, String> {
    if pending(call) {
        return Err("Video negotiation in progress".into());
    }
    call.video
        .session
        .as_ref()
        .filter(|s| call.is_connected() && !call.remote_hold && !s.paused() && s.id == session_id)
        .ok_or_else(|| "Video session unavailable".to_string())
}

impl SipManager {
    pub(crate) async fn set_video_capabilities(&self, caps: Capabilities) {
        let mut state = self.state.write().await;
        let mut decline = Vec::new();
        if state.video_caps != caps {
            state.video_caps = caps;
            let super::ManagerState {
                accounts,
                direct_calls,
                ..
            } = &mut *state;
            for a in accounts.values_mut().chain(direct_calls.values_mut()) {
                for call in &mut a.calls {
                    call.video.disable();
                    if let Some(request) = call.video.changes.request_id() {
                        decline.push((call.id.clone(), request));
                    }
                }
            }
        }
        drop(state);
        for (id, request) in decline {
            let _ = self.answer_video_request(&id, request, false).await;
        }
    }

    pub(crate) async fn video_status(&self, call_id: &str) -> Status {
        let state = self.state.read().await;
        let Some((account, call)) = state.find_call(call_id) else {
            return Status::default();
        };
        let mut info = Status {
            offered: call.raw_invite().is_some_and(|raw| {
                available(
                    builder::request_body(raw),
                    state.video_caps,
                    account.config.srtp_mode,
                )
            }),
            pending: pending(call),
            requested: call.video.changes.remote_pending(),
            request_id: call.video.changes.request_id(),
            paused: call.is_held() || call.remote_hold,
            ..Default::default()
        };
        if let Some(session) = &call.video.session {
            info.session = Some(session.id);
            info.codec = Some(session.peer.codec);
            info.encrypted = session.encrypted();
            info.paused |= session.paused();
            info.can_send =
                !info.pending && !info.paused && session.peer.direction.mirror().sends();
            info.can_receive = !info.pending && !info.paused && session.peer.direction.sends();
            info.camera_open = session.camera_active();
            info.stats = session.statistics();
        }
        info
    }

    pub(crate) async fn video_camera(
        &self,
        call_id: &str,
        session_id: u32,
        enabled: bool,
    ) -> Result<u32, String> {
        let state = self.state.read().await;
        let (_, call) = state.find_call(call_id).ok_or("Call ended")?;
        let session = active_session(call, session_id)?;
        Ok(session.camera(enabled))
    }

    async fn video_bridge(
        &self,
        call_id: &str,
        session_id: u32,
        send: bool,
    ) -> Result<Bridge, String> {
        let state = self.state.read().await;
        let (_, call) = state.find_call(call_id).ok_or("Call ended")?;
        let session = active_session(call, session_id)?;
        if !send && !session.peer.direction.sends() {
            return Err("Peer is not sending video".into());
        }
        Ok(session.bridge.clone())
    }

    pub(crate) async fn video_send(&self, packet: &[u8]) -> Result<bool, String> {
        // UUID (36 ASCII bytes), track, camera and capture time in
        // microseconds. Network byte order. No frame passes through JSON.
        let (header, frame) = packet.split_at_checked(52).ok_or("Missing video header")?;
        let id = std::str::from_utf8(&header[..36]).map_err(|_| "Invalid call id")?;
        let session = u32::from_be_bytes(header[36..40].try_into().unwrap());
        let camera = u32::from_be_bytes(header[40..44].try_into().unwrap());
        let pts = u64::from_be_bytes(header[44..52].try_into().unwrap());
        self.video_bridge(id, session, true)
            .await?
            .send(camera, pts, frame)
    }

    pub(crate) async fn video_receive(
        &self,
        id: &str,
        session: u32,
        refresh: bool,
    ) -> Result<Vec<u8>, String> {
        let bridge = self.video_bridge(id, session, false).await?;
        if refresh {
            bridge.refresh();
        }
        Ok(bridge.read().await)
    }
}
