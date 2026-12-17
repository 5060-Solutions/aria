//! An in-dialog offer is a separate transaction. Rejecting it, losing its
//! answer, glare, or an authentication challenge must not end the voice call.
use super::{available, Capabilities, Dialog, Offer, Session};
use crate::sip::{
    builder, cseq_number, handlers, media, transaction, ManagerState, SipEvent, SipManager,
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot, RwLock};

const DECISION_TIME: Duration = Duration::from_secs(25);

struct Local {
    cseq: u32,
    branch: String,
    transactions: std::sync::Weak<transaction::Transactions>,
    done: bool,
}

impl Local {
    fn stop(&mut self) {
        if !self.done {
            self.done = true;
            if let Some(registry) = self.transactions.upgrade() {
                registry.stop_invite(&self.branch);
            }
        }
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Incoming {
    cseq: u32,
    request: String,
    source: SocketAddr,
}

#[derive(Default)]
pub(in crate::sip) struct Changes {
    pub(in crate::sip) moving_audio: bool,
    local: Option<Local>,
    remote: Option<Incoming>,
    answering: Option<u32>,
    reply: Option<(u32, String)>,
    awaiting_ack: Option<oneshot::Sender<()>>,
}

impl Changes {
    pub(super) fn stop_local(&mut self) {
        if let Some(local) = self.local.as_mut() {
            local.stop();
        }
    }
    pub(super) fn request_id(&self) -> Option<u32> {
        self.remote.as_ref().map(|p| p.cseq)
    }
    pub(in crate::sip) fn remote_pending(&self) -> bool {
        self.remote.is_some()
    }
    pub(super) fn negotiating(&self) -> bool {
        self.moving_audio
            || self.local.as_ref().is_some_and(|l| !l.done)
            || self.answering.is_some()
            || self.awaiting_ack.is_some()
    }

    fn outstanding(&self, cseq: u32) -> bool {
        self.awaiting_ack.is_some() && self.reply.as_ref().is_some_and(|(seq, _)| *seq == cseq)
    }

    pub(in crate::sip) fn acknowledge(&mut self, cseq: u32) {
        if self.outstanding(cseq) {
            if let Some(tx) = self.awaiting_ack.take() {
                let _ = tx.send(());
            }
        }
    }
    pub(in crate::sip) fn matches_local(&self, text: &str) -> bool {
        self.local.as_ref().is_some_and(|l| {
            Some(l.cseq) == cseq_number(text)
                && builder::extract_via_branch(text).as_deref() == Some(l.branch.as_str())
        })
    }
    pub(in crate::sip) fn cancel_remote(&mut self, text: &str) -> Option<String> {
        let pending = self.remote.as_ref()?;
        if Some(pending.cseq) != cseq_number(text)
            || builder::extract_via_branch(&pending.request) != builder::extract_via_branch(text)
        {
            return None;
        }
        let pending = self.remote.take()?;
        let response = builder::build_simple_response(&pending.request, 487, "Request Terminated")?;
        self.reply = Some((pending.cseq, response.clone()));
        Some(response)
    }
}

impl Dialog {
    /// An unchanged refresh keeps the same sockets and replay state. A new
    /// camera destination needs fresh approval even within the same dialog.
    pub(in crate::sip) fn changed_offer(
        &mut self,
        sdp: &str,
        caps: Capabilities,
        secure: bool,
        approved: Option<Session>,
    ) -> Option<(usize, String)> {
        if approved.is_some() {
            self.session = approved;
        }
        let peer = super::sdp::select(sdp, caps, secure, None);
        if let (Some(session), Some(peer)) = (&mut self.session, peer) {
            if session.peer.compatible(&peer) {
                if !peer.direction.mirror().sends() {
                    session.camera(false);
                }
                session.peer = peer;
                return Some(session.section());
            }
        }
        self.session = None;
        None
    }
}

impl SipManager {
    pub(crate) async fn request_video(&self, id: &str) -> Result<(), String> {
        let (caps, secure) = {
            let s = self.state.read().await;
            let (_, call) = s.find_call(id).ok_or("Call ended")?;
            (s.video_caps, call.srtp_active)
        };
        let mut offer = Offer::allocate(caps, secure)
            .await
            .ok_or("Video is unavailable")?;
        let (wire, transport, destination, transactions, timing, seq) = {
            let mut s = self.state.write().await;
            if s.video_caps != caps {
                return Err("Video is disabled".into());
            }
            let (account, call) = s.find_call(id).ok_or("Call ended")?;
            if !call.is_connected()
                || call.media().is_none()
                || call.remote_hold
                || call.srtp_active != secure
                || call.video.session.is_some()
                || call.video.changes.negotiating()
                || call.video.changes.remote_pending()
                || call.pending_2xx.is_some()
                || !crate::sip::dial_target::video_target(&call.remote_uri)
            {
                return Err("Cannot add video to this call".into());
            }
            let local = account.local_addr.ok_or("No local address")?;
            let destination = account.server_addr.ok_or("Missing SIP peer")?;
            let transport = account.transport.clone().ok_or("Missing transport")?;
            let kind = account.config.transport.param().to_string();
            let username = account.config.username.clone();
            let branch = builder::generate_branch();
            let transactions = Arc::downgrade(&s.transactions);
            let (_, call) = s.find_call_mut(id).ok_or("Call ended")?;
            let wire =
                builder::video_reinvite(call, local, &kind, &username, &offer.section(), &branch)
                    .ok_or("No active audio dialog")?;
            let seq = call.cseq;
            offer.layout = super::sdp::Layout::offered(builder::request_body(&wire))
                .ok_or("Missing video offer")?;
            call.video.offer = Some(offer);
            call.video.changes.local = Some(Local {
                cseq: seq,
                branch,
                transactions,
                done: false,
            });
            (
                wire,
                transport,
                destination,
                s.transactions.clone(),
                s.timing,
                seq,
            )
        };
        let handle = transaction::send_request(
            &transactions,
            &transport,
            destination,
            wire,
            transaction::Kind::Invite,
            timing,
            None,
        )
        .await;
        let handle = match handle {
            Ok(h) => h,
            Err(e) => {
                Self::expire_video(&self.state, id, seq).await;
                return Err(e);
            }
        };
        let state = Arc::downgrade(&self.state);
        let id = id.to_owned();
        tokio::spawn(async move {
            // A provisional reply stops INVITE retransmissions. Give the
            // person time to decide, then release just the new socket pair.
            if let Ok(transaction::Outcome::Answered(_)) = handle.await {
                tokio::time::sleep(DECISION_TIME + Duration::from_secs(7)).await;
            }
            if let Some(state) = state.upgrade() {
                Self::expire_video(&state, &id, seq).await;
            }
        });
        Ok(())
    }

    async fn expire_video(state: &Arc<RwLock<ManagerState>>, id: &str, seq: u32) {
        let mut s = state.write().await;
        if let Some((_, call)) = s.find_call_mut(id) {
            if let Some(local) = call
                .video
                .changes
                .local
                .as_mut()
                .filter(|l| l.cseq == seq && !l.done)
            {
                local.stop();
                call.video.offer = None;
            }
        }
    }

    pub(crate) async fn answer_video_request(
        &self,
        id: &str,
        request_id: u32,
        accept: bool,
    ) -> Result<(), String> {
        answer_pending(&self.state, &self.event_tx, id, request_id, accept).await
    }
}

pub(in crate::sip) async fn response(
    state: &Arc<RwLock<ManagerState>>,
    events: &mpsc::UnboundedSender<SipEvent>,
    account: &str,
    text: &str,
    status: u16,
) -> bool {
    let Some(id) = builder::extract_header(text, "Call-ID") else {
        return false;
    };
    let mut moved = None;
    let (transport, dest, ack) = {
        let mut s = state.write().await;
        let Some((a, call)) = s.find_call_by_header(&id) else {
            return false;
        };
        if !call.video.changes.matches_local(text) {
            return call.is_established()
                && cseq_number(text).is_some_and(|c| c != call.invite_cseq);
        }
        if status < 200 || a.config.id != account {
            return true;
        }
        let (Some(transport), Some(dest), Some(addr)) =
            (a.transport.clone(), a.server_addr, a.local_addr)
        else {
            return true;
        };
        let kind = a.config.transport.param();
        let (ours, theirs) = call.dialog_tags();
        if builder::extract_to_tag(text).as_deref() != Some(theirs.as_str())
            || builder::extract_from_tag(text).as_deref() != Some(ours.as_str())
        {
            return true;
        }
        let local = call.video.changes.local.as_ref().unwrap();
        let branch = if status < 300 {
            builder::generate_branch()
        } else {
            local.branch.clone()
        };
        let ack = builder::build_ack(
            call.remote_contact.as_deref().unwrap_or(&call.remote_uri),
            addr,
            &id,
            local.cseq,
            &ours,
            &theirs,
            kind,
            &branch,
            &call.local_uri,
            &call.remote_uri,
        );
        if !local.done {
            let (_, call) = s.find_call_by_header_mut(&id).unwrap();
            call.video.changes.local.as_mut().unwrap().done = true;
            let sdp = builder::request_body(text);
            // The upgrade offered exactly the active audio format. An
            // invalid answer cannot downgrade or redirect that stream.
            let accepted = media::remote_media(sdp, None).filter(|new| {
                status < 300
                    && call.is_established()
                    && !call.bye_sent
                    && call
                        .remote_media
                        .as_ref()
                        .is_some_and(|old| new.audio == old.audio)
                    && new.addr.port() > 0
                    && new.addr.port() < u16::MAX
                    && !new.addr.ip().is_unspecified()
                    && !new.addr.ip().is_multicast()
                    && !matches!(new.addr.ip(), std::net::IpAddr::V4(ip) if ip.is_broadcast())
                    && builder::sdp_offers_savp(sdp) == call.srtp_active
                    && new.srtp_key.is_some() == call.srtp_active
                    && (!call.srtp_active
                        || (call.local_srtp_key.is_some() && new.srtp_key != call.local_srtp_key))
            });
            match accepted {
                Some(new)
                    if call
                        .remote_media
                        .as_ref()
                        .is_some_and(|old| old.needs_restart_for(&new)) =>
                {
                    call.video.changes.moving_audio = true;
                    moved = Some((call.id.clone(), new));
                }
                Some(_) => {
                    call.video
                        .complete(sdp, call.srtp_active, call.local_srtp_key.as_deref());
                    call.set_remote_hold(!builder::offer_direction(sdp).mirror().sends());
                }
                None => call.video.offer = None,
            }
        }
        (transport, dest, ack)
    };
    let _ = transport.send_to(ack.as_bytes(), dest).await;
    if let Some((call_id, remote)) = moved {
        tokio::spawn(handlers::media_update::move_answer_audio(
            state.clone(),
            events.clone(),
            call_id,
            remote,
            builder::request_body(text).to_owned(),
        ));
    }
    true
}

/// Defer a new camera offer, keeping the audio leg intact. The application
/// can choose voice only or preview a camera before explicitly accepting.
pub(in crate::sip) async fn offer(
    state: &Arc<RwLock<ManagerState>>,
    events: &mpsc::UnboundedSender<SipEvent>,
    id: &str,
    account: &str,
    text: &str,
    source: SocketAddr,
) -> Option<String> {
    let seq = cseq_number(text)?;
    let sdp = builder::request_body(text);
    {
        let mut s = state.write().await;
        let (a, call) = s.find_call(id)?;
        if a.config.id != account {
            return builder::build_simple_response(text, 481, "Call/Transaction Does Not Exist");
        }
        let (ours, theirs) = call.dialog_tags();
        if (call.video.session.is_some() || (s.video_caps.supported() && sdp.contains("m=video ")))
            && (builder::extract_to_tag(text).as_deref() != Some(ours.as_str())
                || builder::extract_from_tag(text).as_deref() != Some(theirs.as_str()))
        {
            return builder::build_simple_response(text, 481, "Call/Transaction Does Not Exist");
        }
        let changes = &call.video.changes;
        if let Some((previous, reply)) = &changes.reply {
            if seq == *previous
                && builder::extract_via_branch(reply) == builder::extract_via_branch(text)
            {
                return Some(reply.clone());
            }
            if seq <= *previous {
                return builder::build_simple_response(text, 500, "CSeq Out of Order");
            }
        }
        if changes.answering == Some(seq) || changes.remote.as_ref().is_some_and(|p| p.cseq == seq)
        {
            return builder::build_simple_response(text, 100, "Trying");
        }
        if changes.negotiating() || changes.remote_pending() {
            return builder::build_simple_response(text, 491, "Request Pending");
        }
        let new_track = call.video.session.is_none()
            && call.is_connected()
            && !call.remote_hold
            && crate::sip::dial_target::video_target(&call.remote_uri)
            && available(sdp, s.video_caps, a.config.srtp_mode)
            && builder::offer_direction(sdp).mirror().sends();
        if new_track {
            let (_, call) = s.find_call_mut(id)?;
            call.video.changes.remote = Some(Incoming {
                request: text.to_owned(),
                source,
                cseq: seq,
            });
            let state = Arc::downgrade(state);
            let events = events.clone();
            let id = id.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(DECISION_TIME).await;
                if let Some(state) = state.upgrade() {
                    let _ = answer_pending(&state, &events, &id, seq, false).await;
                }
            });
            return builder::build_simple_response(text, 100, "Trying");
        }
    }
    handlers::media_update::answer_reinvite(state, events, id, account, text, false).await
}

async fn answer_pending(
    state: &Arc<RwLock<ManagerState>>,
    events: &mpsc::UnboundedSender<SipEvent>,
    id: &str,
    expected: u32,
    accept: bool,
) -> Result<(), String> {
    let (account, transport, pending) = {
        let mut s = state.write().await;
        let (a, call) = s.find_call(id).ok_or("Call ended")?;
        let account = a.config.id.clone();
        let transport = a.transport.clone().ok_or("Missing transport")?;
        if call.video.changes.request_id() != Some(expected) {
            return Err("Video request no longer pending".into());
        }
        if accept && (!call.is_connected() || call.remote_hold || !s.video_caps.supported()) {
            return Err("Video is unavailable".into());
        }
        let (_, call) = s.find_call_mut(id).ok_or("Call ended")?;
        let pending = call
            .video
            .changes
            .remote
            .take()
            .ok_or("Video request no longer pending")?;
        call.video.changes.answering = Some(expected);
        (account, transport, pending)
    };
    let reply = handlers::media_update::answer_reinvite(
        state,
        events,
        id,
        &account,
        &pending.request,
        accept,
    )
    .await;
    let (acknowledge, ack) = oneshot::channel();
    let (reply, timing) = {
        let mut s = state.write().await;
        let (_, call) = s.find_call_mut(id).ok_or("Call ended")?;
        if !call.is_established() || call.video.changes.answering != Some(expected) {
            return Err("Call ended".into());
        }
        call.video.changes.answering = None;
        let reply = reply.ok_or("Cannot answer video request")?;
        call.video.changes.reply = Some((expected, reply.clone()));
        call.video.changes.awaiting_ack = Some(acknowledge);
        (reply, s.timing)
    };
    let destination = pending.source;
    if let Err(e) = transport.send_to(reply.as_bytes(), destination).await {
        expire_reply(state, id, expected).await;
        return Err(e);
    }

    // The 100 Trying already stopped INVITE retries. Deliver this final
    // response until its ACK arrives, just as on initial answer. An ACK
    // or teardown also releases a reliable transport immediately.
    let state = state.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        let retry = crate::sip::retransmit_response_until_ack(
            &state,
            &id,
            &reply,
            &transport,
            destination,
            timing,
            |call| call.is_established() && call.video.changes.outstanding(expected),
        );
        tokio::select! {
            _ = ack => {}
            delivered = retry => {
                if !delivered {
                    expire_reply(&state, &id, expected).await;
                }
            }
        }
    });
    Ok(())
}

async fn expire_reply(state: &Arc<RwLock<ManagerState>>, id: &str, expected: u32) {
    let mut state = state.write().await;
    if let Some((_, call)) = state.find_call_mut(id) {
        if call.video.changes.outstanding(expected) {
            // The previously confirmed voice dialog is still usable.
            call.video.changes.awaiting_ack = None;
            call.video.changes.reply = None;
            call.video.disable();
        }
    }
}
