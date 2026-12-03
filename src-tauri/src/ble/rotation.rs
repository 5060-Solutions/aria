//! Fetching and rotating this device's token (docs/ble-proximity.md, "Tokens:
//! rotation and lifetime").
//!
//! The PBX issues the token for a 15-minute window aligned to the Unix epoch,
//! and the one after it as `next`. This device switches to `next` at
//! `rotates_at` by its own clock, then fetches again; it never keeps sending a
//! token more than 30 seconds past its window, and it stops at once when the
//! PBX says the person opted out (403) or the registration is gone (404).
//!
//! [`Rotator`] is the decision logic with no clock, radio or network of its
//! own; [`run`] is the small loop that drives it.

use super::{Advertiser, Problem, Token};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// Seconds in one token window.
pub const WINDOW_SECS: i64 = 900;

/// How far past its window a token is still sent, and still believed by the
/// PBX. Past this nobody hears it.
pub const GRACE_SECS: i64 = 30;

/// The least time between two token requests (the PBX answers 429).
const MIN_FETCH_GAP: i64 = 5;

/// The longest the loop sleeps, so a machine that slept (a monotonic timer
/// stops with it) looks at the wall clock soon after waking.
const MAX_WAIT: i64 = 30;

/// Retry delays after a failed fetch, doubling to the cap.
const RETRY_FIRST: i64 = 10;
const RETRY_CAP: i64 = 60;

/// How long to wait before asking again after a 404 (no registration yet).
const GONE_RETRY: i64 = 60;

/// How long a token must stay on the air without the stack giving up on it
/// before it counts as working, and how soon to look again until then (Windows
/// reports a publisher it could not start some time after `Start` returned).
const SETTLE: i64 = 10;
const SETTLE_LOOK: i64 = 5;

/// Retry delays after the stack aborted an advertisement, doubling to the cap.
/// A new window's token is tried at once whatever the delay: a rotation is the
/// other moment a retry may happen.
const AIR_RETRY_FIRST: i64 = 30;
const AIR_RETRY_CAP: i64 = 600;

/// What `GET .../ble-token` answered, in what this device uses of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    pub current: Token,
    /// When `current`'s window ends, Unix seconds.
    pub rotates_at: i64,
    pub next: Option<Token>,
}

/// The answer to one token request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchResult {
    Issued(Issued),
    /// 403: `ble_opt_in` is off. Stop for good until the person turns it on.
    OptedOut,
    /// 404: the registration is gone. Stop, and ask again later.
    Gone,
    /// 429.
    RateLimited,
    /// Anything else: a network failure, an answer that is not the contract's.
    Failed,
}

/// Where tokens come from.
pub trait TokenSource: Send + Sync {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = FetchResult> + Send + '_>>;
}

/// Read one token from a `ble-token` answer, checking it against itself: the
/// service UUID is ours and the payload and token UUID are the token's.
fn read_token(v: &Value) -> Option<Token> {
    let token = Token::from_hex(v.get("token")?.as_str()?)?;
    if let Some(p) = v.get("payload").and_then(Value::as_str) {
        let expect: String = token.payload().iter().map(|b| format!("{b:02x}")).collect();
        if !p.eq_ignore_ascii_case(&expect) {
            return None;
        }
    }
    if let Some(u) = v.get("token_uuid").and_then(Value::as_str) {
        if uuid::Uuid::parse_str(u).ok()? != token.to_uuid() {
            return None;
        }
    }
    Some(token)
}

/// Read a `ble-token` answer. `None` when it is not the contract's.
pub fn parse_issued(v: &Value) -> Option<Issued> {
    if let Some(u) = v.get("service_uuid").and_then(Value::as_str) {
        if uuid::Uuid::parse_str(u).ok()? != super::token::SERVICE_UUID {
            return None;
        }
    }
    let rotates_at = chrono::DateTime::parse_from_rfc3339(v.get("rotates_at")?.as_str()?)
        .ok()?
        .timestamp();
    Some(Issued {
        current: read_token(v)?,
        rotates_at,
        // A `next` that does not read is as good as none.
        next: v.get("next").and_then(read_token),
    })
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl Issued {
    /// The token to have on the air at `now`, if any.
    ///
    /// `current` until `rotates_at`; then `next` for its own window and the
    /// grace after it. With no `next` to switch to, nothing: the device stops
    /// until a fetch succeeds.
    pub fn token_at(&self, now: i64) -> Option<Token> {
        if now < self.rotates_at {
            return Some(self.current);
        }
        match self.next {
            Some(n) if now < self.rotates_at + WINDOW_SECS + GRACE_SECS => Some(n),
            _ => None,
        }
    }

    /// The next moment, after `now`, when [`Issued::token_at`] changes.
    fn change_after(&self, now: i64) -> Option<i64> {
        if now < self.rotates_at {
            Some(self.rotates_at)
        } else if self.next.is_some() && now < self.rotates_at + WINDOW_SECS + GRACE_SECS {
            Some(self.rotates_at + WINDOW_SECS + GRACE_SECS)
        } else {
            None
        }
    }
}

/// What the loop should do next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Ask for a token now and report the answer with [`Rotator::fetched`].
    Fetch,
    /// Sleep this long, then step again.
    Wait(Duration),
    /// Nothing more to do (the person opted out, or the radio is unusable).
    Done,
}

/// The rotation decisions: what is on the air and when to fetch again.
#[derive(Debug, Default)]
pub struct Rotator {
    issued: Option<Issued>,
    on_air: Option<Token>,
    /// When `on_air` was started.
    on_air_since: i64,
    /// The token the stack gave up on, and when it may be tried again.
    aborted: Option<(Token, i64)>,
    air_failures: u32,
    /// Why nothing is on the air that should be, for the settings screen.
    problem: Option<Problem>,
    opted_out: bool,
    last_fetch: Option<i64>,
    retry_at: i64,
    failures: u32,
    done: bool,
}

impl Rotator {
    /// Why the advertisement is not on the air, while it is not.
    pub fn problem(&self) -> Option<Problem> {
        self.problem
    }

    /// Whether the run ended because the PBX said the person opted out.
    pub fn opted_out(&self) -> bool {
        self.opted_out
    }

    /// Put the right token on the air at `now` (stop the old one, start the
    /// new one, never both) and say what to do next.
    pub fn step(&mut self, now: i64, advertiser: &dyn Advertiser) -> Step {
        if self.done {
            let _ = self.put_on_air(None, advertiser);
            return Step::Done;
        }
        if let (Some(token), Some(why)) = (self.on_air, advertiser.failure()) {
            // The stack gave up on what was on the air. Take it off, say so,
            // and try again after a delay that grows, or at the next window.
            advertiser.stop();
            self.on_air = None;
            let delay = (AIR_RETRY_FIRST << self.air_failures.min(5)).min(AIR_RETRY_CAP);
            self.air_failures = self.air_failures.saturating_add(1);
            self.aborted = Some((token, now + delay));
            self.problem = Some(why);
        }
        let mut want = self.issued.as_ref().and_then(|i| i.token_at(now));
        if let (Some(w), Some((token, retry_at))) = (want, self.aborted) {
            if w == token && now < retry_at {
                want = None;
            }
        }
        let started = want.is_some() && want != self.on_air;
        if let Err(e) = self.put_on_air(want, advertiser) {
            // The radio cannot be used (permission refused, no adapter).
            if let super::BleError::Refused(p, _) = e {
                self.problem = Some(p);
            }
            self.done = true;
            return Step::Done;
        }
        if started {
            self.on_air_since = now;
        }
        let mut settling = None;
        if self.on_air.is_some() {
            if now - self.on_air_since >= SETTLE {
                // Stayed on the air: it works.
                self.problem = None;
                self.air_failures = 0;
                self.aborted = None;
            } else {
                settling = Some(SETTLE_LOOK);
            }
        }
        let change = self.issued.as_ref().and_then(|i| i.change_after(now));
        let change = [
            change.map(|c| c - now),
            settling,
            self.aborted
                .filter(|_| self.on_air.is_none() && want.is_none())
                .map(|(_, at)| at - now),
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|d| now + d);
        let needs_fetch = match &self.issued {
            None => true,
            Some(i) => now >= i.rotates_at,
        };
        if needs_fetch {
            let ready = self
                .retry_at
                .max(self.last_fetch.map_or(i64::MIN, |t| t + MIN_FETCH_GAP));
            if now >= ready {
                return Step::Fetch;
            }
            let until = change.map_or(ready, |c| c.min(ready));
            return Step::Wait(wait(until - now));
        }
        Step::Wait(wait(change.map_or(MAX_WAIT, |c| c - now)))
    }

    /// Take the answer to the fetch a [`Step::Fetch`] asked for.
    pub fn fetched(&mut self, now: i64, result: FetchResult) {
        self.last_fetch = Some(now);
        match result {
            FetchResult::Issued(i) => {
                self.failures = 0;
                self.retry_at = 0;
                self.issued = Some(i);
            }
            FetchResult::OptedOut => {
                self.issued = None;
                self.done = true;
                self.opted_out = true;
            }
            FetchResult::Gone => {
                self.issued = None;
                self.retry_at = now + GONE_RETRY;
            }
            FetchResult::RateLimited => {
                self.retry_at = now + MIN_FETCH_GAP + 1;
            }
            FetchResult::Failed => {
                let delay = (RETRY_FIRST << self.failures.min(4)).min(RETRY_CAP);
                self.failures = self.failures.saturating_add(1);
                self.retry_at = now + delay;
            }
        }
    }

    fn put_on_air(
        &mut self,
        want: Option<Token>,
        advertiser: &dyn Advertiser,
    ) -> Result<(), super::BleError> {
        if want == self.on_air {
            return Ok(());
        }
        if self.on_air.take().is_some() {
            advertiser.stop();
        }
        if let Some(t) = want {
            advertiser.start(t)?;
            self.on_air = Some(t);
        }
        Ok(())
    }
}

fn wait(secs: i64) -> Duration {
    Duration::from_secs(secs.clamp(1, MAX_WAIT) as u64)
}

/// How a [`run`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// The radio could not be used.
    Stopped,
    /// The PBX said the person opted out (403).
    OptedOut,
}

/// Drive a [`Rotator`] until it is done or the task is aborted, telling
/// `on_problem` whenever the reason the advertisement is not on the air
/// changes. The caller stops the advertiser after an abort.
pub async fn run(
    mut rotator: Rotator,
    source: Arc<dyn TokenSource>,
    advertiser: Arc<dyn Advertiser>,
    clock: fn() -> i64,
    on_problem: impl Fn(Option<Problem>),
) -> RunEnd {
    let mut told = None;
    loop {
        let step = rotator.step(clock(), advertiser.as_ref());
        if rotator.problem() != told {
            told = rotator.problem();
            on_problem(told);
        }
        match step {
            Step::Fetch => {
                let result = source.fetch().await;
                rotator.fetched(clock(), result);
            }
            Step::Wait(d) => tokio::time::sleep(d).await,
            Step::Done => {
                return if rotator.opted_out() {
                    RunEnd::OptedOut
                } else {
                    RunEnd::Stopped
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::BleError;
    use std::sync::Mutex;

    fn t(b: u8) -> Token {
        Token::from_bytes([b; 12])
    }

    fn issued(current: u8, rotates_at: i64, next: Option<u8>) -> Issued {
        Issued {
            current: t(current),
            rotates_at,
            next: next.map(t),
        }
    }

    #[derive(Default)]
    struct Radio {
        log: Mutex<Vec<String>>,
        fail_start: bool,
        /// What the stack reports having given up on, as Windows does after `Start`.
        aborted: Mutex<Option<Problem>>,
    }

    impl Radio {
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl Advertiser for Radio {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, token: Token) -> Result<(), BleError> {
            if self.fail_start {
                return Err(BleError::Refused(Problem::Permission, "no".into()));
            }
            self.log
                .lock()
                .unwrap()
                .push(format!("start {}", &token.to_hex()[..2]));
            Ok(())
        }
        fn stop(&self) {
            self.log.lock().unwrap().push("stop".into());
            // A new publisher is a clean start.
            *self.aborted.lock().unwrap() = None;
        }
        fn failure(&self) -> Option<Problem> {
            *self.aborted.lock().unwrap()
        }
    }

    const T0: i64 = 1_800_000_000;

    #[test]
    fn a_fresh_rotator_fetches_first() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        assert_eq!(r.step(T0, &radio), Step::Fetch);
        assert!(
            radio.log().is_empty(),
            "nothing is advertised before a token is issued"
        );
    }

    #[test]
    fn the_issued_token_goes_on_the_air_until_its_window_ends() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, Some(2))));
        // Just started: it looks again soon, in case the stack gives up on it.
        assert_eq!(
            r.step(T0 + 1, &radio),
            Step::Wait(Duration::from_secs(SETTLE_LOOK as u64))
        );
        assert_eq!(
            r.step(T0 + 20, &radio),
            Step::Wait(Duration::from_secs(MAX_WAIT as u64))
        );
        assert_eq!(radio.log(), vec!["start 01"]);
        // Stepping again changes nothing on the air.
        r.step(T0 + 2, &radio);
        assert_eq!(radio.log(), vec!["start 01"]);
    }

    #[test]
    fn at_rotates_at_the_old_advertisement_stops_and_the_next_starts_then_it_fetches() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 99, &radio);
        // The boundary: next is on the air by this device's clock, and the
        // following `next` is asked for.
        assert_eq!(r.step(T0 + 100, &radio), Step::Fetch);
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 02"]);
    }

    #[test]
    fn a_wait_never_sleeps_past_the_rotation() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 40, Some(2))));
        r.step(T0 + 1, &radio);
        assert_eq!(r.step(T0 + 33, &radio), Step::Wait(Duration::from_secs(7)));
    }

    #[test]
    fn a_fetch_after_rotation_replaces_the_schedule() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 50, &radio);
        r.step(T0 + 100, &radio);
        r.fetched(T0 + 101, FetchResult::Issued(issued(2, T0 + 1000, Some(3))));
        assert!(matches!(r.step(T0 + 102, &radio), Step::Wait(_)));
        assert_eq!(
            radio.log(),
            vec!["start 01", "stop", "start 02"],
            "the same token is not restarted"
        );
    }

    #[test]
    fn an_offline_device_still_rotates_on_time_with_the_next_it_has() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 50, &radio);
        // The fetch at the boundary fails; the next token still goes out.
        assert_eq!(r.step(T0 + 100, &radio), Step::Fetch);
        r.fetched(T0 + 100, FetchResult::Failed);
        assert!(matches!(r.step(T0 + 101, &radio), Step::Wait(_)));
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 02"]);
    }

    #[test]
    fn with_no_next_at_the_boundary_it_stops_until_a_fetch_succeeds() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, None)));
        r.step(T0 + 50, &radio);
        assert_eq!(r.step(T0 + 100, &radio), Step::Fetch);
        assert_eq!(radio.log(), vec!["start 01", "stop"]);
        r.fetched(T0 + 100, FetchResult::Issued(issued(3, T0 + 1000, None)));
        r.step(T0 + 101, &radio);
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 03"]);
    }

    #[test]
    fn a_token_past_its_grace_is_never_sent() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        // `next`'s window is T0+100 .. T0+1000; its grace ends 30 s later.
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 50, &radio);
        r.step(T0 + 100, &radio);
        r.fetched(T0 + 100, FetchResult::Failed);
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 02"]);
        let end = T0 + 100 + WINDOW_SECS + GRACE_SECS;
        r.step(end - 1, &radio);
        assert_eq!(radio.log().len(), 3, "still on the air inside the grace");
        r.step(end, &radio);
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 02", "stop"]);
    }

    #[test]
    fn a_machine_that_slept_through_a_window_starts_nothing_stale() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 50, &radio);
        // Woken an hour later.
        assert_eq!(r.step(T0 + 3600, &radio), Step::Fetch);
        assert_eq!(radio.log(), vec!["start 01", "stop"]);
    }

    #[test]
    fn opting_out_stops_at_once_and_for_good() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, Some(2))));
        r.step(T0 + 1, &radio);
        r.fetched(T0 + 2, FetchResult::OptedOut);
        assert_eq!(r.step(T0 + 3, &radio), Step::Done);
        assert_eq!(radio.log(), vec!["start 01", "stop"]);
    }

    #[test]
    fn a_gone_registration_stops_and_asks_again_later() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, Some(2))));
        r.step(T0 + 1, &radio);
        r.fetched(T0 + 2, FetchResult::Gone);
        assert_eq!(
            r.step(T0 + 3, &radio),
            Step::Wait(Duration::from_secs(MAX_WAIT as u64))
        );
        assert_eq!(radio.log(), vec!["start 01", "stop"]);
        assert_eq!(r.step(T0 + 2 + GONE_RETRY, &radio), Step::Fetch);
    }

    #[test]
    fn fetches_are_never_closer_than_five_seconds() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Failed);
        r.retry_at = 0;
        assert!(matches!(r.step(T0 + 4, &radio), Step::Wait(_)));
        assert_eq!(r.step(T0 + 5, &radio), Step::Fetch);
    }

    #[test]
    fn a_429_waits_out_the_gap() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::RateLimited);
        assert!(matches!(r.step(T0 + 5, &radio), Step::Wait(_)));
        assert_eq!(r.step(T0 + 6, &radio), Step::Fetch);
    }

    #[test]
    fn failures_back_off_to_a_minute() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        let mut now = T0;
        let mut gaps = Vec::new();
        for _ in 0..6 {
            r.fetched(now, FetchResult::Failed);
            gaps.push(r.retry_at - now);
            now = r.retry_at;
            assert_eq!(r.step(now, &radio), Step::Fetch);
        }
        assert_eq!(gaps, vec![10, 20, 40, 60, 60, 60]);
        r.fetched(now, FetchResult::Issued(issued(1, now + 600, None)));
        r.fetched(now + 1000, FetchResult::Failed);
        assert_eq!(
            r.retry_at - (now + 1000),
            10,
            "a success resets the backoff"
        );
    }

    #[test]
    fn a_radio_that_cannot_start_ends_the_run() {
        let radio = Radio {
            fail_start: true,
            ..Default::default()
        };
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, None)));
        assert_eq!(r.step(T0 + 1, &radio), Step::Done);
    }

    #[test]
    fn the_answer_of_the_contract_is_read() {
        let v = serde_json::json!({
            "service_uuid": "a642376b-8d80-4796-94ab-c41817c6e2b7",
            "token": "00112233445566778899aabb",
            "payload": "0100112233445566778899aabb",
            "token_uuid": "01001122-3344-5566-7788-99aabb000000",
            "rotates_at": "2026-12-01T12:15:00Z",
            "next": {
                "token": "ffeeddccbbaa998877665544",
                "payload": "01ffeeddccbbaa998877665544",
                "token_uuid": "01ffeedd-ccbb-aa99-8877-665544000000"
            }
        });
        let got = parse_issued(&v).unwrap();
        assert_eq!(got.current.to_hex(), "00112233445566778899aabb");
        assert_eq!(got.rotates_at, 1_796_127_300);
        assert_eq!(got.next.unwrap().to_hex(), "ffeeddccbbaa998877665544");
    }

    #[test]
    fn an_answer_that_is_not_the_contracts_is_refused() {
        let ok = serde_json::json!({
            "token": "00112233445566778899aabb",
            "payload": "0100112233445566778899aabb",
            "rotates_at": "2026-12-01T12:15:00Z",
        });
        assert!(
            parse_issued(&ok).is_some(),
            "next, uuids and the service uuid are optional"
        );
        let bad = |k: &str, v: serde_json::Value| {
            let mut o = ok.clone();
            o[k] = v;
            parse_issued(&o)
        };
        assert!(bad("token", "0011".into()).is_none());
        assert!(bad("payload", "0200112233445566778899aabb".into()).is_none());
        assert!(bad("token_uuid", "01001122-3344-5566-7788-99aabb000001".into()).is_none());
        assert!(bad(
            "service_uuid",
            "00000000-0000-0000-0000-000000000000".into()
        )
        .is_none());
        assert!(bad("rotates_at", "soon".into()).is_none());
        assert!(
            parse_issued(&serde_json::json!({ "token": "00112233445566778899aabb" })).is_none()
        );
        // A `next` that is wrong is dropped; the current token stands.
        let got = bad("next", serde_json::json!({ "token": "nope" })).unwrap();
        assert!(got.next.is_none());
    }

    #[test]
    fn an_advertisement_the_stack_aborts_is_taken_off_and_reported() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, Some(2))));
        r.step(T0 + 1, &radio);
        assert_eq!(r.problem(), None, "nothing is wrong yet");
        *radio.aborted.lock().unwrap() = Some(Problem::Other);
        r.step(T0 + 3, &radio);
        assert_eq!(r.problem(), Some(Problem::Other));
        assert_eq!(
            radio.log(),
            vec!["start 01", "stop"],
            "it is not left on the air"
        );
    }

    #[test]
    fn an_aborted_token_is_tried_again_only_after_a_backoff_that_grows() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 6000, Some(2))));
        let mut now = T0 + 1;
        let mut gaps = Vec::new();
        for _ in 0..4 {
            r.step(now, &radio);
            *radio.aborted.lock().unwrap() = Some(Problem::Other);
            let failed_at = now + 1;
            r.step(failed_at, &radio);
            let retry = r.aborted.unwrap().1;
            gaps.push(retry - failed_at);
            // Too soon: still off the air.
            r.step(retry - 1, &radio);
            assert_eq!(radio.log().last().map(String::as_str), Some("stop"));
            now = retry;
        }
        assert_eq!(gaps, vec![30, 60, 120, 240]);
    }

    #[test]
    fn a_new_window_is_tried_at_once_after_an_abort() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 100, Some(2))));
        r.step(T0 + 1, &radio);
        *radio.aborted.lock().unwrap() = Some(Problem::Other);
        r.step(T0 + 2, &radio);
        assert_eq!(radio.log(), vec!["start 01", "stop"]);
        // The rotation brings another token, and that is the other moment to retry.
        r.step(T0 + 100, &radio);
        assert_eq!(radio.log(), vec!["start 01", "stop", "start 02"]);
    }

    #[test]
    fn the_problem_clears_once_the_advertisement_stays_up() {
        let radio = Radio::default();
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 6000, None)));
        r.step(T0 + 1, &radio);
        *radio.aborted.lock().unwrap() = Some(Problem::Other);
        r.step(T0 + 2, &radio);
        let retry = r.aborted.unwrap().1;
        r.step(retry, &radio);
        assert_eq!(r.problem(), Some(Problem::Other), "not yet shown to work");
        r.step(retry + 3, &radio);
        assert_eq!(r.problem(), Some(Problem::Other));
        r.step(retry + SETTLE, &radio);
        assert_eq!(r.problem(), None);
        assert_eq!(r.air_failures, 0, "the backoff starts over");
    }

    #[test]
    fn a_start_the_os_refuses_is_reported_with_its_reason() {
        let radio = Radio {
            fail_start: true,
            ..Default::default()
        };
        let mut r = Rotator::default();
        r.fetched(T0, FetchResult::Issued(issued(1, T0 + 600, None)));
        assert_eq!(r.step(T0 + 1, &radio), Step::Done);
        assert_eq!(r.problem(), Some(Problem::Permission));
    }

    #[tokio::test]
    async fn the_loop_tells_the_caller_when_the_problem_changes() {
        let radio = Arc::new(Radio::default());
        let now = unix_now();
        let source = Arc::new(Source(Mutex::new(vec![FetchResult::Issued(issued(
            7,
            now + 900,
            None,
        ))])));
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&told);
        let task = tokio::spawn(run(
            Rotator::default(),
            source,
            radio.clone(),
            unix_now,
            move |p| {
                log.lock().unwrap().push(p);
            },
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        *radio.aborted.lock().unwrap() = Some(Problem::Other);
        tokio::time::sleep(Duration::from_secs(6)).await;
        task.abort();
        assert_eq!(*told.lock().unwrap(), vec![Some(Problem::Other)]);
    }

    struct Source(Mutex<Vec<FetchResult>>);

    impl TokenSource for Source {
        fn fetch(&self) -> Pin<Box<dyn Future<Output = FetchResult> + Send + '_>> {
            let r = self.0.lock().unwrap().pop().unwrap_or(FetchResult::Failed);
            Box::pin(async move { r })
        }
    }

    #[tokio::test]
    async fn the_loop_ends_after_an_opt_out_with_the_radio_off() {
        let radio = Arc::new(Radio::default());
        let source = Arc::new(Source(Mutex::new(vec![FetchResult::OptedOut])));
        let end = run(Rotator::default(), source, radio.clone(), unix_now, |_| {}).await;
        assert_eq!(end, RunEnd::OptedOut);
        assert!(radio.log().is_empty());
    }

    #[tokio::test]
    async fn the_loop_advertises_what_it_was_issued() {
        let radio = Arc::new(Radio::default());
        let now = unix_now();
        let source = Arc::new(Source(Mutex::new(vec![FetchResult::Issued(issued(
            7,
            now + 900,
            None,
        ))])));
        let task = tokio::spawn(run(
            Rotator::default(),
            source,
            radio.clone(),
            unix_now,
            |_| {},
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        task.abort();
        assert_eq!(radio.log(), vec!["start 07"]);
    }
}
