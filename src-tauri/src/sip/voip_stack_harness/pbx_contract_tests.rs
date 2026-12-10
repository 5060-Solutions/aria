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
