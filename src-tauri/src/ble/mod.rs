//! Bluetooth proximity for call handoff (docs/ble-proximity.md in the PBX
//! repo; docs/call-move.md for what the PBX does with it).
//!
//! A desktop advertises the token the PBX issued to it and scans for the same
//! service UUID, so this person's own devices can tell they are near one
//! another. The sightings are kept in memory for a short while and sent with
//! the next proximity report; the PBX decides whether a token is one of this
//! person's own other devices, and nothing here ever says whose it is.
//!
//! The platform parts sit behind [`Scanner`] and [`Advertiser`]. macOS
//! (CoreBluetooth) and Windows (WinRT) have real ones; elsewhere
//! [`NoScanner`] and [`NoAdvertiser`] run and the switch in settings stays off
//! (Linux needs BlueZ over D-Bus, which this app does not link).

mod rotation;
mod token;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod winrt;

pub use rotation::{parse_issued, FetchResult, TokenSource};
pub use token::{Advertisement, Token};

use rotation::Rotator;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a heard token is still offered in a report. The PBX marks two
/// devices nearby for two minutes after a sighting, and refuses an older one.
pub const SIGHTING_TTL: Duration = Duration::from_secs(120);

/// Most tokens one report may carry (the PBX refuses more than 32).
pub const MAX_PER_REPORT: usize = 32;

/// The least time between two reports that carry tokens (the PBX answers 429
/// to a faster one and records nothing of it).
pub const MIN_REPORT_GAP: Duration = Duration::from_secs(10);

/// Tokens held at once, whatever their age: a noisy room cannot grow the list.
const MAX_HELD: usize = 256;

/// One token heard, when it was last heard, and the strongest signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    pub token: Token,
    pub at: Instant,
    pub rssi: Option<i16>,
}

/// One entry of `ble_seen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Seen {
    pub token: String,
    pub age_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i16>,
}

/// The tokens heard lately, newest last, one entry per token.
#[derive(Debug, Default)]
pub struct SightingBuffer {
    held: VecDeque<Sighting>,
}

impl SightingBuffer {
    /// Note that `token` was heard at `now`. Returns whether it is new: not
    /// held, or held but already too old to have been offered. A token heard
    /// again keeps the strongest signal it was heard at.
    pub fn record(&mut self, token: Token, rssi: Option<i16>, now: Instant) -> bool {
        let previous = self.held.iter().position(|s| s.token == token).and_then(|i| self.held.remove(i));
        let (new, rssi) = match previous {
            Some(p) if now.saturating_duration_since(p.at) <= SIGHTING_TTL => (false, p.rssi.max(rssi)),
            _ => (true, rssi),
        };
        self.held.push_back(Sighting { token, at: now, rssi });
        while self.held.len() > MAX_HELD {
            self.held.pop_front();
        }
        new
    }

    /// Forget every token heard.
    pub fn clear(&mut self) {
        self.held.clear();
    }

    /// The tokens heard within [`SIGHTING_TTL`] of `now`, newest first and at
    /// most [`MAX_PER_REPORT`], with whole seconds since each was heard. Older
    /// ones are dropped.
    pub fn current(&mut self, now: Instant) -> Vec<Seen> {
        self.held.retain(|s| now.saturating_duration_since(s.at) <= SIGHTING_TTL);
        self.held
            .iter()
            .rev()
            .take(MAX_PER_REPORT)
            .map(|s| Seen {
                token: s.token.to_hex(),
                age_secs: now.saturating_duration_since(s.at).as_secs(),
                rssi: s.rssi,
            })
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BleError {
    /// This build or this machine has no Bluetooth for the role. Only the
    /// stand-ins of platforms without a backend say so.
    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
    Unavailable,
    /// The person has not allowed Bluetooth for Aria, or the adapter is off.
    Refused(String),
}

impl std::fmt::Display for BleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => write!(f, "Bluetooth is not available on this computer."),
            Self::Refused(why) => write!(f, "Bluetooth is not usable: {why}"),
        }
    }
}

/// Called with each advertisement heard.
pub type OnAdvertisement = Box<dyn Fn(Advertisement) + Send + Sync>;

/// The platform's Bluetooth scanner. An implementation filters on the service
/// UUID where the OS allows, allows duplicates, and reports every
/// advertisement to the callback while scanning; what it means is
/// [`Advertisement::token`]'s job. It asks the OS for permission in `start`
/// and never before.
pub trait Scanner: Send + Sync {
    fn available(&self) -> bool;
    fn start(&self, on_advertisement: OnAdvertisement) -> Result<(), BleError>;
    fn stop(&self);
}

/// The platform's Bluetooth advertiser: a non-connectable beacon of the token,
/// at low power, with no name or other data. `start` while on the air replaces
/// the advertisement completely (stop, then start) so the address can change
/// with the token. It asks the OS for permission in `start` and never before.
pub trait Advertiser: Send + Sync {
    fn available(&self) -> bool;
    fn start(&self, token: Token) -> Result<(), BleError>;
    fn stop(&self);
}

/// The scanner of a build that has none.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
pub struct NoScanner;

#[cfg(any(not(any(target_os = "macos", windows)), test))]
impl Scanner for NoScanner {
    fn available(&self) -> bool {
        false
    }
    fn start(&self, _on_advertisement: OnAdvertisement) -> Result<(), BleError> {
        Err(BleError::Unavailable)
    }
    fn stop(&self) {}
}

/// The advertiser of a build that has none.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
pub struct NoAdvertiser;

#[cfg(any(not(any(target_os = "macos", windows)), test))]
impl Advertiser for NoAdvertiser {
    fn available(&self) -> bool {
        false
    }
    fn start(&self, _token: Token) -> Result<(), BleError> {
        Err(BleError::Unavailable)
    }
    fn stop(&self) {}
}

/// The scanner and advertiser this platform has.
pub fn platform() -> (Box<dyn Scanner>, Box<dyn Advertiser>) {
    #[cfg(target_os = "macos")]
    {
        (Box::new(macos::MacScanner::new()), Box::new(macos::MacAdvertiser::new()))
    }
    #[cfg(windows)]
    {
        (Box::new(winrt::WinScanner::new()), Box::new(winrt::WinAdvertiser::new()))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        (Box::new(NoScanner), Box::new(NoAdvertiser))
    }
}

/// What the app holds: the scanner and advertiser, whether they run, and what
/// has been heard.
///
/// `listening` says whether reports are kept. It is only changed while the
/// `sightings` lock is held, and a report is only recorded under that lock, so
/// a report that arrives as scanning stops is dropped and never offered.
pub struct BleState {
    scanner: Box<dyn Scanner>,
    advertiser: Arc<dyn Advertiser>,
    sightings: Arc<Mutex<SightingBuffer>>,
    listening: Arc<AtomicBool>,
    scanning: Mutex<bool>,
    last_report: Mutex<Option<Instant>>,
    advertising: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl BleState {
    pub fn new(scanner: Box<dyn Scanner>, advertiser: Box<dyn Advertiser>) -> Self {
        Self {
            scanner,
            advertiser: Arc::from(advertiser),
            sightings: Arc::default(),
            listening: Arc::default(),
            scanning: Mutex::new(false),
            last_report: Mutex::new(None),
            advertising: tokio::sync::Mutex::new(None),
        }
    }

    /// Whether this build and machine can do Bluetooth proximity at all.
    pub fn available(&self) -> bool {
        self.scanner.available() && self.advertiser.available()
    }

    /// Start or stop scanning. Starting twice, or stopping when not scanning,
    /// does nothing more.
    pub fn set_scanning(&self, on: bool) -> Result<(), BleError> {
        let mut scanning = self.scanning.lock().unwrap_or_else(|p| p.into_inner());
        if on == *scanning {
            return Ok(());
        }
        if on {
            self.set_listening(true);
            let sightings = Arc::clone(&self.sightings);
            let listening = Arc::clone(&self.listening);
            let started = self.scanner.start(Box::new(move |ad| {
                let Some(token) = ad.token() else { return };
                let now = Instant::now();
                let mut buf = sightings.lock().unwrap_or_else(|p| p.into_inner());
                if listening.load(Ordering::SeqCst) {
                    buf.record(token, ad.rssi, now);
                }
            }));
            if let Err(e) = started {
                self.set_listening(false);
                return Err(e);
            }
            *scanning = true;
        } else {
            // Stop keeping reports and forget what was heard before the
            // scanner is told to stop, so nothing heard lingers past opt-out.
            self.set_listening(false);
            self.scanner.stop();
            *scanning = false;
        }
        Ok(())
    }

    /// Turn report-keeping on or off. Turning it off also empties the buffer.
    fn set_listening(&self, on: bool) {
        let mut buf = self.sightings.lock().unwrap_or_else(|p| p.into_inner());
        self.listening.store(on, Ordering::SeqCst);
        if !on {
            buf.clear();
            *self.last_report.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    /// The tokens to send with the next proximity report: those heard lately,
    /// or nothing when scanning is off, nothing was heard, or a report that
    /// carried tokens went out less than [`MIN_REPORT_GAP`] ago (the caller
    /// then sends its network part alone, which is never throttled).
    pub fn sightings(&self) -> Vec<Seen> {
        self.sightings_at(Instant::now())
    }

    fn sightings_at(&self, now: Instant) -> Vec<Seen> {
        let mut buf = self.sightings.lock().unwrap_or_else(|p| p.into_inner());
        if !self.listening.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let mut last = self.last_report.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| now.saturating_duration_since(t) < MIN_REPORT_GAP) {
            return Vec::new();
        }
        let seen = buf.current(now);
        if !seen.is_empty() {
            *last = Some(now);
        }
        seen
    }

    /// Start or stop advertising this device's token, fetched from `source`
    /// and rotated as the contract says. Starting while on replaces the
    /// previous run (a changed account, say).
    pub async fn set_advertising(&self, on: bool, source: Option<Arc<dyn TokenSource>>) {
        let mut task = self.advertising.lock().await;
        if let Some(handle) = task.take() {
            handle.abort();
            // Wait for it to be gone so it cannot touch the radio after the
            // stop below.
            let _ = handle.await;
            self.advertiser.stop();
        }
        if !on {
            return;
        }
        let Some(source) = source else { return };
        let advertiser = Arc::clone(&self.advertiser);
        *task = Some(tokio::spawn(async move {
            rotation::run(Rotator::default(), source, advertiser, rotation::unix_now).await;
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ble::rotation::Issued;
    use crate::ble::token::SERVICE_UUID;

    fn token(b: u8) -> Token {
        Token::from_bytes([b; 12])
    }

    fn hex(b: u8) -> String {
        format!("{b:02x}").repeat(12)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// An advertisement of the contract's service-data form.
    fn ad(b: u8, rssi: i16) -> Advertisement {
        Advertisement {
            service_data: vec![(SERVICE_UUID, token(b).payload().to_vec())],
            rssi: Some(rssi),
            ..Default::default()
        }
    }

    #[test]
    fn a_token_heard_is_offered_with_its_age_and_signal() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        assert!(buf.record(token(0xab), Some(-62), t0));
        assert_eq!(
            buf.current(t0 + secs(7)),
            vec![Seen { token: hex(0xab), age_secs: 7, rssi: Some(-62) }]
        );
    }

    #[test]
    fn the_age_is_whole_seconds_rounded_down() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(token(1), None, t0);
        assert_eq!(buf.current(t0 + Duration::from_millis(7999))[0].age_secs, 7);
    }

    #[test]
    fn a_token_is_offered_once_however_often_it_is_heard() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        assert!(buf.record(token(1), None, t0));
        assert!(buf.record(token(2), None, t0));
        assert!(!buf.record(token(1), None, t0 + secs(5)), "heard again is not new");
        let got = buf.current(t0 + secs(5));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].token, hex(1), "the most recent sighting comes first");
        assert_eq!(got[0].age_secs, 0, "its age counts from the last time it was heard");
    }

    #[test]
    fn the_strongest_signal_is_kept() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(token(1), Some(-70), t0);
        buf.record(token(1), Some(-55), t0 + secs(1));
        buf.record(token(1), Some(-80), t0 + secs(2));
        buf.record(token(1), None, t0 + secs(3));
        assert_eq!(buf.current(t0 + secs(3))[0].rssi, Some(-55));
    }

    #[test]
    fn a_token_heard_again_after_being_lost_is_new_with_a_fresh_signal() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(token(1), Some(-40), t0);
        let later = t0 + SIGHTING_TTL + secs(1);
        assert!(buf.record(token(1), Some(-80), later));
        assert_eq!(buf.current(later)[0].rssi, Some(-80));
    }

    #[test]
    fn a_token_older_than_the_ttl_is_dropped() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(token(1), None, t0);
        buf.record(token(2), None, t0 + SIGHTING_TTL - secs(1));
        let now = t0 + SIGHTING_TTL + secs(1);
        let got = buf.current(now);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].token, hex(2));
        assert_eq!(buf.current(now).len(), 1, "dropping is kept");
    }

    #[test]
    fn a_token_exactly_at_the_ttl_is_still_offered_with_age_120() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(token(1), None, t0);
        assert_eq!(buf.current(t0 + SIGHTING_TTL)[0].age_secs, 120);
    }

    #[test]
    fn a_report_carries_at_most_the_most_recent_32_tokens() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        for i in 0..(MAX_PER_REPORT as u8 + 5) {
            buf.record(token(i), None, t0 + Duration::from_millis(u64::from(i)));
        }
        let got = buf.current(t0 + secs(1));
        assert_eq!(got.len(), 32);
        assert_eq!(got[0].token, hex(MAX_PER_REPORT as u8 + 4));
    }

    #[test]
    fn the_buffer_holds_a_bounded_number_of_tokens() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        for i in 0..=(MAX_HELD as u32) {
            let mut t = [0u8; 12];
            t[..4].copy_from_slice(&i.to_be_bytes());
            buf.record(Token::from_bytes(t), None, t0);
        }
        assert_eq!(buf.held.len(), MAX_HELD);
    }

    #[test]
    fn a_seen_entry_serializes_as_the_wire_has_it() {
        let seen = Seen { token: hex(1), age_secs: 7, rssi: Some(-62) };
        assert_eq!(
            serde_json::to_value(&seen).unwrap(),
            serde_json::json!({ "token": hex(1), "age_secs": 7, "rssi": -62 })
        );
        let seen = Seen { rssi: None, ..seen };
        assert!(serde_json::to_value(&seen).unwrap().get("rssi").is_none());
    }

    struct FakeScanner {
        starts: Mutex<u32>,
        stops: Mutex<u32>,
        callback: Mutex<Option<OnAdvertisement>>,
    }

    impl FakeScanner {
        fn new() -> Self {
            Self { starts: Mutex::new(0), stops: Mutex::new(0), callback: Mutex::new(None) }
        }
    }

    impl Scanner for Arc<FakeScanner> {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, on_advertisement: OnAdvertisement) -> Result<(), BleError> {
            *self.starts.lock().unwrap() += 1;
            *self.callback.lock().unwrap() = Some(on_advertisement);
            Ok(())
        }
        fn stop(&self) {
            *self.stops.lock().unwrap() += 1;
        }
    }

    #[derive(Default)]
    struct FakeAdvertiser {
        log: Mutex<Vec<String>>,
    }

    impl Advertiser for Arc<FakeAdvertiser> {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, token: Token) -> Result<(), BleError> {
            self.log.lock().unwrap().push(format!("start {}", &token.to_hex()[..2]));
            Ok(())
        }
        fn stop(&self) {
            self.log.lock().unwrap().push("stop".into());
        }
    }

    fn state(fake: &Arc<FakeScanner>) -> BleState {
        BleState::new(Box::new(Arc::clone(fake)), Box::new(NoAdvertiser))
    }

    fn feed(fake: &Arc<FakeScanner>, a: Advertisement) {
        let guard = fake.callback.lock().unwrap();
        (guard.as_ref().expect("scanning was started"))(a);
    }

    #[test]
    fn no_scanner_is_unavailable_and_hears_nothing() {
        let state = BleState::new(Box::new(NoScanner), Box::new(NoAdvertiser));
        assert!(!state.available());
        assert_eq!(state.set_scanning(true), Err(BleError::Unavailable));
        assert!(state.sightings().is_empty());
        assert_eq!(state.set_scanning(false), Ok(()), "stopping what never ran is fine");
    }

    #[test]
    fn an_advertisement_while_scanning_becomes_a_sighting() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        // Another service, and a payload of an unknown version, are not ours.
        feed(&fake, Advertisement { service_uuids: vec![uuid::Uuid::from_u128(1)], ..Default::default() });
        let mut v2 = token(8).payload();
        v2[0] = 2;
        feed(&fake, Advertisement { service_data: vec![(SERVICE_UUID, v2.to_vec())], ..Default::default() });
        let got = state.sightings();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].token, hex(7));
        assert_eq!(got[0].rssi, Some(-60));
    }

    #[test]
    fn both_forms_of_the_token_report_the_same_token() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        feed(
            &fake,
            Advertisement { service_uuids: vec![SERVICE_UUID, token(7).to_uuid()], rssi: Some(-50), ..Default::default() },
        );
        let got = state.sightings();
        assert_eq!(got.len(), 1, "one token, however it was carried");
        assert_eq!(got[0].rssi, Some(-50));
    }

    #[test]
    fn scanning_starts_and_stops_once_per_change() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        state.set_scanning(true).unwrap();
        state.set_scanning(false).unwrap();
        state.set_scanning(false).unwrap();
        assert_eq!(*fake.starts.lock().unwrap(), 1);
        assert_eq!(*fake.stops.lock().unwrap(), 1);
    }

    #[test]
    fn nothing_is_offered_before_scanning_or_after_it_stops() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        assert!(state.sightings().is_empty(), "never opted in");
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        assert_eq!(state.sightings().len(), 1);
        state.set_scanning(false).unwrap();
        assert!(state.sightings().is_empty(), "a report after opting out carries no token");
    }

    #[test]
    fn stopping_clears_what_was_heard() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        state.set_scanning(false).unwrap();
        assert!(state.sightings.lock().unwrap().held.is_empty(), "the buffer is emptied on stop");
        state.set_scanning(true).unwrap();
        assert!(state.sightings().is_empty(), "a token heard before the stop is not offered after a restart");
    }

    #[test]
    fn a_late_advertisement_after_stop_is_not_kept() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        // The scanner's callback outlives the stop, as a delayed OS delivery would.
        let held = fake.callback.lock().unwrap().take().expect("a callback was registered");
        state.set_scanning(false).unwrap();
        held(ad(9, -60));
        assert!(state.sightings.lock().unwrap().held.is_empty(), "a scanner that reports after stop is ignored");
        assert!(state.sightings().is_empty());
    }

    #[test]
    fn reports_that_carry_tokens_are_ten_seconds_apart() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        let t0 = Instant::now();
        assert_eq!(state.sightings_at(t0).len(), 1);
        assert!(state.sightings_at(t0 + secs(3)).is_empty(), "too soon: the report goes without tokens");
        assert!(state.sightings_at(t0 + Duration::from_millis(9_999)).is_empty());
        assert_eq!(state.sightings_at(t0 + secs(10)).len(), 1);
    }

    #[test]
    fn a_report_with_nothing_to_say_does_not_use_up_the_gap() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        let t0 = Instant::now();
        assert!(state.sightings_at(t0).is_empty());
        feed(&fake, ad(7, -60));
        assert_eq!(state.sightings_at(t0 + secs(1)).len(), 1, "a token heard first is reported at once");
    }

    #[test]
    fn opting_out_and_in_again_starts_the_gap_afresh() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        let t0 = Instant::now();
        assert_eq!(state.sightings_at(t0).len(), 1);
        state.set_scanning(false).unwrap();
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        assert_eq!(state.sightings_at(t0 + secs(1)).len(), 1);
    }

    struct Issuer(Mutex<Vec<FetchResult>>);

    impl TokenSource for Issuer {
        fn fetch(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = FetchResult> + Send + '_>> {
            let r = self.0.lock().unwrap().pop().unwrap_or(FetchResult::Failed);
            Box::pin(async move { r })
        }
    }

    fn issuer(now_plus: i64) -> Arc<dyn TokenSource> {
        let rotates_at = rotation::unix_now() + now_plus;
        Arc::new(Issuer(Mutex::new(vec![FetchResult::Issued(Issued {
            current: token(5),
            rotates_at,
            next: None,
        })])))
    }

    #[tokio::test]
    async fn advertising_puts_the_token_on_the_air_and_stopping_takes_it_off() {
        let radio = Arc::new(FakeAdvertiser::default());
        let state = BleState::new(Box::new(NoScanner), Box::new(Arc::clone(&radio)));
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*radio.log.lock().unwrap(), vec!["start 05"]);
        state.set_advertising(false, None).await;
        assert_eq!(*radio.log.lock().unwrap(), vec!["start 05", "stop"]);
        // Off again is quiet.
        state.set_advertising(false, None).await;
        assert_eq!(radio.log.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn advertising_without_a_token_source_stays_off() {
        let radio = Arc::new(FakeAdvertiser::default());
        let state = BleState::new(Box::new(NoScanner), Box::new(Arc::clone(&radio)));
        state.set_advertising(true, None).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(radio.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn starting_again_replaces_the_run() {
        let radio = Arc::new(FakeAdvertiser::default());
        let state = BleState::new(Box::new(NoScanner), Box::new(Arc::clone(&radio)));
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Off the air between the two, never two at once.
        assert_eq!(*radio.log.lock().unwrap(), vec!["start 05", "stop", "start 05"]);
        state.set_advertising(false, None).await;
    }
}
