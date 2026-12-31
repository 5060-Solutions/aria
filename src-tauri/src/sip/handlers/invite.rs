//! INVITE response handler.

use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};

use crate::sip::auth::{is_stale, DigestAuth, MAX_STALE_AUTH_RETRIES};
use crate::sip::builder::{
    self, build_ack, build_bye_with_routes, build_invite_with_headers, extract_all_headers,
    extract_header, extract_to_tag, extract_via_branch, AuthHeaderType,
};
use crate::sip::srtp_policy;
use crate::sip::state::call::TransitionResult;
use crate::sip::state::CallFSMEvent;
use crate::sip::{media, CallEvent, ManagerState, SipEvent};

/// The sequence number in a response's CSeq header.
fn response_cseq(text: &str) -> Option<u32> {
    extract_header(text, "CSeq")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// Whether a final non-2xx response belongs to an INVITE we have since
/// superseded.
///
/// After an auth retry the live INVITE has CSeq 2. The server keeps
/// retransmitting the 407 for CSeq 1 until Timer H if it never matched our
/// ACK, and each retransmission used to be handled as a fresh challenge:
/// one more ended the call as an "auth loop", another sent a third INVITE on
/// the same dialog. A response for an earlier CSeq is a finished transaction
/// and needs nothing.
async fn is_stale_final_response(
    state: &Arc<RwLock<ManagerState>>,
    call_id_header: &str,
    text: &str,
) -> bool {
    let Some(cseq) = response_cseq(text) else {
        return false;
    };
    let s = state.read().await;
    s.find_call_by_header(call_id_header)
        .is_some_and(|(_, call)| cseq < call.invite_cseq)
}

/// A 200 OK confirms the dialog, even when it crosses CANCEL or carries
/// an unusable answer. ACK it, then use the peer's tag and Contact for BYE.
/// A retransmitted 200 gets its own ACK but must not trigger a second BYE.
async fn bye_acknowledged_dialog(
    state: &Arc<RwLock<ManagerState>>,
    call_id_header: &str,
    to_tag: &str,
    remote_contact: Option<&str>,
    route_set: &[String],
) {
    let bye = {
        let mut s = state.write().await;
        let Some((_, call)) = s.find_call_by_header_mut(call_id_header) else {
            return;
        };
        if call.bye_sent {
            return;
        }
        call.bye_sent = true;
        let cseq = call.next_cseq();
        let remote_uri = call.remote_uri.clone();
        let local_uri = call.local_uri.clone();
        let from_tag = call.from_tag.clone();
        let account_id = call.account_id.clone();
        let Some(account) = s.get_account(&account_id) else {
            return;
        };
        let (Some(transport), Some(server_addr)) = (account.transport.clone(), account.server_addr)
        else {
            return;
        };
        let local_addr = account.local_addr.unwrap_or_else(|| transport.local_addr());
        let msg = build_bye_with_routes(
            remote_contact.unwrap_or(&remote_uri),
            local_addr,
            call_id_header,
            cseq,
            &from_tag,
            to_tag,
            account.config.transport.param(),
            route_set,
            &local_uri,
            &remote_uri,
        );
        (msg, transport, server_addr)
    };
    let (msg, transport, server_addr) = bye;
    log::info!("Closing acknowledged dialog {} with BYE", call_id_header);
    if let Err(e) = crate::sip::send_non_invite(state, &transport, server_addr, msg).await {
        log::warn!("Could not send the BYE for {}: {}", call_id_header, e);
    }
}

/// Handle INVITE response (100 Trying, 180 Ringing, 200 OK, auth challenges, errors).
pub async fn handle_invite_response(
    state: &Arc<RwLock<ManagerState>>,
    event_tx: &mpsc::UnboundedSender<SipEvent>,
    text: &str,
    status: u16,
) {
    let call_id_header = match extract_header(text, "Call-ID") {
        Some(c) => c,
        None => return,
    };

    // A peer is never a registrar. ACK a challenge as a final refusal
    // without issuing any authenticated request or following redirects.
    let direct = if matches!(status, 300..=399 | 401 | 407) {
        let s = state.read().await;
        s.find_call_by_header(&call_id_header)
            .is_some_and(|(a, _)| s.direct_calls.contains_key(&a.config.id))
    } else {
        false
    };

    match status {
        100 => {
            log::info!("Call trying (100)");
        }
        // 182 Queued is as much a sign of progress as 180; the call shows
        // ringing for it too.
        180..=183 => {
            log::info!("Call ringing/progress ({})", status);

            // Check for SDP in provisional response (early media)
            let sdp = text.split("\r\n\r\n").nth(1).unwrap_or("");
            let has_sdp = (status == 180 || status == 181 || status == 183)
                && !sdp.trim().is_empty()
                && builder::has_media_sections(sdp);

            // Extract data needed for early media before taking write lock.
            // The 183's SDP is the answer to our offer: the codec is its first
            // one we carry, the same pick a 200 would get.
            // The plan comes with the ports the call has held since it
            // offered them (#93), for the session to start on.
            let early_media_plan = if has_sdp {
                let mut s = state.write().await;
                let (input_device, output_device) = (
                    s.preferred_input_device.clone(),
                    s.preferred_output_device.clone(),
                );
                // A required account must not play early media unless both
                // sides have a key; otherwise the caller rings locally and
                // no session starts.
                let srtp_mode = s
                    .find_call_by_header(&call_id_header)
                    .map(|(account, _)| account.config.srtp_mode);
                let remote_key =
                    builder::sdp_offers_savp(sdp) && builder::parse_sdp_crypto(sdp).is_some();
                s.find_call_by_header_mut(&call_id_header)
                    .and_then(|(_, call)| {
                        if call.has_early_media() {
                            return None; // Already have early media
                        }
                        if let Some(mode) = srtp_mode {
                            if !srtp_policy::early_media_allowed(
                                mode,
                                call.local_srtp_key.is_some(),
                                remote_key,
                            ) {
                                log::info!(
                                    "Not starting early media: this account requires encryption and the {status} carries none"
                                );
                                return None;
                            }
                        }
                        let remote = media::remote_media(sdp, None)?;
                        let plan = media::MediaPlan {
                            local_port: call.local_rtp_port,
                            remote,
                            local_srtp_key: call.local_srtp_key.clone(),
                            input_device,
                            output_device,
                        };
                        Some((plan, call.take_reserved_rtp()))
                    })
            } else {
                None
            };

            // Start early media session if we have the data
            let early_session = if let Some((plan, sockets)) = early_media_plan {
                log::info!("Starting early media session for {} response", status);
                match media::start_call_media(&plan, sockets, sdp).await {
                    Ok(started) => {
                        log::info!("Early media session started successfully");
                        Some((started, plan.remote))
                    }
                    Err(e) => {
                        log::error!("Failed to start early media: {}", e);
                        None
                    }
                }
            } else {
                None
            };

            let had_early_session = early_session.is_some();
            let mut s = state.write().await;
            if let Some((account_id, call)) = s.find_call_by_header_mut(&call_id_header) {
                let account_id = account_id.to_string();
                let call_id = call.id.clone();
                let remote_uri = call.remote_uri.clone();
                let was_ringing = call.is_ringing();
                let transitioned = matches!(
                    call.process(CallFSMEvent::RemoteRinging),
                    TransitionResult::Ok
                );

                if let Some((started, remote)) = early_session {
                    call.set_early_media(started.session);
                    if call.has_early_media() {
                        // Carried to the 200: a call that connects on its
                        // early media is as encrypted as that session, and a
                        // later re-INVITE is answered in SRTP to match.
                        call.srtp_active = started.srtp_active;
                        call.remote_media = Some(remote.for_session(started.srtp_active));
                    }
                }

                let has_early_media = call.has_early_media();

                // Notify frontend when the call moves to ringing, or when early media arrives.
                // A stray 180 for a connected call must not tell the UI it is ringing again.
                if (transitioned && !was_ringing)
                    || (had_early_session && has_early_media && call.is_ringing())
                {
                    let _ = event_tx.send(SipEvent::CallStateChanged(
                        CallEvent::new(&account_id, &call_id, "ringing", &remote_uri, "outbound")
                            .with_sip_call_id(&call_id_header)
                            .with_early_media(has_early_media),
                    ));
                }
            }
        }
        200 => {
            log::info!("Call answered (200 OK)");
            let to_tag = extract_to_tag(text).unwrap_or_default();
            let sdp = text.split("\r\n\r\n").nth(1).unwrap_or("");
            let answered_media = media::remote_media(sdp, None);
            let remote_rtp_addr = answered_media.as_ref().map(|remote| remote.addr);

            let mut route_set = extract_all_headers(text, "Record-Route");
            route_set.reverse();

            let session_expires = extract_header(text, "Session-Expires")
                .and_then(|v| {
                    v.split(';')
                        .next()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                })
                .unwrap_or(1800);

            // Extract all needed data in one read lock scope
            let call_data = {
                let s = state.read().await;
                s.find_call_by_header(&call_id_header)
                    .map(|(account, call)| {
                        let transport = account.transport.clone();
                        let server_addr = account.server_addr;
                        let local_addr = account.local_addr.unwrap_or_else(|| {
                            account
                                .transport
                                .as_ref()
                                .map(|t| t.local_addr())
                                .unwrap_or_else(|| "0.0.0.0:0".parse().unwrap())
                        });
                        let transport_param = account.config.transport.param().to_string();
                        (
                            transport,
                            server_addr,
                            local_addr,
                            transport_param,
                            call.remote_uri.clone(),
                            call.call_id_header.clone(),
                            // The ACK for a 2xx carries the INVITE's CSeq number
                            // (RFC 3261 §13.2.2.4), not the dialog's latest: a
                            // CANCEL or BYE sent since must not change it.
                            call.invite_cseq,
                            call.from_tag.clone(),
                            call.id.clone(),
                            call.local_rtp_port,
                            call.account_id.clone(),
                            call.local_srtp_key.clone(),
                            call.is_established() || call.is_ended(),
                        )
                    })
            };

            let (
                transport,
                server_addr,
                local_addr,
                transport_param,
                remote_uri,
                sip_call_id,
                cseq,
                from_tag,
                call_internal_id,
                local_rtp_port,
                account_id,
                local_srtp_key,
                already_answered,
            ) = match call_data {
                Some((Some(t), Some(sa), la, tp, ru, sci, cs, ft, cid, rp, aid, lsk, done)) => {
                    (t, sa, la, tp, ru, sci, cs, ft, cid, rp, aid, lsk, done)
                }
                _ => return,
            };

            // Determine From/To URIs for in-dialog ACK based on call direction.
            // For outbound calls: From = our local URI, To = remote URI
            // For inbound calls: From = remote URI, To = our local URI
            // But within a dialog, the From/To match the original INVITE direction.
            let (ack_from_uri, ack_to_uri) = {
                let s = state.read().await;
                if let Some((_, call)) = s.find_call_by_header(&call_id_header) {
                    (call.local_uri.clone(), call.remote_uri.clone())
                } else {
                    (
                        format!("sip:unknown@{}", local_addr.ip()),
                        remote_uri.clone(),
                    )
                }
            };

            // Extract remote Contact header URI from 200 OK (RFC 3261 Section 13.2.2.4)
            let remote_contact_uri =
                extract_header(text, "Contact").map(|c| builder::contact_uri(&c));
            let ack_target_uri = remote_contact_uri.as_deref().unwrap_or(&remote_uri);

            let ack = build_ack(
                ack_target_uri,
                local_addr,
                &sip_call_id,
                cseq,
                &from_tag,
                &to_tag,
                &transport_param,
                &builder::generate_branch(),
                &ack_from_uri,
                &ack_to_uri,
            );

            let _ = transport.send_to(ack.as_bytes(), server_addr).await;

            // Aria never sends a re-INVITE, so a 200 for a call already past
            // ringing is a retransmission: the peer did not see our ACK. It
            // needs the ACK above and nothing else. Running the rest again
            // started a second media session, and a second auto-recording
            // that split the call's audio across two files.
            //
            // A 200 for a call we already ended is different: the far end
            // answered as we cancelled. The ACK has just confirmed that
            // dialog, so it has to be closed with a BYE.
            if already_answered {
                let ended_unconfirmed = state
                    .read()
                    .await
                    .find_call_by_header(&call_id_header)
                    .is_some_and(|(_, call)| call.is_ended());
                if ended_unconfirmed {
                    bye_acknowledged_dialog(
                        state,
                        &call_id_header,
                        &to_tag,
                        remote_contact_uri.as_deref(),
                        &route_set,
                    )
                    .await;
                } else {
                    log::info!("Retransmitted 200 OK for {}, re-sent ACK", call_internal_id);
                }
                return;
            }

            // A rejected audio stream or a video-only response must not
            // connect a silent call. An empty final body can follow early
            // media and has no new stream to interpret.
            let refusal = {
                let s = state.read().await;
                s.find_call_by_header(&call_id_header)
                    .and_then(|(account, call)| {
                        let encrypted = builder::sdp_offers_savp(sdp)
                            && answered_media
                                .as_ref()
                                .is_some_and(|m| m.srtp_key.is_some());
                        if let Some(reason) = srtp_policy::end_outbound_unencrypted(
                            account.config.srtp_mode,
                            call.local_srtp_key.is_some(),
                            encrypted,
                        ) {
                            log::warn!("{reason}");
                            Some("encryption-required")
                        } else if builder::has_media_sections(sdp) && answered_media.is_none() {
                            Some("unsupported-audio")
                        } else {
                            None
                        }
                    })
            };
            if let Some(reason) = refusal {
                // The peer already answered. Sending a CANCEL at this point
                // would leave the remote dialog open.
                bye_acknowledged_dialog(
                    state,
                    &call_id_header,
                    &to_tag,
                    remote_contact_uri.as_deref(),
                    &route_set,
                )
                .await;
                let media = {
                    let mut s = state.write().await;
                    let Some((_, call)) = s.find_call_by_header_mut(&call_id_header) else {
                        return;
                    };
                    if call.is_ended() {
                        return;
                    }
                    let media = call.take_media();
                    let _ = call.process(CallFSMEvent::LocalHangup);
                    media
                };
                let mut event = CallEvent::new(
                    &account_id,
                    &call_internal_id,
                    "ended",
                    &remote_uri,
                    "outbound",
                )
                .with_sip_call_id(&call_id_header)
                .with_reason(reason);
                if let Some(path) = crate::sip::finish_call_media(&call_internal_id, media).await {
                    event = event.with_recording_path(path);
                }
                let _ = event_tx.send(SipEvent::CallStateChanged(event));
                return;
            }

            // Built when auto-record starts. Sent after the call-state event
            // below, so the frontend has the call in its list before it is told
            // the call is being recorded.
            let mut recording_event: Option<crate::sip::RecordingEvent> = None;

            let has_media;
            {
                let mut s = state.write().await;

                // Take the early-media session out first, so the mutable borrow
                // of the call ends before start_auto_record reads the account.
                let early_media =
                    if let Some((_, call)) = s.find_call_by_header_mut(&call_id_header) {
                        call.remote_contact = remote_contact_uri.clone();
                        let early_media = call.take_early_media();
                        call.set_to_tag(to_tag.clone());
                        let result = call.process(CallFSMEvent::Answered {
                            to_tag: to_tag.clone(),
                            remote_rtp: remote_rtp_addr,
                            route_set: route_set.clone(),
                            session_expires,
                        });
                        if matches!(result, TransitionResult::AlreadyEnded) {
                            // Hung up between the check above and here: same
                            // crossed CANCEL/200 case, one lock scope later.
                            drop(s);
                            drop(early_media);
                            bye_acknowledged_dialog(
                                state,
                                &call_id_header,
                                &to_tag,
                                remote_contact_uri.as_deref(),
                                &route_set,
                            )
                            .await;
                            return;
                        }
                        early_media
                    } else {
                        None
                    };
                has_media = early_media.is_some();

                // If we had early media, set it on the now-connected call.
                // Auto-record has to start here too: this branch skips the media
                // setup below entirely, so a peer that sent a 183 with SDP —
                // ordinary PSTN ringback — used to connect on the early media
                // session and was silently never recorded.
                //
                // Unless the 200's SDP points somewhere else than the 183's
                // (another address, codec or SRTP key): then the early session
                // is talking to the wrong place, and is replaced.
                if let Some(session) = early_media {
                    let stale = s
                        .find_call_by_header(&call_id_header)
                        .and_then(|(_, call)| {
                            let early = call.remote_media.as_ref()?;
                            let answered = answered_media.as_ref()?;
                            early.needs_restart_for(answered).then(|| media::MediaPlan {
                                local_port: call.local_rtp_port,
                                remote: answered.clone(),
                                local_srtp_key: call.local_srtp_key.clone(),
                                input_device: s.preferred_input_device.clone(),
                                output_device: s.preferred_output_device.clone(),
                            })
                        });
                    if let Some(plan) = stale {
                        log::info!(
                            "The 200 OK moves call {}'s media from its early-media session; restarting it",
                            call_internal_id
                        );
                        drop(s);
                        // Saves any recording; outside the lock.
                        let _ = tokio::task::spawn_blocking(move || drop(session)).await;
                        tokio::spawn(super::media_update::restart_media_on_offer_port(
                            Arc::clone(state),
                            event_tx.clone(),
                            call_internal_id.clone(),
                            plan,
                            sdp.to_string(),
                        ));
                    } else {
                        if let Some((_, call)) = s.find_call_by_header_mut(&call_id_header) {
                            call.set_media(session);
                        }
                        recording_event = s
                            .find_call_by_header(&call_id_header)
                            .and_then(|(_, call)| call.media())
                            .and_then(|media| {
                                s.start_auto_record(&account_id, &call_internal_id, media)
                            });
                    }
                }
            }

            if has_media {
                log::info!("Early media session already active, skipping new media setup");
            } else if let Some(remote) = answered_media {
                log::info!(
                    "Negotiated codec: {:?} on payload type {}",
                    remote.audio.codec,
                    remote.audio.pt
                );

                // Get preferred audio devices, and whether this account asked
                // for encryption. srtp_mode was only ever consulted when
                // *offering* a crypto line; nothing checked it against what came
                // back, so a peer could strip the line and get cleartext.
                let (input_dev, output_dev, srtp_preferred) = {
                    let s = state.read().await;
                    let preferred = s.get_account(&account_id).is_some_and(|a| {
                        a.config.srtp_mode != crate::sip::account::SrtpMode::Disabled
                    });
                    (
                        s.preferred_input_device.clone(),
                        s.preferred_output_device.clone(),
                        preferred,
                    )
                };

                // We offered a crypto line and the answer had none, or vice
                // versa. If this account asked for SRTP, that is a downgrade,
                // and continuing in the clear is the one outcome the user
                // cannot detect. SRTP is preferred, not required: a peer that
                // answers without a crypto line still gets a working call.
                // What must not happen is the UI claiming encryption anyway,
                // so the outcome is recorded on the call and surfaced.
                if local_srtp_key.is_none() || remote.srtp_key.is_none() {
                    if srtp_preferred {
                        log::warn!(
                            "SRTP was offered but the peer answered without usable \
                             key material; this call is NOT encrypted"
                        );
                    } else {
                        log::info!("Starting plain RTP media session (no SRTP keys)");
                    }
                }

                let plan = media::MediaPlan {
                    local_port: local_rtp_port,
                    remote,
                    local_srtp_key: local_srtp_key.clone(),
                    input_device: input_dev,
                    output_device: output_dev,
                };
                // The ports the call has held since our offer named them.
                let sockets = state
                    .write()
                    .await
                    .find_call_mut(&call_internal_id)
                    .and_then(|(_, call)| call.take_reserved_rtp());
                match media::start_call_media(&plan, sockets, sdp).await {
                    Ok(started) => {
                        let mut s = state.write().await;
                        if let Some((_, call)) = s.find_call_mut(&call_internal_id) {
                            call.srtp_active = started.srtp_active;
                            call.set_remote_rtp(plan.remote.addr);
                            call.remote_media =
                                Some(plan.remote.clone().for_session(started.srtp_active));
                            call.set_media(started.session);
                        }

                        // Only once the session is on the call. Media startup
                        // ran without the lock, and a call hung up in that
                        // window is gone; recording it would leave an orphaned
                        // WAV and announce a recording for a dead call.
                        recording_event = s
                            .find_call(&call_internal_id)
                            .and_then(|(_, call)| call.media())
                            .and_then(|media| {
                                s.start_auto_record(&account_id, &call_internal_id, media)
                            });
                    }
                    Err(e) => {
                        log::error!("Failed to start media: {}", e);
                    }
                }
            }

            // Hung up while media was starting: the call has already sent its
            // ended event, and a late "connected" would bring it back to life
            // in the UI.
            let srtp_active = {
                let mut s = state.write().await;
                match s.find_call_mut(&call_internal_id) {
                    Some((_, call)) if call.is_established() => {
                        if let Some(remote) = &call.remote_media {
                            call.telephone_event = builder::parse_telephone_event(
                                sdp,
                                remote.audio.codec.clock_rate(),
                            );
                        }
                        call.video
                            .complete(sdp, call.srtp_active, call.local_srtp_key.as_deref());
                        call.video.pause(call.remote_hold || call.is_held());
                        call.srtp_active
                    }
                    _ => {
                        log::info!("Call {} ended while media was starting", call_internal_id);
                        return;
                    }
                }
            };

            let _ = event_tx.send(SipEvent::CallStateChanged(
                CallEvent::new(
                    &account_id,
                    call_internal_id,
                    "connected",
                    remote_uri,
                    "outbound",
                )
                .with_sip_call_id(&call_id_header)
                .with_srtp_active(srtp_active),
            ));

            if let Some(event) = recording_event {
                let _ = event_tx.send(SipEvent::RecordingStateChanged(event));
            }
        }
        486 | 600 | 603 => {
            if is_stale_final_response(state, &call_id_header, text).await {
                return;
            }
            log::info!("Call rejected ({})", status);
            send_non_2xx_ack(state, &call_id_header, text).await;
            let mut s = state.write().await;
            if let Some((account_id, call)) = s.find_call_by_header_mut(&call_id_header) {
                let account_id = account_id.to_string();
                let call_id = call.id.clone();
                let remote_uri = call.remote_uri.clone();
                // A rejection for an already-ended call changes nothing; the
                // UI has had its ended event.
                if matches!(
                    call.process(CallFSMEvent::Reject { status }),
                    TransitionResult::Ok
                ) {
                    let _ = event_tx.send(SipEvent::CallStateChanged(
                        CallEvent::new(&account_id, &call_id, "ended", &remote_uri, "outbound")
                            .with_sip_response(status, text),
                    ));
                }
            }
        }
        401 | 407 if !direct => {
            if is_stale_final_response(state, &call_id_header, text).await {
                log::debug!("Ignoring retransmitted {} for a superseded INVITE", status);
                return;
            }

            // A non-2xx final response is ACKed with the INVITE's branch so
            // the server transaction can match it (RFC 3261 §17.1.1.3). This
            // arm used to build its own ACK with a fresh branch; the PBX never
            // matched it and retransmitted the 407 for 32 s, and each
            // retransmission came back through here.
            send_non_2xx_ack(state, &call_id_header, text).await;

            let proxy_auth = extract_header(
                text,
                if status == 407 {
                    "Proxy-Authenticate"
                } else {
                    "WWW-Authenticate"
                },
            );

            // Check if auth was already attempted
            {
                let mut s = state.write().await;
                if let Some((account_id, call)) = s.find_call_by_header_mut(&call_id_header) {
                    let account_id = account_id.to_string();
                    // Hung up before the challenge arrived: the ACK above
                    // closes the INVITE, and answering the challenge would
                    // ring the callee for a call the caller has abandoned.
                    if call.is_ended() {
                        log::info!(
                            "INVITE challenged ({}) after the call ended; not retrying",
                            status
                        );
                        return;
                    }
                    // A second challenge is a refusal unless it says the
                    // nonce was only stale (RFC 7616 §3.3): then the same
                    // credentials are retried with the new nonce, a bounded
                    // number of times. Telnyx expires nonces this way (#150).
                    let stale_retry = call.auth_attempted()
                        && proxy_auth.as_deref().is_some_and(is_stale)
                        && call.stale_auth_retries < MAX_STALE_AUTH_RETRIES;
                    if stale_retry {
                        call.stale_auth_retries += 1;
                        log::info!(
                            "INVITE challenged ({}) with a stale nonce; retrying ({}/{})",
                            status,
                            call.stale_auth_retries,
                            MAX_STALE_AUTH_RETRIES
                        );
                    } else if call.auth_attempted() {
                        log::error!("INVITE auth already attempted, giving up (loop guard)");
                        let call_id = call.id.clone();
                        let remote_uri = call.remote_uri.clone();
                        let result = call.process(CallFSMEvent::Fail {
                            reason: "Auth loop prevented".to_string(),
                        });
                        if matches!(result, TransitionResult::Ok) {
                            let _ = event_tx.send(SipEvent::CallStateChanged(CallEvent::new(
                                &account_id,
                                &call_id,
                                "ended",
                                &remote_uri,
                                "outbound",
                            )));
                        }
                        return;
                    }
                    call.set_auth_attempted();
                } else {
                    return;
                }
            }

            log::info!("INVITE challenged ({}), sending auth", status);
            let proxy_auth = match proxy_auth {
                Some(h) => h,
                None => {
                    log::error!("No auth challenge header for INVITE");
                    return;
                }
            };

            // Get account and call info for auth retry
            let retry_data = {
                let s = state.read().await;
                s.find_call_by_header(&call_id_header)
                    .map(|(account, call)| {
                        (
                            account.config.id.clone(),
                            account.config.clone(),
                            account.local_addr,
                            account.server_addr,
                            account.transport.clone(),
                            call.remote_uri.clone(),
                            call.call_id_header.clone(),
                            call.from_tag.clone(),
                            call.local_rtp_port,
                            call.sdp_public_ip,
                            account.public_addr,
                            call.local_srtp_key.clone(),
                            call.pull_id.clone(),
                            call.video.offer_section(),
                        )
                    })
            };

            let (
                _account_id,
                account_config,
                local_addr,
                server_addr,
                transport,
                remote_uri,
                sip_call_id,
                from_tag,
                rtp_port,
                offered_ip,
                public_addr,
                _existing_srtp_key,
                pull_id,
                video_section,
            ) = match retry_data {
                Some((
                    aid,
                    ac,
                    Some(la),
                    Some(sa),
                    Some(t),
                    ru,
                    sci,
                    ft,
                    rp,
                    oi,
                    pa,
                    sk,
                    pi,
                    vs,
                )) => (aid, ac, la, sa, t, ru, sci, ft, rp, oi, pa, sk, pi, vs),
                _ => return,
            };

            let auth = DigestAuth::from_challenge_with_realm(
                &proxy_auth,
                account_config.effective_auth_username(),
                &account_config.password,
                &remote_uri,
                "INVITE",
                account_config.auth_realm.as_deref(),
            );

            let auth_header = match auth {
                Some(a) => a.to_header(),
                None => {
                    log::error!("Failed to parse INVITE auth challenge");
                    return;
                }
            };

            let new_cseq = {
                let mut s = state.write().await;
                if let Some((_, call)) = s.find_call_by_header_mut(&sip_call_id) {
                    call.cseq += 1;
                    call.cseq
                } else {
                    return;
                }
            };

            let auth_type = if status == 407 {
                AuthHeaderType::ProxyAuthorization
            } else {
                AuthHeaderType::Authorization
            };

            // The address the INVITE being retried offered, so the offer does
            // not change between the two attempts. The first INVITE's address
            // comes from a per-call STUN probe; rebuilding it here from the
            // registration-time address alone (the fallback, for a call
            // placed before the field existed) flipped `c=` from the public
            // address to the LAN one on the authenticated INVITE.
            let public_ip = Some(
                offered_ip
                    .unwrap_or_else(|| {
                        crate::sip::media::sdp_address(
                            local_addr.ip(),
                            public_addr.map(|a| a.ip()),
                            Some(server_addr.ip()),
                        )
                    })
                    .to_string(),
            );
            // A pull names its call again: the PBX reads the header on the
            // INVITE it accepts, which is this one.
            let pull_header = pull_id
                .as_deref()
                .map(|id| (crate::sip::call_move::PULL_HEADER, id));
            let (invite, new_srtp_key) = build_invite_with_headers(
                &account_config,
                &remote_uri,
                local_addr,
                rtp_port,
                &sip_call_id,
                new_cseq,
                &from_tag,
                Some((&auth_header, auth_type)),
                public_ip.as_deref(),
                pull_header.as_slice(),
                video_section.as_deref(),
            );

            let branch = extract_via_branch(&invite);
            let call_id = {
                let mut s = state.write().await;
                let Some((_, call)) = s.find_call_by_header_mut(&sip_call_id) else {
                    return;
                };
                // Hung up while the credentials were being worked out.
                if call.is_ended() {
                    return;
                }
                call.last_invite_branch = branch;
                call.invite_cseq = new_cseq;
                // Update SRTP key (new key for auth retry SDP)
                if new_srtp_key.is_some() {
                    call.local_srtp_key = new_srtp_key;
                }
                call.id.clone()
            };

            if let Err(e) =
                crate::sip::send_invite(state, event_tx, &call_id, &transport, server_addr, invite)
                    .await
            {
                log::error!("Failed to send authenticated INVITE: {}", e);
            }
        }
        _ if status >= 400 || direct => {
            if is_stale_final_response(state, &call_id_header, text).await {
                return;
            }
            log::warn!("Call failed ({})", status);
            send_non_2xx_ack(state, &call_id_header, text).await;
            let mut s = state.write().await;
            if let Some((account_id, call)) = s.find_call_by_header_mut(&call_id_header) {
                let account_id = account_id.to_string();
                let call_id = call.id.clone();
                let remote_uri = call.remote_uri.clone();
                // Where the call was addressed, without the number or user:
                // a 484 or 404 usually means the PBX does not route that host.
                log::info!(
                    "Call failed ({}) for a call addressed to host {}",
                    status,
                    crate::sip::originate::uri_host(&remote_uri)
                        .as_deref()
                        .unwrap_or("(none)")
                );
                let result = call.process(CallFSMEvent::Fail {
                    reason: format!("Call failed: {}", status),
                });
                if matches!(result, TransitionResult::Ok) {
                    // The status rides on the event: a pull's refusal (404,
                    // 491...) tells the app what to do next.
                    let _ = event_tx.send(SipEvent::CallStateChanged(
                        CallEvent::new(&account_id, &call_id, "ended", &remote_uri, "outbound")
                            .with_sip_response(status, text),
                    ));
                }
            }
        }
        _ => {}
    }
}

/// Send a hop-by-hop ACK request for non-2xx final responses (RFC 3261 Section 17.1.1.3).
async fn send_non_2xx_ack(state: &Arc<RwLock<ManagerState>>, call_id_header: &str, text: &str) {
    let ack_info = {
        let s = state.read().await;
        s.find_call_by_header(call_id_header)
            .and_then(|(account, call)| {
                let transport = account.transport.clone()?;
                let server_addr = account.server_addr?;
                let local_addr = account.local_addr.unwrap_or_else(|| transport.local_addr());
                let transport_param = account.config.transport.param().to_string();
                let via_branch = call
                    .last_invite_branch
                    .clone()
                    .unwrap_or_else(builder::generate_branch);
                Some((
                    transport,
                    server_addr,
                    local_addr,
                    transport_param,
                    call.remote_uri.clone(),
                    call.call_id_header.clone(),
                    // The INVITE's CSeq, as its branch is (RFC 3261 §17.1.1.3).
                    call.invite_cseq,
                    call.from_tag.clone(),
                    call.local_uri.clone(),
                    via_branch,
                ))
            })
    };

    if let Some((
        transport,
        server_addr,
        local_addr,
        transport_param,
        remote_uri,
        sip_call_id,
        cseq,
        from_tag,
        local_uri,
        via_branch,
    )) = ack_info
    {
        let to_tag = extract_to_tag(text).unwrap_or_default();
        let ack = build_ack(
            &remote_uri,
            local_addr,
            &sip_call_id,
            cseq,
            &from_tag,
            &to_tag,
            &transport_param,
            &via_branch,
            &local_uri,
            &remote_uri,
        );
        let _ = transport.send_to(ack.as_bytes(), server_addr).await;
    }
}
