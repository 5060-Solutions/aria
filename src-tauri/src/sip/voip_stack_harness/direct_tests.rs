//! Direct SIP calls exercise the same dialog machinery as registered calls,
//! but the peer must never see a REGISTER or a provider credential.
use super::*;
use crate::sip::direct::Identity;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

async fn direct(mgr: &SipManager, uri: &str) -> Result<String, String> {
    mgr.make_direct_call(uri, &id(), None).await
}

#[tokio::test]
async fn direct_requires_opt_in_and_a_non_emergency_address() {
    let (peer, seen) = start_pbx().await;
    let (mgr, _) = manager();
    let uri = format!("sip:alice@{peer}");
    assert!(direct(&mgr, &uri).await.unwrap_err().contains("disabled"));
    mgr.set_direct_enabled(true).await;
    for invalid in [
        "101",
        "sip:101",
        "sip:*97@pbx",
        "sip:911@host",
        "sip:+112@host",
        "sip:%39%31%31@host",
        "sip:alice:secret@host",
        "sip:bob@host?subject=x",
    ] {
        assert!(direct(&mgr, invalid).await.is_err(), "{invalid}");
    }
    mgr.set_direct_enabled(false).await;
    assert!(direct(&mgr, &uri).await.is_err());
    assert!(seen.lock().unwrap().invites.is_empty());
    assert!(mgr.state.read().await.direct_calls.is_empty());
}

#[tokio::test]
async fn direct_by_srv_without_an_account_acks_and_ends_on_remote_bye() {
    let (peer, seen) = start_pbx_with(InviteReply::AnswerTwiceThenHangUp).await;
    let (mgr, mut rx) = manager_with_srv(&[(1, peer.port())]);
    mgr.set_direct_enabled(true).await;
    let uri = "sip:Alice.Sales@harness.lan";
    let call_id = direct(&mgr, uri).await.expect("no provider required");
    let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(8)).await;
    assert!(states.iter().any(|s| s == "connected"), "{states:?}");
    assert_eq!(states.last().map(String::as_str), Some("ended"));
    {
        let got = seen.lock().unwrap();
        assert!(got.register_times.is_empty());
        assert_eq!(got.invites.len(), 1);
        assert!(got.invites[0].starts_with(&format!("INVITE {uri} SIP/2.0")));
        assert!(got.acks >= 2);
    }
    assert!(mgr.state.read().await.accounts.is_empty());
}

#[tokio::test]
async fn direct_bypasses_proxy_and_keeps_provider_transport_for_the_next_call() {
    let (proxy, provider) = start_pbx().await;
    let (peer, seen) =
        start_pbx_with(InviteReply::TryingThenLateAnswer(Duration::from_millis(30))).await;
    let (mgr, mut rx) = manager();
    let cfg = account(proxy, None, PASSWORD);
    let owner = cfg.id.clone();
    register(&mgr, cfg).await.unwrap();
    let original = mgr.state.read().await.accounts[&owner].local_addr;
    mgr.set_direct_enabled(true).await;
    let uri = format!("sip:alice@{peer}");
    let identity = Identity {
        username: "desk".into(),
        domain: "identity.invalid".into(),
        ..Default::default()
    };
    let call_id = mgr
        .make_direct_call(&uri, &id(), Some(identity))
        .await
        .unwrap();
    let states = call_states_until(&mut rx, &call_id, "connected", Duration::from_secs(6)).await;
    assert!(states.iter().any(|s| s == "connected"), "{states:?}");
    mgr.hold(&call_id, true).await.unwrap();
    assert!(mgr
        .state
        .read()
        .await
        .find_call(&call_id)
        .unwrap()
        .1
        .is_held());
    mgr.hold(&call_id, false).await.unwrap();
    {
        let state = mgr.state.read().await;
        let (a, _) = state.find_call(&call_id).unwrap();
        assert!(a.config.password.is_empty());
        assert!(a.config.auth_username.is_none() && a.config.auth_realm.is_none());
        assert!(!a.config.tls_insecure && !a.config.enabled);
        assert_ne!(a.local_addr, original);
        assert_eq!(a.server_addr, Some(peer));
        assert_eq!(state.active_account_id.as_ref(), Some(&owner));
        assert_eq!(state.accounts.len(), 1);
        assert_eq!(state.accounts[&owner].local_addr, original);
    }
    assert!(provider.lock().unwrap().invites.is_empty());
    assert!(mgr
        .transfer_blind(&call_id, "sip:bob@example.invalid")
        .await
        .is_err());
    mgr.hangup(&call_id).await.unwrap();
    let next = mgr.make_call("sip:2001@harness.lan").await.unwrap();
    call_states_until(&mut rx, &next, "ended", Duration::from_secs(5)).await;
    let got = seen.lock().unwrap();
    assert!(got.register_times.is_empty());
    assert_eq!(got.invites.len(), 1);
    assert!(header(&got.invites[0], "From")
        .unwrap()
        .contains("desk@identity.invalid"));
    assert!(header(&got.invites[0], "Via")
        .unwrap()
        .contains("127.0.0.1:"));
    assert!(header(&got.invites[0], "Contact")
        .unwrap()
        .contains("127.0.0.1:"));
    assert!(got.invites[0].contains("c=IN IP4 127.0.0.1"));
    assert!(!got.invites[0].contains("0.0.0.0"));
    assert!(!got.invites[0].contains(PASSWORD));
    assert!(header(&got.invites[0], "Authorization").is_none());
    assert!(got.acks > 0);
    assert_eq!(got.byes.len(), 1);
    assert_eq!(provider.lock().unwrap().invites.len(), 1);
}

#[tokio::test]
async fn direct_acknowledges_challenges_without_sending_credentials_or_retrying() {
    let (mgr, mut rx) = manager();
    let (proxy, provider) = start_pbx().await;
    register(&mgr, account(proxy, None, PASSWORD))
        .await
        .unwrap();
    mgr.set_direct_enabled(true).await;
    for reply in [InviteReply::ChallengeThenAnswer, InviteReply::Refuse(401)] {
        let (peer, seen) = start_pbx_with(reply).await;
        let call_id = direct(&mgr, &format!("sip:bob@{peer}")).await.unwrap();
        let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(5)).await;
        assert_eq!(states.last().map(String::as_str), Some("ended"));
        tokio::time::sleep(Duration::from_millis(80)).await;
        let got = seen.lock().unwrap();
        assert_eq!(got.invites.len(), 1);
        assert!(got.acks >= 1);
        assert!(got.register_times.is_empty());
        assert!(header(&got.invites[0], "Proxy-Authorization").is_none());
        assert!(header(&got.invites[0], "Authorization").is_none());
    }
    assert!(provider.lock().unwrap().invites.is_empty());
}

async fn assert_route_released(mgr: &SipManager, address: SocketAddr) {
    tokio::time::timeout(Duration::from_secs(7), async {
        loop {
            let empty = mgr.state.read().await.direct_calls.is_empty();
            if empty && UdpSocket::bind(address).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("direct signaling socket must be reusable without further traffic");
}

#[tokio::test]
async fn direct_hangup_or_disabling_during_setup_prevents_invite_and_releases_transport() {
    let (peer, seen) = start_pbx().await;
    let (mgr, mut rx) = manager_with(fast_timing());
    let stun = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    mgr.state.write().await.stun_servers = vec![stun.local_addr().unwrap().to_string()].into();
    for disable in [false, true] {
        mgr.set_direct_enabled(true).await;
        let call_id = id();
        let manager = mgr.clone();
        let cid = call_id.clone();
        let call = tokio::spawn(async move {
            manager
                .make_direct_call(&format!("sip:alice@{peer}"), &cid, None)
                .await
        });
        // The transport is open but the INVITE is waiting for this STUN response.
        tokio::time::timeout(Duration::from_secs(3), stun.recv_from(&mut [0u8; 1024]))
            .await
            .unwrap()
            .unwrap();
        let local = mgr.state.read().await.direct_calls[&format!("direct:{call_id}")]
            .local_addr
            .unwrap();
        if disable {
            mgr.set_direct_enabled(false).await;
        } else {
            mgr.hangup(&call_id).await.unwrap();
        }
        let result = tokio::time::timeout(Duration::from_secs(2), call)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err(), "Direct call cancelled");
        let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(2)).await;
        assert_eq!(states, ["ended"]);
        assert!(mgr.state.read().await.pending_direct.is_empty());
        assert_route_released(&mgr, local).await;
        assert!(seen.lock().unwrap().invites.is_empty());
    }
}

#[tokio::test]
async fn direct_ignores_foreign_responses_and_never_follows_redirects() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (redirect, seen) = start_pbx().await;
    let (mgr, mut rx) = manager_with(fast_timing());
    mgr.set_direct_enabled(true).await;
    let call_id = direct(&mgr, &format!("sip:alice@{}", peer.local_addr().unwrap()))
        .await
        .unwrap();
    let mut buf = [0u8; 8192];
    let (n, from) = tokio::time::timeout(Duration::from_secs(3), peer.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let invite = String::from_utf8_lossy(&buf[..n]).into_owned();
    let ringing = respond(&invite, 180, "Ringing", &[]);
    stranger.send_to(ringing.as_bytes(), from).await.unwrap();
    let foreign = ringing.replace(
        header(&invite, "Call-ID").unwrap(),
        "unrelated@domain.invalid",
    );
    peer.send_to(foreign.as_bytes(), from).await.unwrap();
    let moved = respond(
        &invite,
        302,
        "Moved",
        &[format!("Contact: <sip:bob@{redirect}>")],
    );
    peer.send_to(moved.as_bytes(), from).await.unwrap();
    let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(5)).await;
    assert_eq!(states, ["dialing", "ended"]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let (n, _) = peer.recv_from(&mut buf).await.unwrap();
            if buf[..n].starts_with(b"ACK ") {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_route_released(&mgr, from).await;
    assert!(seen.lock().unwrap().invites.is_empty());
}

#[tokio::test]
async fn direct_sips_rejects_a_plaintext_peer_without_downgrading() {
    use tokio::{io::AsyncReadExt, net::TcpListener};
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = peer.local_addr().unwrap();
    let (mgr, _) = manager_with(fast_timing());
    mgr.set_direct_enabled(true).await;
    let server = tokio::spawn(async move {
        let (mut socket, _) = peer.accept().await.unwrap();
        let mut header = [0u8; 3];
        socket.read_exact(&mut header).await.unwrap();
        assert_eq!(header[..2], [0x16, 0x03]); // TLS handshake, never a plaintext INVITE.
    });
    let result = direct(&mgr, &format!("sips:alice@{addr};transport=tcp")).await;
    assert!(result.is_err());
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    let s = mgr.state.read().await;
    assert!(s.pending_direct.is_empty() && s.direct_calls.is_empty());
}

#[tokio::test]
async fn direct_tcp_sends_to_explicit_port_and_ends_when_the_stream_closes() {
    use tokio::{io::AsyncReadExt, net::TcpListener};
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("sip:alice@{};transport=tcp", peer.local_addr().unwrap());
    let (mgr, mut rx) = manager_with(fast_timing());
    mgr.set_direct_enabled(true).await;
    let call_id = direct(&mgr, &uri).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        let (mut socket, _) = peer.accept().await.unwrap();
        let expected = format!("INVITE {uri} SIP/2.0\r\n");
        let mut line = vec![0; expected.len()];
        socket.read_exact(&mut line).await.unwrap();
        assert_eq!(line, expected.as_bytes());
    })
    .await
    .unwrap();
    let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(4)).await;
    assert_eq!(states, ["dialing", "ended"]);
    assert!(mgr.state.read().await.direct_calls.is_empty());
}
