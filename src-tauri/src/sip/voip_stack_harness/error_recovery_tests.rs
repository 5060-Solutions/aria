//! An account whose registration failed must come back by itself once the
//! server or the network does, without restarting the app.
//!
//! What these reproduce:
//!
//! - a reconnect (after a sleep, a network change, a dead transport) whose
//!   REGISTER a lone server answered with a 5xx left the account in Error,
//!   and nothing in the backend ever tried it again;
//! - a first attempt whose DNS lookup failed left the backend with no record
//!   of the account at all, so only the frontend's short retry loop (about
//!   37 s) could bring it back;
//! - retries after a rejected login must be much rarer than after a server
//!   error, so a PBX that bans addresses after failed logins is not tripped;
//! - an account the user disabled or unregistered is never touched.

use super::*;
use crate::sip::{RegistrationState, SipEvent};

/// Poll the account until it is in `want`, for up to `within`.
async fn wait_state(mgr: &SipManager, id: &str, want: RegistrationState, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let (state, _) = mgr.registration_state_for_account(Some(id)).await;
        if state == want {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many REGISTERs the PBX has seen, whatever it answered.
fn registers(seen: &Arc<Mutex<Seen>>) -> usize {
    seen.lock().unwrap().register_times.len()
}

/// Wait until the PBX has seen more than `count` REGISTERs; when the next
/// one arrived.
async fn next_register(
    seen: &Arc<Mutex<Seen>>,
    count: usize,
    within: Duration,
) -> Option<std::time::Instant> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if let Some(at) = seen.lock().unwrap().register_times.get(count) {
            return Some(*at);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Drop the transport the way a dead connection does, so the account
/// reconnects and sends a fresh (non-refresh) REGISTER.
async fn kill_transport(mgr: &SipManager, id: &str) {
    SipManager::handle_transport_death(mgr.state.clone(), mgr.event_tx.clone(), id.into(), true)
        .await;
}

/// The registration states the UI was told about so far, in order.
fn announced(rx: &mut tokio::sync::mpsc::UnboundedReceiver<SipEvent>) -> Vec<RegistrationState> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let SipEvent::RegistrationChanged(r) = e {
            out.push(r.state);
        }
    }
    out
}

/// The reported case. A lone server answers the reconnect's REGISTER with a
/// 500 (it is restarting, say). The account used to stay in Error until the
/// app was restarted; now it is tried again, shown as reconnecting while it
/// is, and registers once the server answers.
#[tokio::test]
async fn a_lone_servers_500_on_a_reconnect_is_retried_until_it_registers() {
    let opts = PbxOptions::default();
    let status = opts.register_status.clone();
    let (pbx, seen, _) = start_pbx_with_options(opts).await;
    let (mgr, mut rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");

    *status.lock().unwrap() = Some(500);
    kill_transport(&mgr, &cfg.id).await;
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Error,
            Duration::from_secs(3)
        )
        .await,
        "the reconnect's REGISTER is refused"
    );
    let failed = registers(&seen);
    let failed_at = std::time::Instant::now();
    announced(&mut rx);

    // The server is still refusing: the account is tried again, not left.
    let retry = next_register(&seen, failed, Duration::from_secs(3))
        .await
        .expect("an account in Error was never tried again");
    assert!(
        retry.duration_since(failed_at) < fast_timing().auth_retry,
        "a server error is retried sooner than a rejected login"
    );
    assert!(
        announced(&mut rx).contains(&RegistrationState::Reconnecting),
        "the chip says reconnecting while the account is retried"
    );

    *status.lock().unwrap() = None;
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Registered,
            Duration::from_secs(6)
        )
        .await,
        "registered once the server answers again"
    );
}

/// After a rejected login the next try waits longer than after a server
/// error, so a password changed on the PBX (or a typo) does not get this
/// address banned. It is still tried, so a password fixed on the server
/// brings the account back by itself.
#[tokio::test]
async fn a_rejected_login_is_retried_later_than_a_server_error() {
    let (pbx, seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, "wrong-password");
    let err = register(&mgr, cfg.clone()).await.unwrap_err();
    assert!(err.contains("Authentication failed"), "{err}");
    let failed = registers(&seen);
    let failed_at = std::time::Instant::now();

    // The password is put right on the account, as the PBX admin would by
    // resetting it to what the phone has.
    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .config
        .password = PASSWORD.into();

    let retry = next_register(&seen, failed, Duration::from_secs(5))
        .await
        .expect("an account whose login was rejected was never tried again");
    let waited = retry.duration_since(failed_at);
    assert!(
        waited >= fast_timing().auth_retry - Duration::from_millis(100),
        "a rejected login is retried after the auth backoff, not {waited:?}"
    );
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Registered,
            Duration::from_secs(3)
        )
        .await,
        "registered with the corrected password"
    );
}

/// The waits double per failure in a row and stop at the cap; a rejected
/// login starts higher and has a higher cap.
#[test]
fn the_retry_backoff_doubles_up_to_its_cap() {
    let t = crate::sip::Timing::default();
    let secs = |failures, auth| crate::sip::error_retry_delay(&t, failures, auth).as_secs();
    let server: Vec<u64> = (0..7).map(|n| secs(n, false)).collect();
    assert_eq!(server, [30, 60, 120, 240, 300, 300, 300]);
    let auth: Vec<u64> = (0..7).map(|n| secs(n, true)).collect();
    assert_eq!(auth, [120, 240, 480, 900, 900, 900, 900]);
    // No overflow however long the account keeps failing.
    assert_eq!(secs(u32::MAX, false), 300);
}

/// An account the user disabled is never retried, even in Error.
#[tokio::test]
async fn a_disabled_account_in_error_is_left_alone() {
    let opts = PbxOptions::default();
    let status = opts.register_status.clone();
    let (pbx, seen, _) = start_pbx_with_options(opts).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");

    *status.lock().unwrap() = Some(500);
    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .config
        .enabled = false;
    kill_transport(&mgr, &cfg.id).await;
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Error,
            Duration::from_secs(3)
        )
        .await
    );
    let failed = registers(&seen);
    *status.lock().unwrap() = None;

    assert!(
        next_register(&seen, failed, Duration::from_millis(2500))
            .await
            .is_none(),
        "a disabled account was registered again"
    );
    let (state, _) = mgr.registration_state_for_account(Some(&cfg.id)).await;
    assert_eq!(state, RegistrationState::Error);
}

/// An account the user unregistered stays unregistered.
#[tokio::test]
async fn an_unregistered_account_is_never_registered_again() {
    let (pbx, seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");
    mgr.unregister_account(Some(&cfg.id)).await.unwrap();
    let after = registers(&seen);

    assert!(
        next_register(&seen, after, Duration::from_millis(2500))
            .await
            .is_none(),
        "an unregistered account was registered again"
    );
    let (state, _) = mgr.registration_state_for_account(Some(&cfg.id)).await;
    assert_eq!(state, RegistrationState::Unregistered);
}

/// A resolver whose answers can be switched off, as DNS is right after a
/// wake or on a network that is not up yet.
struct FlakyDns {
    inner: crate::sip::srv::fake_dns::FakeDns,
    down: Arc<AtomicBool>,
}

impl crate::sip::srv::DnsResolver for FlakyDns {
    fn srv<'a>(
        &'a self,
        name: &'a str,
    ) -> crate::sip::srv::BoxFut<'a, Result<crate::sip::srv::SrvAnswer, String>> {
        if self.down.load(Ordering::SeqCst) {
            self.inner.asked.lock().unwrap().push(format!("SRV {name}"));
            return Box::pin(async move { Err(format!("SRV lookup for {name} timed out")) });
        }
        self.inner.srv(name)
    }
    fn ips<'a>(
        &'a self,
        host: &'a str,
    ) -> crate::sip::srv::BoxFut<'a, Result<crate::sip::srv::IpAnswer, String>> {
        if self.down.load(Ordering::SeqCst) {
            self.inner.asked.lock().unwrap().push(format!("A {host}"));
            return Box::pin(async move { Err(format!("DNS lookup timed out for {host}")) });
        }
        self.inner.ips(host)
    }
}

/// The user's setup: a domain with no DNS records of its own and an outbound
/// proxy found by SRV. DNS is down when the account is first registered
/// (launched at login, or just after a wake). The backend used to keep no
/// record of an account whose first lookup failed, so once the frontend's
/// short retry loop ran out nothing ever tried again. Now the account is
/// kept in Error and retried, and it registers once DNS answers. Every
/// lookup is for the proxy, never the domain.
#[tokio::test]
async fn an_account_whose_first_lookup_fails_registers_once_dns_is_back() {
    use crate::sip::srv::SrvRecord;
    let (pbx, _seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let mut inner = crate::sip::srv::fake_dns::FakeDns::default();
    inner.srv.insert(
        "_sip._udp.proxy.harness.lan".into(),
        vec![SrvRecord {
            priority: 10,
            weight: 50,
            port: pbx.port(),
            target: "node1.proxy.harness.lan".into(),
        }],
    );
    inner.ips.insert(
        "node1.proxy.harness.lan".into(),
        vec!["127.0.0.1".parse().unwrap()],
    );
    let down = Arc::new(AtomicBool::new(true));
    let dns = Arc::new(FlakyDns {
        inner,
        down: down.clone(),
    });
    let (mgr, _rx) = SipManager::new_with_dns(fast_timing(), dns.clone());
    use_local_stun(&mgr);
    mgr.start_background_tasks();

    let mut cfg = account(pbx, None, PASSWORD);
    cfg.domain = "lyonscomm.harness.lan".into();
    cfg.registrar = None;
    cfg.outbound_proxy = Some("proxy.harness.lan".into());
    cfg.port = 0;
    let err = mgr.register(cfg.clone()).await.unwrap_err();
    assert!(err.contains("proxy.harness.lan"), "{err}");

    let (state, _) = mgr.registration_state_for_account(Some(&cfg.id)).await;
    assert_eq!(
        state,
        RegistrationState::Error,
        "the backend keeps the account, in Error, so it can retry it"
    );

    down.store(false, Ordering::SeqCst);
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Registered,
            Duration::from_secs(6)
        )
        .await,
        "registered once DNS answers, without the frontend asking again"
    );
    let asked = dns.inner.asked.lock().unwrap().clone();
    assert!(
        asked.iter().all(|q| !q.contains("lyonscomm")),
        "the domain was looked up instead of the outbound proxy: {asked:?}"
    );
}

/// "Retry now" and "Re-register" do not wait for the backoff, and a
/// success clears it, so the next failure starts from the shortest wait.
#[tokio::test]
async fn a_retry_the_user_asks_for_runs_at_once_and_resets_the_backoff() {
    let (pbx, _seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, "wrong-password");
    register(&mgr, cfg.clone()).await.unwrap_err();
    // Some failed retries behind it already.
    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .error_retry
        .failures = 3;

    let mut fixed = cfg.clone();
    fixed.password = PASSWORD.into();
    let started = tokio::time::Instant::now();
    mgr.register_now(fixed).await.expect("retry accepted");
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            RegistrationState::Registered,
            Duration::from_secs(1)
        )
        .await,
        "the user's retry registers at once"
    );
    assert!(started.elapsed() < fast_timing().auth_retry);
    let retry = mgr.state.read().await.accounts[&cfg.id].error_retry;
    assert_eq!(retry, crate::sip::state::ErrorRetry::default());
}
