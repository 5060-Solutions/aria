//! Keep actual SIP, RTP, Tauri's wire format and dialog state in this proof.
//! No camera, microphone or external service is required.
use super::*;
use crate::sip::builder::extract_to_tag;
use serde_json::{json, Value};
use tokio::time::timeout;

const AV: &str = "m=video 41800 RTP/AVP 117\r\na=rtpmap:117 VP8/90000\r\na=sendrecv\r\n";
const SIP_ID: &str = "video@pbx";

async fn enable_video(mgr: &SipManager) {
    mgr.set_video_capabilities(serde_json::from_value(json!({"h264":true,"vp8":true})).unwrap())
        .await;
}
async fn status(mgr: &SipManager, id: &str) -> Value {
    serde_json::to_value(mgr.video_status(id).await).unwrap()
}
async fn wait_for_status(mgr: &SipManager, id: &str, key: &str, value: Value) {
    timeout(Duration::from_secs(4), async {
        while status(mgr, id).await[key] != value {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {key} = {value}"));
}

fn port(sdp: &str) -> u16 {
    sdp.lines()
        .find_map(|s| s.strip_prefix("m=video "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn inbound_video_requires_feature_and_answer_consent_and_matches_only_its_section() {
    for (enabled, consent) in [(false, true), (true, false), (true, true)] {
        let (mgr, mut rx, seen, sock, pbx, client) =
            client(SrtpMode::Disabled, InviteReply::Busy).await;
        if enabled {
            enable_video(&mgr).await;
        }
        let voice = pbx_sdp(
            41000,
            "RTP/AVP",
            "0 117",
            "a=rtpmap:117 telephone-event/8000\r\n",
        );
        // Video first, dynamic payload number shared with audio.
        let sdp = voice.replace("m=audio ", &format!("{AV}m=audio "));
        sock.send_to(
            invite(pbx, client, SIP_ID, 1, None, &sdp).as_bytes(),
            client,
        )
        .await
        .unwrap();
        let id = wait_for_call_state(&mut rx, "incoming").await;
        assert_eq!(status(&mgr, &id).await["offered"], enabled);
        if consent {
            mgr.answer_with_media(&id, true).await.unwrap();
        } else {
            mgr.answer(&id).await.unwrap();
        }
        let ok = final_response(&seen, 1).await;
        assert!(ok.starts_with("SIP/2.0 200"));
        assert!(ok.find("m=video") < ok.find("m=audio"));
        assert_eq!(m_line(body(&ok)).1, vec![0, 117]);
        assert_eq!(session(&mgr, &id).await.unwrap().remote.port(), 41000);
        assert_eq!(port(&ok) != 0, enabled && consent);
        let info = status(&mgr, &id).await;
        assert_eq!(info["session"].is_number(), enabled && consent);
        assert_eq!(info["cameraOpen"], false);
        if enabled && consent {
            assert_eq!(info["codec"], "vp8");
            assert!(ok.contains(&format!("m=video {} RTP/AVP 117", port(&ok))));
            let track = info["session"].as_u64().unwrap() as u32;
            wait_for_status(&mgr, &id, "pending", json!(false)).await;
            assert_ne!(mgr.video_camera(&id, track, true).await.unwrap(), 0);
            mgr.set_video_capabilities(Default::default()).await;
            assert!(mgr.video_camera(&id, track, true).await.is_err());
            assert!(status(&mgr, &id).await["session"].is_null());
            assert!(session(&mgr, &id).await.is_some());
        }
        mgr.hangup(&id).await.unwrap();
    }
}

#[tokio::test]
async fn encrypted_video_has_separate_sdes_keys_and_declines_a_reused_key_only_for_video() {
    for unique in [false, true] {
        let (mgr, mut rx, seen, sock, pbx, client) =
            client(SrtpMode::Required, InviteReply::Busy).await;
        enable_video(&mgr).await;
        let key = || rtp_engine::srtp::SrtpContext::generate().unwrap().1;
        let sound = key();
        let camera = if unique { key() } else { sound.clone() };
        let extra=format!("a=crypto:2 AES_CM_128_HMAC_SHA1_80 inline:{sound}\r\nm=video 41800 RTP/SAVP 115\r\na=rtpmap:115 H264/90000\r\na=fmtp:115 packetization-mode=1;profile-level-id=42e01f;level-asymmetry-allowed=1\r\na=crypto:7 AES_CM_128_HMAC_SHA1_80 inline:{camera}\r\n");
        let sdp = pbx_sdp(41000, "RTP/SAVP", "0", &extra);
        sock.send_to(
            invite(pbx, client, SIP_ID, 1, None, &sdp).as_bytes(),
            client,
        )
        .await
        .unwrap();
        let id = wait_for_call_state(&mut rx, "incoming").await;
        mgr.answer_with_media(&id, true).await.unwrap();
        let ok = final_response(&seen, 1).await;
        assert!(ok.starts_with("SIP/2.0 200"));
        assert!(ok.contains("a=crypto:2 "));
        assert_eq!(ok.contains("a=crypto:7 "), unique);
        assert_eq!(port(&ok) != 0, unique);
        assert_eq!(status(&mgr, &id).await["encrypted"], unique);
        assert!(mgr.state.read().await.find_call(&id).unwrap().1.srtp_active);
        assert!(!ok.contains(&sound) && !ok.contains(&camera));
        if unique {
            let keys: Vec<_> = body(&ok)
                .lines()
                .filter_map(|s| s.split_once("inline:").map(|v| v.1))
                .collect();
            assert_eq!(keys.len(), 2);
            assert_ne!(keys[0], keys[1]);
        }
        mgr.hangup(&id).await.unwrap();
    }
}

#[tokio::test]
async fn remote_video_upgrade_allows_decline_cancel_glare_hold_and_downgrade_without_restarting_audio(
) {
    let (mgr, mut rx, seen, sock, pbx, client) =
        client(SrtpMode::Disabled, InviteReply::Busy).await;
    enable_video(&mgr).await;
    let voice = pbx_sdp(41000, "RTP/AVP", "0", "");
    let sdp = format!("{voice}{AV}");
    let (id, ok) = answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &voice).await;
    let original = session(&mgr, &id).await.unwrap();
    let tag = extract_to_tag(&ok).unwrap();
    let request = |seq, sdp: &str| invite(pbx, client, SIP_ID, seq, Some(&tag), sdp);
    let send = |message: String| {
        let sock = sock.clone();
        async move {
            sock.send_to(message.as_bytes(), client).await.unwrap();
        }
    };
    send(request(2, &sdp)).await;
    wait_for_status(&mgr, &id, "requested", json!(true)).await;
    assert!(mgr.request_video(&id).await.is_err());
    send(request(3, &sdp)).await;
    assert!(final_response(&seen, 3).await.starts_with("SIP/2.0 491"));
    mgr.answer_video_request(&id, 2, false).await.unwrap();
    let declined = final_response(&seen, 2).await;
    assert_eq!(port(&declined), 0);
    assert_eq!(session(&mgr, &id).await.unwrap(), original);

    send(request(4, &sdp)).await;
    wait_for_status(&mgr, &id, "requested", json!(true)).await;
    send(request(4, "").replace("INVITE", "CANCEL")).await;
    assert!(final_response(&seen, 4).await.starts_with("SIP/2.0 487"));
    assert!(mgr.answer_video_request(&id, 4, true).await.is_err());

    send(request(5, &sdp)).await;
    wait_for_status(&mgr, &id, "requested", json!(true)).await;
    assert!(mgr.answer_video_request(&id, 4, true).await.is_err());
    mgr.answer_video_request(&id, 5, true).await.unwrap();
    let accepted = final_response(&seen, 5).await;
    assert_ne!(port(&accepted), 0);
    let track = status(&mgr, &id).await["session"].as_u64().unwrap() as u32;
    wait_for_status(&mgr, &id, "pending", json!(false)).await;
    assert_ne!(mgr.video_camera(&id, track, true).await.unwrap(), 0);
    send(request(6, &sdp.replace("m=video", "a=sendonly\r\nm=video"))).await;
    assert_eq!(port(&final_response(&seen, 6).await), port(&accepted));
    assert!(mgr.video_camera(&id, track, true).await.is_err());
    send(request(7, &sdp)).await;
    assert_eq!(port(&final_response(&seen, 7).await), port(&accepted));
    assert_eq!(status(&mgr, &id).await["cameraOpen"], false);
    send(request(8, &sdp.replace("41800", "0"))).await;
    assert_eq!(port(&final_response(&seen, 8).await), 0);
    assert_eq!(session(&mgr, &id).await.unwrap(), original);
    assert!(status(&mgr, &id).await["session"].is_null());
    mgr.hangup(&id).await.unwrap();
}

async fn recv(sock: &UdpSocket, expected: &str) -> (String, SocketAddr) {
    let mut packet = [0; 8192];
    let (n, source) = timeout(Duration::from_secs(5), sock.recv_from(&mut packet))
        .await
        .unwrap()
        .unwrap();
    let message = String::from_utf8(packet[..n].to_vec()).unwrap();
    assert!(
        message.starts_with(expected),
        "expected {expected}, got {:?}",
        message.lines().next()
    );
    assert!(
        header(&message, "Authorization").is_none()
            && header(&message, "Proxy-Authorization").is_none()
    );
    (message, source)
}

#[tokio::test]
async fn direct_video_bypasses_registered_proxy_and_exchanges_binary_frames_from_the_advertised_port(
) {
    let (pbx, seen) = start_pbx().await;
    let (mgr, mut rx, _) = registered_client(pbx, &seen).await;
    enable_video(&mgr).await;
    mgr.set_direct_enabled(true).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = peer.local_addr().unwrap();
    let media = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    mgr.make_direct_call_with_media(&format!("sip:alice@{addr}"), &id, None, true)
        .await
        .unwrap();
    let (offer, client) = recv(&peer, "INVITE ").await;
    assert!(offer.find("m=audio") < offer.find("m=video"));
    let video = port(&offer);
    assert_ne!(video, m_line(&offer).0);
    assert!(offer.contains(&format!("m=video {video} RTP/AVP 102 96")));
    let answer=pbx_sdp(41000,"RTP/AVP","0",&format!("m=video {} RTP/AVP 102\r\na=rtpmap:102 H264/90000\r\na=fmtp:102 profile-level-id=42e01f;packetization-mode=1\r\n",media.local_addr().unwrap().port()));
    peer.send_to(
        respond_sdp(
            &offer,
            200,
            "OK",
            &format!("Contact: <sip:alice@{addr}>"),
            &answer,
        )
        .as_bytes(),
        client,
    )
    .await
    .unwrap();
    recv(&peer, "ACK ").await;
    assert_eq!(wait_for_call_state(&mut rx, "connected").await, id);
    let info = status(&mgr, &id).await;
    assert_eq!(info["codec"], "h264");
    assert_eq!(info["cameraOpen"], false);
    let track = info["session"].as_u64().unwrap() as u32;
    let token = mgr.video_camera(&id, track, true).await.unwrap();
    let sample = [0, 0, 0, 1, 0x65, 0x12, 0x34, 0x56];
    let mut message = id.as_bytes().to_vec();
    message.extend(track.to_be_bytes());
    message.extend(token.to_be_bytes());
    let header_len = message.len();
    // A quiet camera returns an empty poll. The WebView keeps reading, and a
    // live camera sends fresh frames even if a previous one aged out.
    let result = timeout(Duration::from_secs(3), async {
        let mut frame = mgr.video_receive(&id, track, false).await.unwrap();
        assert!(frame.is_empty(), "no picture before the first camera frame");
        let started = std::time::Instant::now();
        let mut buf = [0; 1500];
        while frame.is_empty() {
            let pts = 42_000 + started.elapsed().as_micros() as u64;
            message.truncate(header_len);
            message.extend(pts.to_be_bytes());
            message.extend(sample);
            mgr.video_send(&message).await.unwrap();
            let Ok(packet) = timeout(Duration::from_millis(250), media.recv_from(&mut buf)).await
            else {
                continue;
            };
            let (n, src) = packet.unwrap();
            assert_eq!(src.port(), video);
            assert!(n > 12, "missing RTP payload");
            assert_eq!(buf[1] & 127, 102);
            media.send_to(&buf[..n], src).await.unwrap();
            frame = mgr.video_receive(&id, track, false).await.unwrap();
        }
        frame
    })
    .await
    .expect("no H.264 picture looped back from the advertised port");
    assert_eq!(result.len(), 5 + sample.len());
    assert_eq!(result[0], 1, "expected an H.264 keyframe");
    assert_eq!(&result[5..], &sample);
    mgr.hold(&id, true).await.unwrap();
    assert!(mgr.video_send(&message).await.is_err());
    mgr.hold(&id, false).await.unwrap();
    assert!(mgr.video_send(&message).await.is_err());
    mgr.hangup(&id).await.unwrap();
    let (bye, _) = recv(&peer, "BYE ").await;
    peer.send_to(respond(&bye, 200, "OK", &[]).as_bytes(), client)
        .await
        .unwrap();
    assert!(mgr.video_send(&message).await.is_err());
    assert!(seen.lock().unwrap().invites.is_empty());
}

#[tokio::test]
async fn direct_audio_upgrade_preserves_audio_on_challenge_then_negotiates_on_explicit_retry() {
    let (mgr, mut rx) = manager();
    enable_video(&mgr).await;
    mgr.set_direct_enabled(true).await;
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = peer.local_addr().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    mgr.make_direct_call(&format!("sip:alice@{addr}"), &id, None)
        .await
        .unwrap();
    let (offer, client) = recv(&peer, "INVITE ").await;
    assert!(!offer.contains("m=video"));
    let voice = pbx_sdp(
        41000,
        "RTP/AVP",
        "0 108",
        "a=rtpmap:108 telephone-event/8000\r\n",
    );
    let contact = format!("Contact: <sip:alice@{addr}>");
    peer.send_to(
        respond_sdp(&offer, 200, "OK", &contact, &voice).as_bytes(),
        client,
    )
    .await
    .unwrap();
    recv(&peer, "ACK ").await;
    wait_for_call_state(&mut rx, "connected").await;
    let baseline = session(&mgr, &id).await.unwrap();
    for code in [407, 488, 200] {
        mgr.request_video(&id).await.unwrap();
        let (update, _) = recv(&peer, "INVITE ").await;
        assert_eq!(m_line(&update), (m_line(&offer).0, vec![0, 108]));
        assert!(update.contains("m=video"));
        let reply = if code == 200 {
            let sdp = format!("{voice}{}", AV.replace("117", "96"));
            respond_sdp(&update, code, "OK", &contact, &sdp)
        } else {
            respond(
                &update,
                code,
                "Rejected",
                &["Proxy-Authenticate: Digest realm=\"pbx\", nonce=\"123\"".into()],
            )
        };
        peer.send_to(reply.as_bytes(), client).await.unwrap();
        recv(&peer, "ACK ").await;
        assert_eq!(status(&mgr, &id).await["session"].is_number(), code == 200);
        assert_eq!(session(&mgr, &id).await.unwrap(), baseline);
    }
    mgr.hangup(&id).await.unwrap();
    let (bye, _) = recv(&peer, "BYE ").await;
    peer.send_to(respond(&bye, 200, "OK", &[]).as_bytes(), client)
        .await
        .unwrap();
}

#[tokio::test]
async fn provider_digest_retry_preserves_both_offered_media_streams_and_a_voice_answer_stays_audio()
{
    let (mgr, mut rx, seen, _, _, _) =
        client(SrtpMode::Disabled, InviteReply::ChallengeThenAnswer).await;
    enable_video(&mgr).await;
    let id = uuid::Uuid::new_v4().to_string();
    let target = "sip:123456789.passcode==..85749261@harness.lan";
    mgr.make_call_with_media(target, &id, true).await.unwrap();
    assert_eq!(wait_for_call_state(&mut rx, "connected").await, id);
    assert!(status(&mgr, &id).await["session"].is_null());
    {
        let got = seen.lock().unwrap();
        assert!(got.invites.len() >= 2);
        let first = &got.invites[0];
        let retry = got.invites.last().unwrap();
        assert!(retry.contains("Proxy-Authorization:"));
        assert!(first.contains(target) && retry.contains(target));
        assert_eq!(port(first), port(retry));
        assert_eq!(m_line(first), m_line(retry));
    }
    // The wire carries the chosen URI. Diagnostic JSON, live status and
    // MCP call summaries must not carry its passcode or host key.
    let snapshot = serde_json::to_string(&mgr.get_system_status().await).unwrap();
    assert!(snapshot.contains("123456789.REDACTED@harness.lan"));
    for result in [
        snapshot,
        serde_json::to_string(&mgr.get_diagnostics().await).unwrap(),
    ] {
        assert!(!result.contains("passcode") && !result.contains("85749261"));
    }
    mgr.hangup(&id).await.unwrap();
}

async fn wait_for_offer(mgr: &SipManager, seen: &Arc<Mutex<Seen>>, id: &str) -> String {
    timeout(Duration::from_secs(3), async {
        while mgr
            .state
            .read()
            .await
            .find_call(id)
            .unwrap()
            .1
            .pending_2xx
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        mgr.request_video(id).await.unwrap();
        loop {
            if let Some(message) = seen.lock().unwrap().invites.first().cloned() {
                break message;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn voice_relay_move_or_rekey_in_a_video_answer_keeps_our_port_mute_and_security() {
    for secure in [false, true] {
        let mode = if secure {
            SrtpMode::Required
        } else {
            SrtpMode::Disabled
        };
        let (mgr, mut rx, seen, sock, pbx, client) = client(mode, InviteReply::Silent).await;
        enable_video(&mgr).await;
        let profile = if secure { "RTP/SAVP" } else { "RTP/AVP" };
        let make_key = || {
            if secure {
                format!(
                    "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{}\r\n",
                    rtp_engine::srtp::SrtpContext::generate().unwrap().1
                )
            } else {
                String::new()
            }
        };
        let first = pbx_sdp(41000, profile, "0", &make_key());
        let (id, initial) =
            answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &first).await;
        let before = session(&mgr, &id).await.unwrap();
        mgr.mute(&id, true).await.unwrap();
        let offer = wait_for_offer(&mgr, &seen, &id).await;
        let media_port = m_line(&initial).0;
        assert_eq!(m_line(&offer).0, media_port);
        let new_port = if secure { 41000 } else { 41008 };
        let audio_key = make_key();
        let answer = pbx_sdp(
            new_port,
            profile,
            "0",
            &format!(
                "{audio_key}m=video 41802 {profile} 96\r\na=rtpmap:96 VP8/90000\r\n{}",
                make_key()
            ),
        );
        let response = respond_sdp(
            &offer,
            200,
            "OK",
            &format!("Contact: <sip:200@{pbx}>"),
            &answer,
        );
        sock.send_to(response.as_bytes(), client).await.unwrap();
        wait_for_status(&mgr, &id, "codec", json!("vp8")).await;
        let after = session(&mgr, &id).await.unwrap();
        assert_eq!(after.remote.port(), new_port);
        assert_ne!(after.ssrc, before.ssrc);
        assert!(after.muted);
        {
            let s = mgr.state.read().await;
            let call = s.find_call(&id).unwrap().1;
            assert_eq!(call.local_rtp_port, media_port);
            assert_eq!(call.srtp_active, secure);
            assert_eq!(
                call.remote_media.as_ref().unwrap().srtp_key,
                crate::sip::builder::parse_sdp_crypto(&answer)
            );
        }
        // A 200 retransmission is ACKed, never a second restart.
        sock.send_to(response.as_bytes(), client).await.unwrap();
        timeout(Duration::from_secs(2), async {
            while seen.lock().unwrap().acks < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(session(&mgr, &id).await.unwrap(), after);
        mgr.hangup(&id).await.unwrap();
    }
}

#[tokio::test]
async fn a_video_upgrade_cannot_move_encrypted_audio_to_plaintext_or_a_reflected_key() {
    for reflect in [false, true] {
        let (mgr, mut rx, seen, sock, pbx, client) =
            client(SrtpMode::Required, InviteReply::Silent).await;
        enable_video(&mgr).await;
        let initial = pbx_sdp(
            41000,
            "RTP/SAVP",
            "0",
            &format!(
                "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{}\r\n",
                rtp_engine::srtp::SrtpContext::generate().unwrap().1
            ),
        );
        let (id, _) = answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &initial).await;
        let before = session(&mgr, &id).await.unwrap();
        let offer = wait_for_offer(&mgr, &seen, &id).await;
        let answer = if reflect {
            body(&offer).replace(&format!("m=audio {} ", m_line(&offer).0), "m=audio 41008 ")
        } else {
            pbx_sdp(41008, "RTP/AVP", "0", &AV.replace("117", "96"))
        };
        let response = respond_sdp(
            &offer,
            200,
            "OK",
            &format!("Contact: <sip:200@{pbx}>"),
            &answer,
        );
        sock.send_to(response.as_bytes(), client).await.unwrap();
        wait_for_status(&mgr, &id, "pending", json!(false)).await;
        assert!(status(&mgr, &id).await["session"].is_null());
        assert_eq!(session(&mgr, &id).await.unwrap(), before);
        assert!(mgr.state.read().await.find_call(&id).unwrap().1.srtp_active);
        mgr.hangup(&id).await.unwrap();
    }
}

#[tokio::test]
async fn disable_or_hangup_stops_an_unanswered_upgrade_and_releases_its_socket_pair() {
    for disable in [true, false] {
        let (mgr, mut rx, seen, sock, pbx, client) =
            client(SrtpMode::Disabled, InviteReply::Silent).await;
        enable_video(&mgr).await;
        let voice = pbx_sdp(41000, "RTP/AVP", "0", "");
        let (id, _) = answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &voice).await;
        let baseline = session(&mgr, &id).await.unwrap();
        let offer = wait_for_offer(&mgr, &seen, &id).await;
        let branch = crate::sip::builder::extract_via_branch(&offer).unwrap();
        let video = port(&offer);
        let transactions = mgr.state.read().await.transactions.clone();
        assert!(transactions.in_flight(&branch, "INVITE"));
        if disable {
            mgr.set_video_capabilities(Default::default()).await;
        } else {
            mgr.hangup(&id).await.unwrap();
        }
        assert!(!transactions.in_flight(&branch, "INVITE"));
        assert_eq!(status(&mgr, &id).await["pending"], false);
        let _rtp = UdpSocket::bind(("0.0.0.0", video)).await.unwrap();
        let _rtcp = UdpSocket::bind(("0.0.0.0", video + 1)).await.unwrap();
        if disable {
            let answer = pbx_sdp(41008, "RTP/AVP", "0", &AV.replace("117", "96"));
            let response = respond_sdp(
                &offer,
                200,
                "OK",
                &format!("Contact: <sip:200@{pbx}>"),
                &answer,
            );
            sock.send_to(response.as_bytes(), client).await.unwrap();
            timeout(Duration::from_secs(2), async {
                while seen.lock().unwrap().acks == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(session(&mgr, &id).await.unwrap(), baseline);
            assert!(status(&mgr, &id).await["session"].is_null());
            mgr.hangup(&id).await.unwrap();
        }
    }
}

#[tokio::test]
async fn an_upgrade_reuses_the_previous_stream_order_and_mids_even_after_answering_voice_only() {
    for reorder in [false, true] {
        let (mgr, mut rx, seen, sock, pbx, client) =
            client(SrtpMode::Disabled, InviteReply::Silent).await;
        enable_video(&mgr).await;
        let voice = pbx_sdp(41000, "RTP/AVP", "0", "a=mid:voice\r\n");
        let video = format!("{AV}a=mid:camera\r\n");
        let other = "m=application 0 TCP/MSRP *\r\na=mid:other\r\n";
        let initial = voice.replace("m=audio ", &format!("{video}{other}m=audio "));
        let (id, first) =
            answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &initial).await;
        assert_eq!(port(&first), 0);
        let baseline = session(&mgr, &id).await.unwrap();
        let offer = wait_for_offer(&mgr, &seen, &id).await;
        assert!(offer.find("m=video") < offer.find("m=application"));
        assert!(offer.find("m=application") < offer.find("m=audio"));
        assert!(offer.contains(other));
        assert_eq!(
            offer
                .lines()
                .filter(|l| l.starts_with("a=mid:"))
                .collect::<Vec<_>>(),
            ["a=mid:camera", "a=mid:other", "a=mid:voice"]
        );
        let answer = if reorder {
            format!("{voice}{other}{video}")
        } else {
            initial
        }
        .replace("117", "96");
        let response = respond_sdp(
            &offer,
            200,
            "OK",
            &format!("Contact: <sip:200@{pbx}>"),
            &answer,
        );
        sock.send_to(response.as_bytes(), client).await.unwrap();
        wait_for_status(&mgr, &id, "pending", json!(false)).await;
        assert_eq!(status(&mgr, &id).await["session"].is_number(), !reorder);
        assert_eq!(session(&mgr, &id).await.unwrap(), baseline);
        mgr.hangup(&id).await.unwrap();
    }
}

#[tokio::test]
async fn lost_upgrade_reply_retries_and_waits_for_the_right_ack_without_ending_voice() {
    let (pbx, seen, sock) = start_pbx_with_options(PbxOptions {
        ack_invite_200: false,
        ..Default::default()
    })
    .await;
    let (mgr, mut rx, client) = registered_client_with(pbx, &seen, fast_timing()).await;
    enable_video(&mgr).await;
    let voice = pbx_sdp(41000, "RTP/AVP", "0", "");
    let (id, initial) = answered(&mgr, &mut rx, &seen, &sock, (pbx, client), SIP_ID, &voice).await;
    let baseline = session(&mgr, &id).await.unwrap();
    let tag = extract_to_tag(&initial).unwrap();
    sock.send_to(ack_for_200(&initial, pbx, client).as_bytes(), client)
        .await
        .unwrap();
    for seq in [2u32, 3] {
        let request = invite(
            pbx,
            client,
            SIP_ID,
            seq,
            Some(&tag),
            &format!("{voice}{AV}"),
        );
        sock.send_to(request.as_bytes(), client).await.unwrap();
        wait_for_status(&mgr, &id, "requested", json!(true)).await;
        mgr.answer_video_request(&id, seq, true).await.unwrap();
        let ok = final_response(&seen, seq).await;
        let session_id = status(&mgr, &id).await["session"].as_u64().unwrap() as u32;
        assert!(mgr.video_camera(&id, session_id, true).await.is_err());
        let ack = ack_for_200(&ok, pbx, client);
        sock.send_to(
            ack.replace("tag=caller1", "tag=somebody").as_bytes(),
            client,
        )
        .await
        .unwrap();
        timeout(Duration::from_secs(2), async {
            while seen
                .lock()
                .unwrap()
                .responses
                .iter()
                .filter(|s| **s == ok)
                .count()
                < 2
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the final response was retransmitted byte for byte");
        if seq == 2 {
            // No ACK by 64 * T1. Release the video pair, never the voice call.
            wait_for_status(&mgr, &id, "session", Value::Null).await;
            assert!(mgr.video_camera(&id, session_id, true).await.is_err());
        } else {
            sock.send_to(ack.as_bytes(), client).await.unwrap();
            wait_for_status(&mgr, &id, "pending", json!(false)).await;
            assert_ne!(mgr.video_camera(&id, session_id, true).await.unwrap(), 0);
        }
        assert_eq!(session(&mgr, &id).await.unwrap(), baseline);
    }
    mgr.hangup(&id).await.unwrap();
}
