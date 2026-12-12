//! A Mac that sleeps, or an app left in the background for hours, must not
//! leave the account stuck on "Connecting…".
//!
//! What these reproduce:
//!
//! - the monotonic clock stops while the Mac sleeps, so on wake the refresh
//!   timer still thinks the binding is fresh when the registrar dropped it
//!   long ago, and the connection it holds may be dead;
//! - a reconnect whose REGISTER could not be sent (the network is not back
//!   yet) used to leave the account "registering" with nothing running that
//!   could ever finish it;
//! - a registration left "registering" with nothing in flight must be noticed
//!   and recovered;
//! - the state the frontend reads back must be the one the chip should show.

use super::*;

/// Poll the account until it is in `want`, for up to `within`.
async fn wait_state(
    mgr: &SipManager,
    id: &str,
    want: super::super::RegistrationState,
    within: Duration,
) -> bool {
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

/// The REGISTERs the PBX accepted so far.
fn accepted(seen: &Arc<Mutex<Seen>>) -> usize {
    seen.lock().unwrap().register_ok.len()
}

/// After a sleep the binding is re-established at once, on a new connection,
/// without waiting for the refresh timer (which slept too).
#[tokio::test]
async fn waking_from_sleep_registers_again_on_a_new_transport() {
    // 300 s granted: the refresh timer alone would not send anything for
    // another 150 s.
    let (pbx, seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");
    let before = accepted(&seen);
    let old_client = seen.lock().unwrap().client;

    // An hour passes on the wall clock and none on the monotonic one: the
    // Mac was asleep.
    mgr.state.write().await.wall_skew += Duration::from_secs(3600);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while accepted(&seen) == before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no REGISTER after waking: the account waits for a refresh timer that slept"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            super::super::RegistrationState::Registered,
            Duration::from_secs(3)
        )
        .await,
        "registered again after waking"
    );
    assert_ne!(
        seen.lock().unwrap().client,
        old_client,
        "the connection from before the sleep was replaced"
    );
}

/// A reconnect whose REGISTER cannot be sent (no route yet, just after a wake)
/// must keep reconnecting. It used to leave the account "registering" with the
/// reconnect loop gone, and the chip on "Connecting…" for good.
#[tokio::test]
async fn a_reconnect_whose_register_cannot_be_sent_keeps_trying() {
    let opts = PbxOptions {
        register_expires: 2,
        ..PbxOptions::default()
    };
    let drop_next = opts.drop_next_register.clone();
    let (pbx, _seen, _) = start_pbx_with_options(opts).await;
    // The watchdog's stranded-registration check off, so this proves the
    // reconnect loop itself keeps going rather than the watchdog rescuing it.
    let (mgr, _rx) = manager_with(super::super::Timing {
        stuck_slack: Duration::from_secs(3600),
        ..fast_timing()
    });
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");

    // The next reconnect goes to an IPv6 address from an IPv4 socket: the
    // socket opens, and the send fails, as it does while there is no route.
    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .config
        .registrar = Some("[::1]".into());
    drop_next.store(true, Ordering::SeqCst);
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            super::super::RegistrationState::Reconnecting,
            Duration::from_secs(4)
        )
        .await,
        "the lost refresh leads to reconnecting"
    );

    // Long enough for several reconnect attempts to fail at the send.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (state, _) = mgr.registration_state_for_account(Some(&cfg.id)).await;
    assert_eq!(
        state,
        super::super::RegistrationState::Reconnecting,
        "a REGISTER that could not be sent must not leave the account registering"
    );

    // The network comes back: the loop that kept trying gets through.
    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .config
        .registrar = Some(pbx.ip().to_string());
    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            super::super::RegistrationState::Registered,
            Duration::from_secs(6)
        )
        .await,
        "registered once the network is back"
    );
}

/// An account left "registering" with no REGISTER in flight (its deadline
/// lost, say) is noticed and reconnected rather than left there forever.
#[tokio::test]
async fn a_registration_with_nothing_in_flight_is_recovered() {
    let (pbx, seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");
    let before = accepted(&seen);

    mgr.state
        .write()
        .await
        .accounts
        .get_mut(&cfg.id)
        .unwrap()
        .registration
        .begin_re_registration();

    assert!(
        wait_state(
            &mgr,
            &cfg.id,
            super::super::RegistrationState::Registered,
            Duration::from_secs(4)
        )
        .await,
        "a stranded registration must be recovered"
    );
    assert!(accepted(&seen) > before, "by registering again");
}

/// The state the frontend reads back is what the chip should show: a refresh
/// in flight is still registered, not "Connecting…".
#[tokio::test]
async fn a_refresh_in_flight_reads_back_as_registered() {
    let (pbx, _seen, _) = start_pbx_with_options(PbxOptions::default()).await;
    let (mgr, _rx) = manager_with(fast_timing());
    let cfg = account(pbx, None, PASSWORD);
    register(&mgr, cfg.clone()).await.expect("registered");
    {
        let mut s = mgr.state.write().await;
        let a = s.accounts.get_mut(&cfg.id).unwrap();
        a.refreshing = true;
        a.registration.begin_re_registration();
    }
    let states = mgr.registration_states().await;
    let mine = states
        .iter()
        .find(|e| e.account_id == cfg.id)
        .expect("the account is reported");
    assert_eq!(mine.state, super::super::RegistrationState::Registered);
}
