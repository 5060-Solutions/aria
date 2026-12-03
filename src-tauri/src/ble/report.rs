//! Sending the proximity report from this process (docs/ble-proximity.md,
//! "Reporting a sighting").
//!
//! The contract wants a report at least every 60 seconds whatever the window is
//! doing. A timer in the webview is throttled or suspended when the window is
//! hidden, minimized or in the tray, so the timer lives here, in a tokio task
//! of the backend, and the webview only registers which account to report for.
//!
//! [`Planner`] decides what each tick does and takes the time as an argument,
//! so tests run it with a fake clock and a fake [`Reporter`]; [`run`] is the
//! small loop that drives it.

use super::{BleState, Caller, Seen};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the loop looks at what was heard. Longer than the PBX's gap of 10
/// seconds between reports that carry tokens, and well inside 30 seconds, so a
/// token still being heard is reported every 12 seconds.
pub const REPORT_TICK: Duration = Duration::from_secs(12);

/// With nothing heard, the network part alone goes this often: the contract's
/// "at least every 60 seconds".
pub const NETWORK_EVERY: Duration = Duration::from_secs(60);

/// What the PBX made of a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportOutcome {
    /// It took the report (or there was nothing to send).
    Sent,
    /// 403: the person turned Bluetooth proximity off.
    OptedOut,
    /// A network failure, a 429, anything else. Try again next tick.
    Failed,
}

/// Sends one proximity report for the account the app registered: the network
/// hash (when there is one) and `seen`, as `POST .../proximity`.
pub trait Reporter: Send + Sync {
    fn report(&self, seen: Vec<Seen>) -> Pin<Box<dyn Future<Output = ReportOutcome> + Send + '_>>;
}

/// What one tick did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// Nothing was due.
    Idle,
    Sent,
    Failed,
    OptedOut,
}

/// When a report is due.
#[derive(Debug, Default)]
pub struct Planner {
    last_sent: Option<Instant>,
}

impl Planner {
    /// Look at `state` at `now` and report if something is due: tokens heard
    /// (and the 10 second gap is over), or 60 seconds since the last report.
    /// The gap is used up only when the PBX took the report.
    pub async fn tick(&mut self, now: Instant, state: &BleState, reporter: &dyn Reporter) -> Tick {
        let seen = state.sightings_at(now);
        let network_due = self
            .last_sent
            .is_none_or(|t| now.saturating_duration_since(t) >= NETWORK_EVERY);
        if seen.is_empty() && !network_due {
            return Tick::Idle;
        }
        let carried = !seen.is_empty();
        match reporter.report(seen).await {
            ReportOutcome::Sent => {
                if carried {
                    state.mark_reported_at(now);
                }
                self.last_sent = Some(now);
                Tick::Sent
            }
            ReportOutcome::OptedOut => Tick::OptedOut,
            ReportOutcome::Failed => Tick::Failed,
        }
    }
}

/// Report on a timer until aborted or until the PBX says the person opted out.
pub(super) async fn run(
    state: Arc<BleState>,
    reporter: Arc<dyn Reporter>,
    clock: fn() -> Instant,
    period: Duration,
) {
    let mut planner = Planner::default();
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if planner.tick(clock(), &state, reporter.as_ref()).await == Tick::OptedOut {
            state.opted_out(Caller::Reports).await;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::token::{Token, SERVICE_UUID};
    use crate::ble::{Advertisement, BleError, NoAdvertiser, OnAdvertisement, OnProblem, Scanner};
    use std::sync::Mutex;

    struct Listen(Mutex<Option<OnAdvertisement>>);

    impl Scanner for Arc<Listen> {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, on_advertisement: OnAdvertisement, _: OnProblem) -> Result<(), BleError> {
            *self.0.lock().unwrap() = Some(on_advertisement);
            Ok(())
        }
        fn stop(&self) {}
    }

    /// Answers with each outcome in turn (the last one repeats) and keeps what it was given.
    struct Fake {
        outcomes: Mutex<Vec<ReportOutcome>>,
        sent: Mutex<Vec<usize>>,
    }

    impl Fake {
        fn new(outcomes: Vec<ReportOutcome>) -> Self {
            Self {
                outcomes: Mutex::new(outcomes),
                sent: Mutex::new(Vec::new()),
            }
        }
        fn sent(&self) -> Vec<usize> {
            self.sent.lock().unwrap().clone()
        }
    }

    impl Reporter for Fake {
        fn report(
            &self,
            seen: Vec<Seen>,
        ) -> Pin<Box<dyn Future<Output = ReportOutcome> + Send + '_>> {
            self.sent.lock().unwrap().push(seen.len());
            let mut o = self.outcomes.lock().unwrap();
            let r = if o.len() > 1 { o.remove(0) } else { o[0] };
            Box::pin(async move { r })
        }
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn hearing() -> (Arc<BleState>, Arc<Listen>) {
        let listen = Arc::new(Listen(Mutex::new(None)));
        let state = Arc::new(BleState::new(
            Box::new(Arc::clone(&listen)),
            Box::new(NoAdvertiser),
        ));
        state.set_scanning(true).unwrap();
        (state, listen)
    }

    fn hear(listen: &Listen, b: u8) {
        let token = Token::from_bytes([b; 12]);
        let ad = Advertisement {
            service_data: vec![(SERVICE_UUID, token.payload().to_vec())],
            ..Default::default()
        };
        (listen.0.lock().unwrap().as_ref().unwrap())(ad);
    }

    #[tokio::test]
    async fn a_token_still_heard_is_reported_every_tick_that_is_ten_seconds_on() {
        let (state, listen) = hearing();
        hear(&listen, 1);
        let reporter = Fake::new(vec![ReportOutcome::Sent]);
        let mut plan = Planner::default();
        let t0 = Instant::now();
        assert_eq!(plan.tick(t0, &state, &reporter).await, Tick::Sent);
        assert_eq!(
            plan.tick(t0 + secs(5), &state, &reporter).await,
            Tick::Idle,
            "inside the PBX's gap"
        );
        assert_eq!(
            plan.tick(t0 + REPORT_TICK, &state, &reporter).await,
            Tick::Sent
        );
        assert_eq!(reporter.sent(), vec![1, 1]);
    }

    #[tokio::test]
    async fn the_gap_is_used_up_only_by_a_report_the_pbx_took() {
        let (state, listen) = hearing();
        hear(&listen, 1);
        let reporter = Fake::new(vec![ReportOutcome::Failed, ReportOutcome::Sent]);
        let mut plan = Planner::default();
        let t0 = Instant::now();
        assert_eq!(plan.tick(t0, &state, &reporter).await, Tick::Failed);
        // The failed post did not count: the same token is offered a moment later.
        assert_eq!(plan.tick(t0 + secs(1), &state, &reporter).await, Tick::Sent);
        assert_eq!(reporter.sent(), vec![1, 1]);
    }

    #[tokio::test]
    async fn with_nothing_heard_the_network_goes_alone_every_minute() {
        let (state, _listen) = hearing();
        let reporter = Fake::new(vec![ReportOutcome::Sent]);
        let mut plan = Planner::default();
        let t0 = Instant::now();
        assert_eq!(
            plan.tick(t0, &state, &reporter).await,
            Tick::Sent,
            "the first report goes at once"
        );
        assert_eq!(
            plan.tick(t0 + REPORT_TICK, &state, &reporter).await,
            Tick::Idle
        );
        assert_eq!(
            plan.tick(t0 + secs(59), &state, &reporter).await,
            Tick::Idle
        );
        assert_eq!(
            plan.tick(t0 + secs(60), &state, &reporter).await,
            Tick::Sent
        );
        assert_eq!(
            reporter.sent(),
            vec![0, 0],
            "no tokens, so the report is the network part alone"
        );
    }

    #[tokio::test]
    async fn a_failed_network_report_is_tried_again_next_tick() {
        let (state, _listen) = hearing();
        let reporter = Fake::new(vec![ReportOutcome::Failed, ReportOutcome::Sent]);
        let mut plan = Planner::default();
        let t0 = Instant::now();
        assert_eq!(plan.tick(t0, &state, &reporter).await, Tick::Failed);
        assert_eq!(
            plan.tick(t0 + REPORT_TICK, &state, &reporter).await,
            Tick::Sent
        );
    }

    #[tokio::test]
    async fn a_403_is_reported_as_an_opt_out() {
        let (state, _listen) = hearing();
        let reporter = Fake::new(vec![ReportOutcome::OptedOut]);
        let mut plan = Planner::default();
        assert_eq!(
            plan.tick(Instant::now(), &state, &reporter).await,
            Tick::OptedOut
        );
    }

    #[tokio::test]
    async fn the_loop_stops_scanning_and_ends_when_the_pbx_says_opted_out() {
        let (state, _listen) = hearing();
        let reporter = Arc::new(Fake::new(vec![ReportOutcome::OptedOut]));
        state.set_reporting(true, Some(reporter.clone())).await;
        tokio::time::timeout(secs(5), async {
            while !state.status().opted_out {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the opt-out is noticed at the first tick");
        assert!(state.sightings().is_empty());
        assert!(!*state.scanning.lock().unwrap(), "scanning is off");
        state.set_reporting(false, None).await;
    }
}
