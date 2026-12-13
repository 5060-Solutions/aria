//! The PBX's header contract on an incoming INVITE, end to end: the real
//! `SipManager` against the fake PBX over loopback.
//!
//! The harness has no TLS, so the tests that need the registrar to be believed
//! turn on `trust_plain_transport` (tests only); the others leave it off and
//! show that the same headers from a source that is not trusted do nothing.

use super::*;
use crate::sip::CallEvent;

const ORIGINATE_ID: &str = "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

/// An INVITE from the PBX with extra header lines (each ending in CRLF).
fn invite_with(pbx: SocketAddr, client: SocketAddr, call_id: &str, extra: &str) -> String {
    incoming_invite(pbx, client, call_id, "INVITE").replacen(
        "Content-Type:",
        &format!("{extra}Content-Type:"),
        1,
    )
}

fn marked(pbx: SocketAddr, client: SocketAddr, call_id: &str, to: &str) -> String {
    invite_with(
        pbx,
        client,
        call_id,
        &format!("X-Aria-Originate: {ORIGINATE_ID};to={to}\r\n"),
    )
}

async fn trust_plain_transport(mgr: &SipManager) {
    mgr.state.write().await.trust_plain_transport = true;
}

/// The next event in `state`, whole.
async fn next_event(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<super::super::SipEvent>,
    state: &str,
) -> CallEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("no {state} event within 5s"))
            .expect("event channel open");
        if let super::super::SipEvent::CallStateChanged(e) = event {
            if e.state == state {
                return e;
            }
        }
    }
}

/// An in-dialog REFER from the PBX for a call this client answered.
fn refer(pbx: SocketAddr, client: SocketAddr, ok: &str, cseq: u32, target: &str) -> String {
    format!(
        "REFER sip:{USER}@{client} SIP/2.0\r\n\
         Via: SIP/2.0/UDP {pbx};branch=z9hG4bKrefer{cseq}\r\n\
         From: {}\r\n\
         To: {}\r\n\
         Call-ID: {}\r\n\
         CSeq: {cseq} REFER\r\n\
         Contact: <sip:200@{pbx}>\r\n\
         Refer-To: <{target}>\r\n\
         Content-Length: 0\r\n\r\n",
        // The PBX is the remote side: its tag in From, ours in To.
        "<sip:200@harness.lan>;tag=caller1",
        header(ok, "To").unwrap_or_default(),
        header(ok, "Call-ID").unwrap_or_default(),
    )
}

/// The 200 OK this client sent for the INVITE with `call_id`.
async fn answered_200(seen: &Arc<Mutex<Seen>>) -> String {
    wait_for_seen(
        seen,
        Duration::from_secs(3),
        "no 200 OK to the INVITE",
        |s| s.responses.iter().any(|r| is_invite_200(r)),
    )
    .await;
    let found = seen
        .lock()
        .unwrap()
        .responses
        .iter()
        .find(|r| is_invite_200(r))
        .cloned();
    found.expect("a 200 OK")
}

fn is_invite_200(r: &str) -> bool {
    r.starts_with("SIP/2.0 200") && header(r, "CSeq").is_some_and(|c| c.ends_with("INVITE"))
}

fn reply_codes(seen: &Arc<Mutex<Seen>>, cseq_method: &str) -> Vec<String> {
    status_lines(seen, cseq_method)
}

#[tokio::test]
async fn the_registrars_caller_verification_is_reported() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "X-Aria-Caller-Verification: passed; attest=A; source=carrier\r\n";
    sock.send_to(invite_with(pbx, client, "cv-1@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result.as_deref(), Some("passed"));
    assert_eq!(e.caller_attest.as_deref(), Some("A"));
    assert_eq!(e.originate_id, None);
}

#[tokio::test]
async fn caller_verification_from_an_untrusted_source_is_ignored() {
    // No TLS from the registrar: the header is only what whoever sent it says.
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (_mgr, mut rx, client) = registered_client(pbx, &seen).await;

    let h = "X-Aria-Caller-Verification: passed; attest=A\r\n";
    sock.send_to(invite_with(pbx, client, "cv-2@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result, None);
    assert_eq!(e.caller_attest, None);
}

#[tokio::test]
async fn an_identity_passport_is_not_read() {
    // A PASSporT cannot be verified here; the server checks it and reports.
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "P-Attestation-Indicator: A\r\nIdentity: a.b.c;info=<x>\r\n";
    sock.send_to(invite_with(pbx, client, "cv-3@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result, None);
}

#[tokio::test]
async fn the_registrars_verstat_is_reported() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "P-Asserted-Identity: <sip:+13035550100@harness.lan;user=phone;verstat=TN-Validation-Passed>\r\n";
    sock.send_to(invite_with(pbx, client, "cv-5@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result.as_deref(), Some("passed"));
    assert_eq!(e.caller_attest, None);
}

#[tokio::test]
async fn verstat_on_from_is_reported_when_there_is_no_asserted_identity() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let invite = invite_with(pbx, client, "cv-6@pbx", "").replace(
        "From: <sip:200@harness.lan>;tag=caller1",
        "From: <sip:200@harness.lan;verstat=No-TN-Validation>;tag=caller1",
    );
    sock.send_to(invite.as_bytes(), client).await.unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result.as_deref(), Some("none"));
}

#[tokio::test]
async fn verstat_from_an_untrusted_source_is_ignored() {
    // No TLS from the registrar: the parameter is only what whoever sent it says.
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (_mgr, mut rx, client) = registered_client(pbx, &seen).await;

    let h = "P-Asserted-Identity: <tel:+13035550100;verstat=TN-Validation-Passed>\r\n";
    sock.send_to(invite_with(pbx, client, "cv-7@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result, None);
}

#[tokio::test]
async fn the_aria_header_wins_over_verstat() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "X-Aria-Caller-Verification: failed\r\n\
             P-Asserted-Identity: <tel:+13035550100;verstat=TN-Validation-Passed>\r\n";
    sock.send_to(invite_with(pbx, client, "cv-8@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result.as_deref(), Some("failed"));
}

#[tokio::test]
async fn an_internal_call_carries_no_verification() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    sock.send_to(
        incoming_invite(pbx, client, "cv-4@pbx", "INVITE").as_bytes(),
        client,
    )
    .await
    .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.caller_result, None);
}

#[tokio::test]
async fn a_marked_invite_from_the_registrar_is_an_originate() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    sock.send_to(
        marked(pbx, client, "og-1@pbx", "13035550100").as_bytes(),
        client,
    )
    .await
    .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.originate_id.as_deref(), Some(ORIGINATE_ID));
    assert_eq!(e.originate_to.as_deref(), Some("13035550100"));
}

#[tokio::test]
async fn a_marked_invite_from_anyone_else_is_an_ordinary_incoming_call() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (_mgr, mut rx, client) = registered_client(pbx, &seen).await;

    sock.send_to(
        marked(pbx, client, "og-2@pbx", "13035550100").as_bytes(),
        client,
    )
    .await
    .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.originate_id, None);
    assert_eq!(e.originate_to, None);
}

/// Answer a marked INVITE and return what is needed to REFER it.
async fn answered_originate(
    to: &str,
) -> (
    SipManager,
    Arc<Mutex<Seen>>,
    Arc<tokio::net::UdpSocket>,
    SocketAddr,
    SocketAddr,
    String,
) {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client_with(pbx, &seen, fast_timing()).await;
    trust_plain_transport(&mgr).await;
    sock.send_to(marked(pbx, client, "og-r@pbx", to).as_bytes(), client)
        .await
        .unwrap();
    let call_id = next_event(&mut rx, "incoming").await.call_id;
    mgr.answer(&call_id).await.expect("answered");
    let ok = answered_200(&seen).await;
    sock.send_to(ack_for_200(&ok, pbx, client).as_bytes(), client)
        .await
        .unwrap();
    (mgr, seen, sock, pbx, client, ok)
}

fn invites_to(seen: &Arc<Mutex<Seen>>, needle: &str) -> usize {
    seen.lock()
        .unwrap()
        .invites
        .iter()
        .filter(|i| i.lines().next().is_some_and(|l| l.contains(needle)))
        .count()
}

#[tokio::test]
async fn the_refer_to_the_marked_number_is_followed_once() {
    let (_mgr, seen, sock, pbx, client, ok) = answered_originate("13035550100").await;

    let r = refer(pbx, client, &ok, 2, "sip:+13035550100@harness.lan");
    sock.send_to(r.as_bytes(), client).await.unwrap();
    wait_for_seen(
        &seen,
        Duration::from_secs(3),
        "the REFER was not followed",
        |s| {
            s.invites.iter().any(|i| {
                i.lines()
                    .next()
                    .is_some_and(|l| l.starts_with("INVITE sip:+13035550100@"))
            })
        },
    )
    .await;
    assert!(reply_codes(&seen, "REFER")
        .iter()
        .any(|l| l.contains(" 202 ")));

    // A second REFER, even to the same number, is not part of the originate.
    let before = seen.lock().unwrap().invites.len();
    sock.send_to(
        refer(pbx, client, &ok, 3, "sip:+13035550100@harness.lan").as_bytes(),
        client,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(seen.lock().unwrap().invites.len(), before, "dialed again");
    assert!(reply_codes(&seen, "REFER")
        .iter()
        .any(|l| l.contains(" 403 ")));
}

#[tokio::test]
async fn a_refer_to_another_number_is_refused_and_nothing_is_dialed() {
    let (_mgr, seen, sock, pbx, client, ok) = answered_originate("13035550100").await;
    let invites_before = seen.lock().unwrap().invites.len();

    sock.send_to(
        refer(pbx, client, &ok, 2, "sip:+19005550123@harness.lan").as_bytes(),
        client,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;

    assert!(reply_codes(&seen, "REFER")
        .iter()
        .any(|l| l.contains(" 403 ")));
    assert_eq!(seen.lock().unwrap().invites.len(), invites_before);
    assert_eq!(invites_to(&seen, "9005550123"), 0);

    // The mark is still good for the number it named.
    sock.send_to(
        refer(pbx, client, &ok, 3, "sip:13035550100@harness.lan").as_bytes(),
        client,
    )
    .await
    .unwrap();
    wait_for_seen(
        &seen,
        Duration::from_secs(3),
        "the right REFER was not followed",
        |s| s.invites.len() > invites_before,
    )
    .await;
}

#[tokio::test]
async fn a_refer_to_the_right_number_at_another_host_is_refused() {
    let (_mgr, seen, sock, pbx, client, ok) = answered_originate("13035550100").await;
    let invites_before = seen.lock().unwrap().invites.len();

    sock.send_to(
        refer(pbx, client, &ok, 2, "sip:+13035550100@evil.test").as_bytes(),
        client,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;

    assert!(reply_codes(&seen, "REFER")
        .iter()
        .any(|l| l.contains(" 403 ")));
    assert_eq!(seen.lock().unwrap().invites.len(), invites_before);

    // The account's own domain still works: the mark was not used up.
    sock.send_to(
        refer(pbx, client, &ok, 3, "sip:+13035550100@harness.lan").as_bytes(),
        client,
    )
    .await
    .unwrap();
    wait_for_seen(
        &seen,
        Duration::from_secs(3),
        "the REFER to the domain was not followed",
        |s| s.invites.len() > invites_before,
    )
    .await;
}

#[tokio::test]
async fn a_refer_on_an_ordinary_call_is_still_followed() {
    // Click-to-call: an unmarked call's REFER goes through as before.
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client_with(pbx, &seen, fast_timing()).await;
    sock.send_to(
        incoming_invite(pbx, client, "og-plain@pbx", "INVITE").as_bytes(),
        client,
    )
    .await
    .unwrap();
    let call_id = next_event(&mut rx, "incoming").await.call_id;
    mgr.answer(&call_id).await.expect("answered");
    let ok = answered_200(&seen).await;
    sock.send_to(ack_for_200(&ok, pbx, client).as_bytes(), client)
        .await
        .unwrap();

    sock.send_to(
        refer(pbx, client, &ok, 2, "sip:1002@harness.lan").as_bytes(),
        client,
    )
    .await
    .unwrap();
    wait_for_seen(
        &seen,
        Duration::from_secs(3),
        "the REFER was not followed",
        |s| {
            s.invites.iter().any(|i| {
                i.lines()
                    .next()
                    .is_some_and(|l| l.starts_with("INVITE sip:1002@"))
            })
        },
    )
    .await;
}

const PULL_ID: &str = "9b2e4f10-7c1d-4e8a-b3f5-0a1b2c3d4e5f";
const PULL_CALL: &str = "4a5b6c7d-8e9f-4a0b-9c1d-2e3f4a5b6c7d";

/// "Move here" by pull: the INVITE goes to `*11` and names the call in
/// `X-Aria-Pull`, and the authenticated INVITE after the PBX's 407 names it
/// again (it is rebuilt, and the PBX reads the header on the one it accepts).
#[tokio::test]
async fn a_pull_names_its_call_on_the_first_invite_and_on_the_authenticated_one() {
    let (pbx, seen) = start_pbx_with(InviteReply::ChallengeThenAnswer).await;
    let (mgr, mut rx) = manager();
    register(&mgr, account(pbx, None, PASSWORD))
        .await
        .expect("registered");
    let call_id = mgr
        .pull_call(None, PULL_CALL, PULL_ID)
        .await
        .unwrap_or_else(|e| panic!("pull placed: {e}"));
    assert_eq!(call_id, PULL_CALL);
    let states = call_states_until(&mut rx, &call_id, "connected", Duration::from_secs(5)).await;
    assert!(
        states.contains(&"connected".to_owned()),
        "never connected: {states:?}"
    );
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.invites.len(), 2, "one INVITE, one authenticated retry");
        for invite in &s.invites {
            assert!(
                invite.starts_with("INVITE sip:*11@harness.lan SIP/2.0\r\n"),
                "not to *11: {invite}"
            );
            assert_eq!(header(invite, "X-Aria-Pull"), Some(PULL_ID), "{invite}");
        }
        assert!(header(&s.invites[1], "Proxy-Authorization").is_some());
    }
    mgr.hangup(&call_id).await.expect("hung up");
}

/// A refused pull ends the call with the PBX's status on the event, so the
/// app can fall back (404) or retry (491).
#[tokio::test]
async fn a_refused_pull_reports_the_status_on_the_ended_event() {
    for code in [404, 491, 488, 403, 400, 486] {
        let (pbx, seen) = start_pbx_with(InviteReply::Refuse(code)).await;
        let (mgr, mut rx) = manager();
        register(&mgr, account(pbx, None, PASSWORD))
            .await
            .expect("registered");
        let call_id = mgr
            .pull_call(None, PULL_CALL, PULL_ID)
            .await
            .expect("pull placed");
        let ended = next_event(&mut rx, "ended").await;
        assert_eq!(ended.call_id, call_id);
        assert_eq!(ended.sip_status, Some(code));
        assert_eq!(seen.lock().unwrap().invites.len(), 1);
    }
}

/// An id that could carry anything but a call id is refused before any
/// INVITE is built.
#[tokio::test]
async fn a_malformed_pull_id_is_refused_and_nothing_is_sent() {
    let (pbx, seen) = start_pbx_with(InviteReply::Busy).await;
    let (mgr, _rx) = manager();
    register(&mgr, account(pbx, None, PASSWORD))
        .await
        .expect("registered");
    for bad in ["", "abc\r\nX-Evil: 1", "abc def", "abc;x=1"] {
        assert!(
            mgr.pull_call(None, PULL_CALL, bad).await.is_err(),
            "{bad:?} was accepted"
        );
    }
    assert!(mgr.pull_call(None, "not-a-uuid", PULL_ID).await.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(seen.lock().unwrap().invites.is_empty());
}

/// The PBX's BYE after moving the call to another device carries
/// `X-Aria-Ended: moved`, and `no_media` for a call moved here whose audio
/// never connected; the ended event says so.
#[tokio::test]
async fn a_bye_for_a_moved_call_ends_it_with_reason_moved() {
    for (extra, reason) in [
        ("X-Aria-Ended: moved\r\n", Some("moved")),
        ("x-aria-ended:  Moved \r\n", Some("moved")),
        ("X-Aria-Ended: no_media\r\n", Some("no_media")),
        ("", None),
    ] {
        let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
        let (mgr, mut rx, client) = registered_client_with(pbx, &seen, fast_timing()).await;
        sock.send_to(
            incoming_invite(pbx, client, "mv-1@pbx", "INVITE").as_bytes(),
            client,
        )
        .await
        .unwrap();
        let call_id = next_event(&mut rx, "incoming").await.call_id;
        mgr.answer(&call_id).await.expect("answered");
        let ok = answered_200(&seen).await;
        sock.send_to(ack_for_200(&ok, pbx, client).as_bytes(), client)
            .await
            .unwrap();
        let bye = format!(
            "BYE sip:{USER}@{client} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {pbx};branch=z9hG4bKbyemv\r\n\
             From: {}\r\n\
             To: {}\r\n\
             Call-ID: {}\r\n\
             CSeq: 2 BYE\r\n\
             {extra}\
             Content-Length: 0\r\n\r\n",
            header(&ok, "From").unwrap_or_default(),
            header(&ok, "To").unwrap_or_default(),
            header(&ok, "Call-ID").unwrap_or_default(),
        );
        sock.send_to(bye.as_bytes(), client).await.unwrap();
        let ended = next_event(&mut rx, "ended").await;
        assert_eq!(ended.call_id, call_id);
        assert_eq!(ended.reason.as_deref(), reason, "{extra:?}");
    }
}

#[tokio::test]
async fn a_call_coming_back_after_a_failed_move_is_marked() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "x-aria-returning: Move\r\n";
    sock.send_to(invite_with(pbx, client, "ret-1@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.returning, Some(true));
    // It rings as an ordinary incoming call from the far party.
    assert_eq!(e.direction, "inbound");
    assert_eq!(e.originate_id, None);
    assert_eq!(e.move_id, None);
}

#[tokio::test]
async fn an_ordinary_call_is_not_marked_returning() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    sock.send_to(invite_with(pbx, client, "ret-2@pbx", "").as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.returning, None);
}

#[tokio::test]
async fn returning_from_an_untrusted_source_is_ignored() {
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (_mgr, mut rx, client) = registered_client(pbx, &seen).await;

    let h = "X-Aria-Returning: move\r\n";
    sock.send_to(invite_with(pbx, client, "ret-3@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let e = next_event(&mut rx, "incoming").await;
    assert_eq!(e.returning, None);
}

#[tokio::test]
async fn each_returning_invite_for_the_same_caller_rings() {
    // An emergency call is rung back every 30 s until answered: each INVITE
    // is a new call and must ring, none dropped as a repeat.
    let (pbx, seen, sock) = start_pbx_with_socket(InviteReply::Busy).await;
    let (mgr, mut rx, client) = registered_client(pbx, &seen).await;
    trust_plain_transport(&mgr).await;

    let h = "X-Aria-Returning: move\r\n";
    sock.send_to(invite_with(pbx, client, "ret-4a@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let first = next_event(&mut rx, "incoming").await;
    sock.send_to(invite_with(pbx, client, "ret-4b@pbx", h).as_bytes(), client)
        .await
        .unwrap();
    let second = next_event(&mut rx, "incoming").await;
    assert_eq!(first.returning, Some(true));
    assert_eq!(second.returning, Some(true));
    assert_ne!(first.call_id, second.call_id);
    assert_eq!(first.remote_uri, second.remote_uri);
}
