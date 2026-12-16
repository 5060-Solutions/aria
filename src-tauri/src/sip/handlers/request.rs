//! Incoming SIP request handlers.

use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};

use crate::sip::builder::{
    self, build_200_ok_subscribe, extract_all_headers, extract_header, extract_method,
};
use crate::sip::call_move::MoveInvite;
use crate::sip::state::{CallFSM, CallFSMEvent, InboundCallParams};
use crate::sip::transfer;
use crate::sip::{CallEvent, ManagerState, SipEvent, VoicemailStatusEvent};

use super::presence::handle_notify_presence;

/// Handle incoming SIP request (INVITE, BYE, OPTIONS, NOTIFY, etc.).
pub async fn handle_incoming_request(
    state: &Arc<RwLock<ManagerState>>,
    event_tx: &mpsc::UnboundedSender<SipEvent>,
    text: &str,
    remote: SocketAddr,
    account_id: &str,
) {
    let method = match extract_method(text) {
        Some(m) => m,
        None => return,
    };

    match method.as_str() {
        "INVITE" => {
            if let Some(replaces_hdr) = extract_header(text, "Replaces") {
                log::info!("Incoming INVITE with Replaces from {}", remote);
                transfer::handle_invite_with_replaces(
                    state,
                    event_tx,
                    text,
                    remote,
                    &replaces_hdr,
                    account_id,
                )
                .await;
            } else {
                log::info!("Incoming INVITE from {}", remote);
                let call_id = extract_header(text, "Call-ID").unwrap_or_default();

                // An INVITE whose Call-ID we already have is not a new call.
                // Creating one for it used to put a second, phantom call on
                // screen.
                let existing = {
                    let s = state.read().await;
                    s.find_call_by_header(&call_id).map(|(_, c)| {
                        (
                            c.id.clone(),
                            c.is_incoming(),
                            c.is_established(),
                            c.to_tag.clone().unwrap_or_default(),
                            c.pending_2xx.clone().or_else(|| c.pending_final.clone()),
                        )
                    })
                };

                if let Some((call_internal_id, ringing_here, established, our_tag, pending_2xx)) =
                    existing
                {
                    let in_dialog =
                        extract_header(text, "To").is_some_and(|to| to.contains("tag="));
                    let s = state.read().await;
                    let Some(account) = s.get_account(account_id) else {
                        return;
                    };
                    let Some(ref transport) = account.transport else {
                        return;
                    };

                    let response = if !in_dialog {
                        // No To tag: the caller is resending its first INVITE
                        // because our 180 has not reached it yet. Repeat the 180.
                        // Answering it would pick up a call the user has not.
                        if ringing_here {
                            log::info!("Retransmitted INVITE for {}, re-sending 180", call_id);
                            build_ringing_response(text, &our_tag)
                        } else if let Some(pending) =
                            pending_2xx.filter(|p| crate::sip::cseq_number(text) == Some(p.cseq))
                        {
                            // Answered (or declined), and the caller has not
                            // seen it: the INVITE it resends gets the same
                            // final response again.
                            log::info!(
                                "Retransmitted INVITE for {}, re-sending its final response",
                                call_id
                            );
                            Some(pending.response)
                        } else {
                            None
                        }
                    } else if established {
                        // RFC 3261 §14: a re-INVITE within an established call,
                        // e.g. a session refresh or the PBX moving media (an
                        // attended transfer to this phone moves it to another
                        // relay port, with a new SRTP key on an SRTP call).
                        drop(s);
                        let resp = crate::sip::video::upgrade::offer(
                            state,
                            event_tx,
                            &call_internal_id,
                            account_id,
                            text,
                            remote,
                        )
                        .await;
                        let s = state.read().await;
                        if let (Some(resp), Some(transport)) = (
                            resp,
                            s.get_account(account_id).and_then(|a| a.transport.clone()),
                        ) {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                        return;
                    } else {
                        // A re-INVITE for a dialog that has already ended.
                        build_simple_response(text, 481, "Call/Transaction Does Not Exist")
                    };

                    if let Some(resp) = response {
                        let _ = transport.send_to(resp.as_bytes(), remote).await;
                    }
                    return;
                }

                // A required account refuses an offer it could not encrypt
                // before anything rings: 488, and no call is created.
                let srtp_mode = {
                    let s = state.read().await;
                    s.get_account(account_id)
                        .map(|a| a.config.srtp_mode)
                        .unwrap_or_default()
                };
                let offer = builder::request_body(text);
                if let Some(reason) = builder::refuse_incoming_offer(offer, srtp_mode) {
                    log::warn!("Incoming INVITE from {} refused: {}", remote, reason);
                    let s = state.read().await;
                    if let Some(transport) =
                        s.get_account(account_id).and_then(|a| a.transport.clone())
                    {
                        if let Some(resp) =
                            builder::build_simple_response(text, 488, "Not Acceptable Here")
                        {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                    }
                    return;
                }

                let from = extract_header(text, "From").unwrap_or_default();
                let from_tag = from
                    .find("tag=")
                    .map(|p| {
                        let start = p + 4;
                        let end = from[start..]
                            .find([';', '>', ' '])
                            .map(|e| start + e)
                            .unwrap_or(from.len());
                        from[start..end].to_string()
                    })
                    .unwrap_or_default();

                let to_tag = builder::generate_tag();

                // The call's RTP and RTCP ports, held while it rings so the
                // answer can start media on them (#93).
                let rtp_sockets = match crate::sip::media::allocate_rtp_sockets().await {
                    Ok(sockets) => sockets,
                    Err(e) => {
                        log::error!("Failed to allocate RTP port for incoming call: {}", e);
                        return;
                    }
                };

                let remote_uri = from
                    .find('<')
                    .and_then(|start| {
                        from[start + 1..]
                            .find('>')
                            .map(|end| from[start + 1..start + 1 + end].to_string())
                    })
                    .unwrap_or_else(|| format!("sip:unknown@{}", remote.ip()));

                let sip_call_id = call_id.clone();
                let local_uri = {
                    let s = state.read().await;
                    match s.get_account(account_id) {
                        Some(a) => format!("sip:{}@{}", a.config.username, a.config.domain),
                        None => format!("sip:unknown@{}", remote.ip()),
                    }
                };
                let mut call = CallFSM::new_inbound(InboundCallParams {
                    account_id: account_id.to_string(),
                    remote_uri: remote_uri.clone(),
                    call_id,
                    from_tag,
                    to_tag: to_tag.clone(),
                    local_rtp_port: rtp_sockets.port(),
                    raw_invite: text.to_string(),
                    local_uri,
                });
                call.reserved_rtp = Some(rtp_sockets);
                call.remote_contact =
                    extract_header(text, "Contact").map(|c| builder::contact_uri(&c));

                // What the PBX says about the call is believed only from the
                // registrar over TLS: `X-Aria-Caller-Verification` (or a
                // carrier's `verstat`) for the badge, `X-Aria-Originate` for
                // answering without a ring.
                let trusted = {
                    let s = state.read().await;
                    // Every address the account resolves for its registrar and
                    // SRV targets, so a cluster's other nodes count too.
                    let (tls, registrar_addrs) = s
                        .get_account(account_id)
                        .map(|a| {
                            let mut addrs: Vec<std::net::SocketAddr> =
                                a.failover.targets().iter().map(|t| t.addr).collect();
                            addrs.extend(a.server_addr);
                            (
                                matches!(
                                    a.transport,
                                    Some(crate::sip::transport::SipTransport::Tls(_))
                                ),
                                addrs,
                            )
                        })
                        .unwrap_or((false, Vec::new()));
                    #[cfg(test)]
                    let tls = tls || s.trust_plain_transport;
                    crate::sip::caller_verification::trusted_source(tls, remote, &registrar_addrs)
                };
                let caller_verification = crate::sip::caller_verification::assessed(
                    extract_header(text, crate::sip::caller_verification::HEADER).as_deref(),
                    &extract_all_headers(text, "P-Asserted-Identity"),
                    extract_header(text, "From")
                        .or_else(|| extract_header(text, "f"))
                        .as_deref(),
                    trusted,
                );
                let originate_mark = crate::sip::originate::invite_mark(
                    extract_header(text, crate::sip::originate::HEADER).as_deref(),
                    trusted,
                );
                call.originate = originate_mark.clone();
                let returning = crate::sip::call_move::is_returning(text, trusted);

                let call_id_for_event = call.id.clone();
                let remote_uri_for_event = call.remote_uri.clone();

                // Send 180 Ringing
                {
                    let s = state.read().await;
                    if let Some(account) = s.get_account(account_id) {
                        if let Some(ref transport) = account.transport {
                            let ringing = build_ringing_response(text, &to_tag);
                            if let Some(resp) = ringing {
                                let _ = transport.send_to(resp.as_bytes(), remote).await;
                            }
                        }
                    }
                }

                // Add call to account
                {
                    let mut s = state.write().await;
                    if let Some(account) = s.get_account_mut(account_id) {
                        account.calls.push(call);
                    }
                }

                let event = CallEvent::new(
                    account_id,
                    &call_id_for_event,
                    "incoming",
                    &remote_uri_for_event,
                    "inbound",
                )
                .with_sip_call_id(&sip_call_id);
                let event = match caller_verification {
                    Some(v) => event.with_caller_verification(v),
                    None => event,
                };
                let event = match originate_mark.as_ref() {
                    Some(o) => event.with_originate(o),
                    None => event,
                };
                let event = if returning {
                    log::info!("INVITE is a call coming back after a failed move");
                    event.with_returning()
                } else {
                    event
                };
                let move_header = extract_header(text, crate::sip::call_move::HEADER);
                if move_header.is_none() {
                    let _ = event_tx.send(SipEvent::CallStateChanged(event));
                } else {
                    // A move INVITE may wait up to the grace period for its
                    // 202; that wait must not stall the account's receive
                    // loop (BYEs, re-INVITEs, NOTIFYs), so it runs aside.
                    let event_tx = event_tx.clone();
                    let account_for_move = account_id.to_string();
                    tokio::spawn(async move {
                        let event = match crate::sip::call_move::pending()
                            .classify_waiting(
                                &account_for_move,
                                move_header.as_deref(),
                                crate::sip::call_move::REQUEST_GRACE,
                            )
                            .await
                        {
                            MoveInvite::AutoAnswer(id) => {
                                log::info!("INVITE is the call move this app asked for");
                                event.with_move(id, true)
                            }
                            MoveInvite::Ring(id) => {
                                log::info!(
                                    "INVITE carries a call move this app did not ask for; ringing"
                                );
                                event.with_move(id, false)
                            }
                            MoveInvite::None => event,
                        };
                        let _ = event_tx.send(SipEvent::CallStateChanged(event));
                    });
                }
            }
        }
        "BYE" => {
            log::info!("Received BYE from {}", remote);
            let call_id = extract_header(text, "Call-ID").unwrap_or_default();

            let ok_response = build_simple_response(text, 200, "OK");

            // Send 200 OK response
            {
                let s = state.read().await;
                if let Some(account) = s.get_account(account_id) {
                    if let Some(ref transport) = account.transport {
                        if let Some(resp) = ok_response {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                    }
                }
            }

            // End the call. The media comes out under the lock and is finished
            // after it is released, so saving a long recording cannot stall
            // every other SIP task.
            let ended_call = {
                let mut s = state.write().await;
                s.find_call_by_header_mut(&call_id)
                    .map(|(found_account_id, call)| {
                        let found_account_id = found_account_id.to_string();
                        let media = call.take_media();
                        let _ = call.process(CallFSMEvent::RemoteHangup);
                        (
                            found_account_id,
                            call.id.clone(),
                            call.remote_uri.clone(),
                            call.direction_str().to_string(),
                            media,
                        )
                    })
            };

            if let Some((found_account_id, internal_id, remote_uri, direction, media)) = ended_call
            {
                // The frontend files call history from the ended event, so the
                // recording path has to ride on it or the WAV is unreachable.
                let recording_path = crate::sip::finish_call_media(&internal_id, media).await;
                let mut ended = CallEvent::new(
                    &found_account_id,
                    &internal_id,
                    "ended",
                    &remote_uri,
                    &direction,
                );
                if let Some(path) = recording_path {
                    ended = ended.with_recording_path(path);
                }
                // The PBX moved the call to another of the person's devices:
                // the app says "Moved to", not "Call ended".
                if let Some(reason) = crate::sip::call_move::bye_reason(text) {
                    ended = ended.with_reason(reason);
                }
                let _ = event_tx.send(SipEvent::CallStateChanged(ended));
            }
        }
        "OPTIONS" => {
            if let Some(base) = build_simple_response(text, 200, "OK") {
                let resp = base.replacen(
                    "Content-Length: 0\r\n",
                    "Allow: INVITE, ACK, CANCEL, BYE, OPTIONS, NOTIFY, REFER, INFO\r\nContent-Length: 0\r\n",
                    1,
                );
                let s = state.read().await;
                if let Some(account) = s.get_account(account_id) {
                    if let Some(ref transport) = account.transport {
                        let _ = transport.send_to(resp.as_bytes(), remote).await;
                        log::debug!("Responded 200 OK to OPTIONS from {}", remote);
                    }
                }
            }
        }
        "REFER" => {
            log::info!("Received REFER from {}", remote);
            transfer::handle_incoming_refer(state, event_tx, text, remote, account_id).await;
        }
        "NOTIFY" => {
            let event_hdr = extract_header(text, "Event").unwrap_or_default();
            let event_trimmed = event_hdr.trim().to_lowercase();
            if event_trimmed == "refer" {
                transfer::handle_notify_refer(state, event_tx, text, remote, account_id).await;
            } else if event_trimmed == "dialog" || event_trimmed == "presence" {
                handle_notify_presence(state, event_tx, text, remote, &event_trimmed, account_id)
                    .await;
            } else if event_trimmed == "message-summary" {
                // RFC 3842 MWI NOTIFY — parse the body for voicemail status
                crate::sip::mwi::track_notify_state(state, account_id, text).await;
                let mwi = parse_mwi_body(text);
                log::info!(
                    "MWI NOTIFY from {}: waiting={}, new={}, old={}",
                    remote,
                    mwi.messages_waiting,
                    mwi.new_messages,
                    mwi.old_messages
                );

                let _ = event_tx.send(SipEvent::VoicemailStatus(VoicemailStatusEvent {
                    account_id: account_id.to_string(),
                    messages_waiting: mwi.messages_waiting,
                    new_messages: mwi.new_messages,
                    old_messages: mwi.old_messages,
                }));

                // Respond 200 OK
                let ok = build_simple_response(text, 200, "OK");
                let s = state.read().await;
                if let Some(account) = s.get_account(account_id) {
                    if let Some(ref transport) = account.transport {
                        if let Some(resp) = ok {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                    }
                }
            } else {
                let ok = build_simple_response(text, 200, "OK");
                let s = state.read().await;
                if let Some(account) = s.get_account(account_id) {
                    if let Some(ref transport) = account.transport {
                        if let Some(resp) = ok {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                    }
                }
            }
        }
        "CANCEL" => {
            log::info!("Incoming CANCEL from {}", remote);
            let call_id = extract_header(text, "Call-ID").unwrap_or_default();

            // 1. Respond 200 OK to the CANCEL request (RFC 3261 Section 9.2)
            let ok = build_simple_response(text, 200, "OK");
            {
                let s = state.read().await;
                if let Some(account) = s.get_account(account_id) {
                    if let Some(ref transport) = account.transport {
                        if let Some(resp) = ok {
                            let _ = transport.send_to(resp.as_bytes(), remote).await;
                        }
                    }
                }
            }

            // A CANCEL for an unanswered video upgrade affects only that
            // transaction. Keep the existing voice dialog alive.
            let cancelled = {
                let mut s = state.write().await;
                let reply = s
                    .find_call_by_header_mut(&call_id)
                    .filter(|(account, _)| *account == account_id)
                    .and_then(|(_, call)| call.video.changes.cancel_remote(text));
                reply.zip(s.get_account(account_id).and_then(|a| a.transport.clone()))
            };
            if let Some((response, transport)) = cancelled {
                let _ = transport.send_to(response.as_bytes(), remote).await;
                return;
            }

            // 2. Terminate the ringing inbound call and send 487 Request Terminated for the INVITE.
            // Only while it is still ringing: a CANCEL that crosses our 200 OK
            // has no effect on an answered call (RFC 3261 §9.2), and ending it
            // here would drop the UI's view of a call that is still up.
            let mut s = state.write().await;
            if let Some((_, call)) = s
                .find_call_by_header_mut(&call_id)
                .filter(|(_, call)| call.is_incoming())
            {
                let call_internal_id = call.id.clone();
                let raw_invite = call.raw_invite().map(|s| s.to_string());
                let to_tag = call.to_tag.clone().unwrap_or_default();
                let remote_uri = call.remote_uri.clone();
                let _ = call.process(CallFSMEvent::Cancel);
                // Answered on another device, or a returning call's round
                // ended: the frontend files these differently from a call
                // the caller gave up on (RFC 3326 `Reason`).
                let cancel_reason = crate::sip::cancel_reason::cancel_reason(text);
                if let Some(r) = cancel_reason {
                    log::info!(
                        "CANCEL for call {} gives reason {}",
                        call_internal_id,
                        r.as_str()
                    );
                }

                let transport = s.get_account(account_id).and_then(|a| a.transport.clone());
                drop(s);
                let resp = raw_invite
                    .as_deref()
                    .and_then(|invite| build_terminated_response(invite, &to_tag));
                if let (Some(resp), Some(transport)) = (resp, transport) {
                    let _ = crate::sip::send_invite_final_response(
                        state,
                        &call_internal_id,
                        resp,
                        &transport,
                        remote,
                    )
                    .await;
                }

                let mut ended = CallEvent::new(
                    account_id,
                    &call_internal_id,
                    "ended",
                    &remote_uri,
                    "inbound",
                )
                .with_sip_call_id(&call_id);
                if let Some(r) = cancel_reason {
                    ended = ended.with_reason(r.as_str());
                }
                let _ = event_tx.send(SipEvent::CallStateChanged(ended));
            }
        }
        "SUBSCRIBE" => {
            let ok = build_200_ok_subscribe(text, 600);
            let s = state.read().await;
            if let Some(account) = s.get_account(account_id) {
                if let Some(ref transport) = account.transport {
                    if let Some(resp) = ok {
                        let _ = transport.send_to(resp.as_bytes(), remote).await;
                    }
                }
            }
        }
        // ACK has no response. The ACK for our final response to an INVITE
        // ends that response's retransmission (RFC 3261 §13.3.1.4 for a 2xx,
        // §17.2.1 for a 4xx-6xx); a duplicate needs nothing.
        "ACK" => {
            let call_id = extract_header(text, "Call-ID").unwrap_or_default();
            let cseq = crate::sip::cseq_number(text);
            let mut s = state.write().await;
            if let Some((owner, call)) = s.find_call_by_header_mut(&call_id) {
                if owner != account_id {
                    return;
                }
                let (ours, theirs) = call.dialog_tags();
                let same_dialog = builder::extract_to_tag(text).as_deref() == Some(ours.as_str())
                    && builder::extract_from_tag(text).as_deref() == Some(theirs.as_str());
                if same_dialog {
                    if let Some(seq) = cseq {
                        call.video.changes.acknowledge(seq);
                    }
                } else if call.video.session.is_some() {
                    // An unrelated ACK must never open a new camera track.
                    return;
                }
                if call
                    .pending_2xx
                    .as_ref()
                    .is_some_and(|p| Some(p.cseq) == cseq)
                {
                    log::info!("ACK received for the 200 OK to call {}", call.id);
                    call.pending_2xx = None;
                }
                if call
                    .pending_final
                    .as_ref()
                    .is_some_and(|p| Some(p.cseq) == cseq)
                {
                    log::info!("ACK received for the final response to call {}", call.id);
                    call.pending_final = None;
                }
            }
        }
        // INFO is in our Allow list (DTMF relay). Nothing acts on it, but an
        // unanswered request is retransmitted for 32 s; it is answered so the
        // sender stops.
        "INFO" => {
            send_simple(state, account_id, remote, text, 200, "OK").await;
        }
        _ => {
            log::debug!("Unsupported incoming request {}; answering 405", method);
            send_simple(state, account_id, remote, text, 405, "Method Not Allowed").await;
        }
    }
}

/// Answer `request` with a bodiless response on the account's transport.
async fn send_simple(
    state: &Arc<RwLock<ManagerState>>,
    account_id: &str,
    remote: SocketAddr,
    request: &str,
    code: u16,
    reason: &str,
) {
    let Some(resp) = build_simple_response(request, code, reason) else {
        return;
    };
    let s = state.read().await;
    if let Some(transport) = s.get_account(account_id).and_then(|a| a.transport.clone()) {
        let _ = transport.send_to(resp.as_bytes(), remote).await;
    }
}

/// Build a 487 Request Terminated response for an INVITE that was cancelled.
pub fn build_terminated_response(request: &str, to_tag: &str) -> Option<String> {
    builder::build_final_response(request, 487, "Request Terminated", to_tag)
}

/// Build a 180 Ringing response from an INVITE request.
pub fn build_ringing_response(request: &str, to_tag: &str) -> Option<String> {
    let via = extract_header(request, "Via")?;
    let from = extract_header(request, "From")?;
    let to_raw = extract_header(request, "To")?;
    let call_id = extract_header(request, "Call-ID")?;
    let cseq = extract_header(request, "CSeq")?;

    let to = if to_raw.contains("tag=") {
        to_raw
    } else {
        format!("{};tag={}", to_raw, to_tag)
    };

    Some(format!(
        "SIP/2.0 180 Ringing\r\n\
         Via: {via}\r\n\
         From: {from}\r\n\
         To: {to}\r\n\
         Call-ID: {call_id}\r\n\
         CSeq: {cseq}\r\n\
         User-Agent: {ua}\r\n\
         Content-Length: 0\r\n\r\n",
        ua = builder::user_agent(),
    ))
}

/// Build a simple SIP response (200 OK, etc.) from a request.
pub fn build_simple_response(request: &str, code: u16, reason: &str) -> Option<String> {
    let via = extract_header(request, "Via")?;
    let from = extract_header(request, "From")?;
    let to = extract_header(request, "To")?;
    let call_id = extract_header(request, "Call-ID")?;
    let cseq = extract_header(request, "CSeq")?;

    Some(format!(
        "SIP/2.0 {} {}\r\n\
         Via: {}\r\n\
         From: {}\r\n\
         To: {}\r\n\
         Call-ID: {}\r\n\
         CSeq: {}\r\n\
         User-Agent: {ua}\r\n\
         Content-Length: 0\r\n\r\n",
        code,
        reason,
        via,
        from,
        to,
        call_id,
        cseq,
        ua = builder::user_agent(),
    ))
}

/// Parsed MWI status from a message-summary NOTIFY body.
struct MwiBody {
    messages_waiting: bool,
    new_messages: u32,
    old_messages: u32,
}

/// Parse an RFC 3842 message-summary body.
///
/// Expected format:
/// ```text
/// Messages-Waiting: yes
/// Voice-Message: 3/1 (0/0)
/// ```
///
/// The `Voice-Message` line format is `new/old (urgent_new/urgent_old)`.
fn parse_mwi_body(sip_message: &str) -> MwiBody {
    // The body comes after the blank line separating headers from body
    let body = sip_message
        .find("\r\n\r\n")
        .map(|pos| &sip_message[pos + 4..])
        .or_else(|| sip_message.find("\n\n").map(|pos| &sip_message[pos + 2..]))
        .unwrap_or("");

    let mut waiting = false;
    let mut new_msgs = 0u32;
    let mut old_msgs = 0u32;

    for line in body.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Messages-Waiting:") {
            waiting = value.trim().eq_ignore_ascii_case("yes");
        } else if let Some(value) = line.strip_prefix("Voice-Message:") {
            // Format: "3/1 (0/0)" or just "3/1"
            let counts = value
                .trim()
                .split_once('(')
                .map_or(value.trim(), |(before, _)| before.trim());
            if let Some((new_str, old_str)) = counts.split_once('/') {
                new_msgs = new_str.trim().parse().unwrap_or(0);
                old_msgs = old_str.trim().parse().unwrap_or(0);
            }
        }
    }

    MwiBody {
        messages_waiting: waiting,
        new_messages: new_msgs,
        old_messages: old_msgs,
    }
}
