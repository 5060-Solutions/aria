//! Issue #150: Aria against a registrar/proxy that authenticates like Telnyx.
//!
//! The fake server here does what Telnyx does with digest auth:
//!
//! - every 401/407 challenge carries a non-empty `opaque` tied to its nonce,
//!   with `qop="auth"` and `algorithm=MD5`;
//! - an Authorization/Proxy-Authorization that leaves out the opaque, or
//!   changes it, gets a fresh challenge, as does a wrong digest;
//! - a nonce expires, and a request with correct credentials but an expired
//!   nonce gets a challenge with `stale=true` and a new nonce and opaque
//!   (RFC 7616 §3.3).
//!
//! REGISTER is challenged with 401, INVITE with 407. The digest is checked
//! with an independent MD5, not the client's.

use super::*;
use std::collections::HashMap;
use std::time::Instant;

const TELNYX_REALM: &str = "sip.telnyx.com";

/// What the fake Telnyx saw.
#[derive(Default)]
struct TelnyxSeen {
    /// Authenticated requests it accepted: method, nonce, opaque.
    accepted: Vec<(String, String, String)>,
    /// Authenticated requests it turned away with a fresh challenge, and why.
    rejected: Vec<(String, String)>,
    /// `stale=true` challenges it sent: method, new nonce, new opaque.
    stale_sent: Vec<(String, String, String)>,
    /// Every INVITE, in order.
    invites: Vec<String>,
}

/// How the fake Telnyx behaves beyond its defaults.
#[derive(Clone)]
struct TelnyxOptions {
    /// Expires granted to a REGISTER.
    register_expires: u32,
    /// How long a nonce stays valid.
    nonce_ttl: Duration,
    /// For each entry, the next correct authenticated request of that method
    /// is answered as if its nonce had just expired: `stale=true`.
    stale_once: Arc<Mutex<Vec<&'static str>>>,
    /// For each entry, the next correct authenticated request of that method
    /// gets a plain (not stale) fresh challenge, as a credential rejection.
    refuse_once: Arc<Mutex<Vec<&'static str>>>,
}

impl Default for TelnyxOptions {
    fn default() -> Self {
        Self {
            register_expires: 300,
            nonce_ttl: Duration::from_secs(30),
            stale_once: Arc::default(),
            refuse_once: Arc::default(),
        }
    }
}

/// Take one `method` entry from `queue`, if there is one.
fn take(queue: &Mutex<Vec<&'static str>>, method: &str) -> bool {
    let mut q = queue.lock().unwrap();
    match q.iter().position(|m| *m == method) {
        Some(i) => {
            q.remove(i);
            true
        }
        None => false,
    }
}

/// Why an Authorization header is refused, or `None` when it is correct for
/// `method` against a known nonce and its opaque.
fn verify(auth: &str, method: &str, nonces: &HashMap<String, (String, Instant)>) -> Option<String> {
    let nonce = param(auth, "nonce").unwrap_or_default();
    let Some((opaque, _)) = nonces.get(&nonce) else {
        return Some(format!("unknown nonce {nonce:?}"));
    };
    match param(auth, "opaque") {
        None => return Some("no opaque".into()),
        Some(o) if &o != opaque => return Some(format!("opaque changed: {o:?} != {opaque:?}")),
        Some(_) => {}
    }
    if param(auth, "qop").as_deref() != Some("auth") {
        return Some("qop is not auth".into());
    }
    if param(auth, "algorithm").is_some_and(|a| !a.eq_ignore_ascii_case("MD5")) {
        return Some("algorithm is not MD5".into());
    }
    let (Some(nc), Some(cnonce)) = (param(auth, "nc"), param(auth, "cnonce")) else {
        return Some("no nc/cnonce".into());
    };
    let ha1 = md5_hex(&format!("{USER}:{TELNYX_REALM}:{PASSWORD}"));
    let ha2 = md5_hex(&format!(
        "{method}:{}",
        param(auth, "uri").unwrap_or_default()
    ));
    let expected = md5_hex(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"));
    if param(auth, "username").as_deref() != Some(USER)
        || param(auth, "response").as_deref() != Some(expected.as_str())
    {
        return Some("wrong digest".into());
    }
    None
}

async fn start_telnyx(opts: TelnyxOptions) -> (SocketAddr, Arc<Mutex<TelnyxSeen>>) {
    let _ = env_logger::builder().is_test(true).try_init();
    let sock = Arc::new(
        UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("bind fake Telnyx"),
    );
    let addr = sock.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(TelnyxSeen::default()));
    let rec = seen.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        let mut nonces: HashMap<String, (String, Instant)> = HashMap::new();
        let mut n = 0u32;
        loop {
            let Ok((len, from)) = sock.recv_from(&mut buf).await else {
                return;
            };
            let msg = String::from_utf8_lossy(&buf[..len]).into_owned();
            let method = msg.split_whitespace().next().unwrap_or("").to_owned();
            let (challenge_code, challenge_reason, challenge_hdr, auth_hdr) = match method.as_str()
            {
                "REGISTER" => (401, "Unauthorized", "WWW-Authenticate", "Authorization"),
                "INVITE" => (
                    407,
                    "Proxy Authentication Required",
                    "Proxy-Authenticate",
                    "Proxy-Authorization",
                ),
                // Responses and ACKs need no answer.
                "SIP/2.0" | "ACK" => continue,
                "SUBSCRIBE" => {
                    let ok = respond(&msg, 200, "OK", &["Expires: 300".into()]);
                    let _ = sock.send_to(ok.as_bytes(), from).await;
                    continue;
                }
                _ => {
                    let ok = respond(&msg, 200, "OK", &[]);
                    let _ = sock.send_to(ok.as_bytes(), from).await;
                    continue;
                }
            };
            if method == "INVITE" {
                rec.lock().unwrap().invites.push(msg.clone());
            }

            let kind = (challenge_code, challenge_reason, challenge_hdr);
            let reply = match header(&msg, auth_hdr) {
                None => challenge(&msg, &mut nonces, &mut n, kind, false).2,
                Some(auth) => {
                    let nonce = param(auth, "nonce").unwrap_or_default();
                    let opaque = param(auth, "opaque").unwrap_or_default();
                    let refusal = verify(auth, &method, &nonces);
                    let expired = nonces
                        .get(&nonce)
                        .is_some_and(|(_, issued)| issued.elapsed() > opts.nonce_ttl);
                    if let Some(why) = refusal {
                        rec.lock().unwrap().rejected.push((method.clone(), why));
                        challenge(&msg, &mut nonces, &mut n, kind, false).2
                    } else if take(&opts.refuse_once, &method) {
                        rec.lock()
                            .unwrap()
                            .rejected
                            .push((method.clone(), "refused by the test".into()));
                        challenge(&msg, &mut nonces, &mut n, kind, false).2
                    } else if expired || take(&opts.stale_once, &method) {
                        let (nonce, opaque, reply) =
                            challenge(&msg, &mut nonces, &mut n, kind, true);
                        rec.lock()
                            .unwrap()
                            .stale_sent
                            .push((method.clone(), nonce, opaque));
                        reply
                    } else {
                        rec.lock()
                            .unwrap()
                            .accepted
                            .push((method.clone(), nonce, opaque));
                        if method == "REGISTER" {
                            let contact = header(&msg, "Contact").unwrap_or_default().to_owned();
                            let expires = if header(&msg, "Expires") == Some("0") {
                                0
                            } else {
                                opts.register_expires
                            };
                            respond(
                                &msg,
                                200,
                                "OK",
                                &[
                                    format!("Contact: {contact};expires={expires}"),
                                    format!("Expires: {expires}"),
                                ],
                            )
                        } else {
                            let _ = sock
                                .send_to(respond(&msg, 100, "Trying", &[]).as_bytes(), from)
                                .await;
                            // No SDP in the answer, so no audio device is opened.
                            respond(&msg, 200, "OK", &[format!("Contact: <sip:11@{addr}>")])
                        }
                    }
                }
            };
            let _ = sock.send_to(reply.as_bytes(), from).await;
        }
    });
    (addr, seen)
}

/// A fresh challenge to `req` with a new nonce and its own opaque,
/// base64-looking as Telnyx's are: the nonce, the opaque and the response.
fn challenge(
    req: &str,
    nonces: &mut HashMap<String, (String, Instant)>,
    n: &mut u32,
    (code, reason, header_name): (u16, &str, &str),
    stale: bool,
) -> (String, String, String) {
    *n += 1;
    let nonce = format!("tx{n}-{:08x}", rand::random::<u32>());
    let opaque = format!("op/{n}+{:08x}==", rand::random::<u32>());
    nonces.insert(nonce.clone(), (opaque.clone(), Instant::now()));
    let stale_param = if stale { ", stale=true" } else { "" };
    let reply = respond(
        req,
        code,
        reason,
        &[format!(
            "{header_name}: Digest realm=\"{TELNYX_REALM}\", nonce=\"{nonce}\", \
         opaque=\"{opaque}\", algorithm=MD5, qop=\"auth\"{stale_param}"
        )],
    );
    (nonce, opaque, reply)
}

fn accepted_of(seen: &Mutex<TelnyxSeen>, method: &str) -> Vec<(String, String)> {
    seen.lock()
        .unwrap()
        .accepted
        .iter()
        .filter(|(m, _, _)| m == method)
        .map(|(_, n, o)| (n.clone(), o.clone()))
        .collect()
}

/// REGISTER, then a refresh whose answer is met with `stale=true`: both must
/// return the opaque and register. Before the fix every authenticated REGISTER
/// lacked the opaque, and registration failed after the retries ran out.
#[tokio::test]
async fn telnyx_registers_and_refreshes_through_a_stale_nonce() {
    let opts = TelnyxOptions {
        register_expires: 2,
        ..TelnyxOptions::default()
    };
    let stale_once = opts.stale_once.clone();
    let (server, seen) = start_telnyx(opts).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(server, None, PASSWORD);
    let id = cfg.id.clone();
    let result = register(&mgr, cfg).await;
    assert!(
        result.is_ok(),
        "did not register: {result:?}; rejected {:?}",
        seen.lock().unwrap().rejected
    );

    // The next refresh's answer finds its nonce expired.
    stale_once.lock().unwrap().push("REGISTER");
    for _ in 0..40 {
        if accepted_of(&seen, "REGISTER").len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let (stale_nonce, stale_opaque) = {
        let s = seen.lock().unwrap();
        assert!(s.rejected.is_empty(), "rejected: {:?}", s.rejected);
        let (_, nonce, opaque) = s
            .stale_sent
            .iter()
            .find(|(m, _, _)| m == "REGISTER")
            .cloned()
            .expect("a refresh met a stale nonce");
        (nonce, opaque)
    };
    let accepted = accepted_of(&seen, "REGISTER");
    assert!(
        accepted.len() >= 3,
        "only {} REGISTERs accepted",
        accepted.len()
    );
    assert!(
        accepted.contains(&(stale_nonce, stale_opaque)),
        "the stale retry must carry the new nonce and its opaque: {accepted:?}"
    );
    let (state, err) = mgr.registration_state_for_account(Some(&id)).await;
    assert!(
        matches!(
            state,
            super::super::RegistrationState::Registered
                | super::super::RegistrationState::Registering
        ),
        "registration fell over after the stale refresh: {state:?} {err:?}"
    );
}

/// The reported failure: an outbound call whose authenticated INVITE meets a
/// 407 with `stale=true`. The client must retry with the new nonce and the
/// same opaque the stale challenge carried, and the call must connect. It used
/// to end at once with "Auth loop prevented".
#[tokio::test]
async fn telnyx_invite_retries_a_stale_nonce_with_its_opaque() {
    let opts = TelnyxOptions::default();
    let stale_once = opts.stale_once.clone();
    let (server, seen) = start_telnyx(opts).await;
    let (mgr, mut rx) = manager();
    register(&mgr, account(server, None, PASSWORD))
        .await
        .expect("registered");

    stale_once.lock().unwrap().push("INVITE");
    let call_id = mgr
        .make_call("sip:11@harness.lan")
        .await
        .unwrap_or_else(|e| panic!("call placed: {e}"));
    let states = call_states_until(&mut rx, &call_id, "connected", Duration::from_secs(5)).await;
    assert!(
        states.contains(&"connected".to_owned()),
        "never connected: {states:?}; rejected {:?}",
        seen.lock().unwrap().rejected
    );

    {
        let s = seen.lock().unwrap();
        assert!(s.rejected.is_empty(), "rejected: {:?}", s.rejected);
        assert_eq!(
            s.invites.len(),
            3,
            "INVITE, authenticated INVITE, stale retry"
        );
        let (_, nonce, opaque) = s
            .stale_sent
            .iter()
            .find(|(m, _, _)| m == "INVITE")
            .cloned()
            .expect("the INVITE met a stale nonce");
        let retry = header(&s.invites[2], "Proxy-Authorization").expect("retry is authenticated");
        assert_eq!(param(retry, "nonce"), Some(nonce));
        assert_eq!(param(retry, "opaque"), Some(opaque));
        assert_eq!(header(&s.invites[2], "CSeq"), Some("3 INVITE"));
    }
    mgr.hangup(&call_id).await.expect("hung up");
}

/// A second challenge that is not stale means the credentials were refused:
/// the call still ends rather than looping.
#[tokio::test]
async fn telnyx_a_second_challenge_that_is_not_stale_still_ends_the_call() {
    let opts = TelnyxOptions::default();
    let refuse_once = opts.refuse_once.clone();
    let (server, seen) = start_telnyx(opts).await;
    let (mgr, mut rx) = manager();
    register(&mgr, account(server, None, PASSWORD))
        .await
        .expect("registered");

    refuse_once.lock().unwrap().push("INVITE");
    let call_id = mgr
        .make_call("sip:11@harness.lan")
        .await
        .unwrap_or_else(|e| panic!("call placed: {e}"));
    let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(5)).await;
    assert!(
        states.contains(&"ended".to_owned()),
        "a refused INVITE did not end the call: {states:?}"
    );
    assert_eq!(seen.lock().unwrap().invites.len(), 2, "no third INVITE");
}

/// Stale retries are bounded: a server that answers every authenticated
/// INVITE with `stale=true` gets two retries, then the call ends.
#[tokio::test]
async fn telnyx_stale_retries_are_bounded() {
    let opts = TelnyxOptions::default();
    let stale_once = opts.stale_once.clone();
    let (server, seen) = start_telnyx(opts).await;
    let (mgr, mut rx) = manager();
    register(&mgr, account(server, None, PASSWORD))
        .await
        .expect("registered");

    stale_once.lock().unwrap().extend(["INVITE"; 10]);
    let call_id = mgr
        .make_call("sip:11@harness.lan")
        .await
        .unwrap_or_else(|e| panic!("call placed: {e}"));
    let states = call_states_until(&mut rx, &call_id, "ended", Duration::from_secs(5)).await;
    assert!(
        states.contains(&"ended".to_owned()),
        "endless stale challenges did not end the call: {states:?}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        seen.lock().unwrap().invites.len(),
        4,
        "the INVITE, its authenticated retry, and two stale retries"
    );
}

/// Two stale nonces in a row on the first REGISTER (a slow link, or a nonce
/// lifetime shorter than the round trip) still register: stale challenges
/// are not failed attempts. They used to use up both attempts and fail the
/// registration as a wrong password.
#[tokio::test]
async fn telnyx_register_survives_two_stale_nonces_in_a_row() {
    let opts = TelnyxOptions::default();
    opts.stale_once
        .lock()
        .unwrap()
        .extend(["REGISTER", "REGISTER"]);
    let (server, seen) = start_telnyx(opts).await;
    let (mgr, _rx) = manager();
    let result = register(&mgr, account(server, None, PASSWORD)).await;
    let s = seen.lock().unwrap();
    assert!(
        result.is_ok(),
        "did not register: {result:?}; stale sent {}",
        s.stale_sent.len()
    );
    assert_eq!(s.stale_sent.len(), 2);
    assert!(s.rejected.is_empty(), "rejected: {:?}", s.rejected);
}
