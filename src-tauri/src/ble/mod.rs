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

mod report;
mod rotation;
mod token;

#[cfg(target_os = "linux")]
mod bluez;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod winrt;

pub use report::{ReportOutcome, Reporter};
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
        let previous = self
            .held
            .iter()
            .position(|s| s.token == token)
            .and_then(|i| self.held.remove(i));
        let (new, rssi) = match previous {
            Some(p) if now.saturating_duration_since(p.at) <= SIGHTING_TTL => {
                (false, p.rssi.max(rssi))
            }
            _ => (true, rssi),
        };
        self.held.push_back(Sighting {
            token,
            at: now,
            rssi,
        });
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
        self.held
            .retain(|s| now.saturating_duration_since(s.at) <= SIGHTING_TTL);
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

/// Why the OS will not let Bluetooth proximity run, as the settings screen
/// words it (the screen has a sentence for each; the OS's own text is only
/// logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
pub enum Problem {
    /// The person has not allowed Bluetooth for Aria.
    Permission,
    /// A policy (parental controls, device management) forbids it. Linux has
    /// no such state: BlueZ's access denials are a permission problem there.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Restricted,
    /// There is no Bluetooth adapter, or it is switched off.
    NoRadio,
    /// The OS refused for some other reason (macOS never says; Windows does).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Other,
}

/// The reason a Windows Bluetooth watcher or publisher stopped, from the
/// `BluetoothError` code it carries. `None` for success.
#[cfg(any(windows, test))]
pub fn problem_of_bluetooth_error(code: i32) -> Option<Problem> {
    match code {
        0 => None,
        // RadioNotAvailable, NotSupported, TransportNotSupported
        1 | 6 | 9 => Some(Problem::NoRadio),
        // DisabledByPolicy
        5 => Some(Problem::Restricted),
        // DisabledByUser, ConsentRequired
        7 | 8 => Some(Problem::Permission),
        _ => Some(Problem::Other),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BleError {
    /// This build or this machine has no Bluetooth for the role. Only the
    /// stand-ins of platforms without a backend say so.
    #[cfg_attr(
        any(target_os = "macos", windows, target_os = "linux"),
        allow(dead_code)
    )]
    Unavailable,
    /// The OS refused: permission not given, no radio, a policy.
    #[cfg_attr(
        not(any(target_os = "macos", windows, target_os = "linux")),
        allow(dead_code)
    )]
    Refused(Problem, String),
}

impl std::fmt::Display for BleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => write!(f, "Bluetooth is not available on this computer."),
            Self::Refused(_, why) => write!(f, "Bluetooth is not usable: {why}"),
        }
    }
}

/// What the settings screen shows of the Bluetooth radio: the last refusal of
/// each role (none while it works) and whether the PBX said the person has
/// opted out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BleStatus {
    pub scan_problem: Option<Problem>,
    pub advertising_problem: Option<Problem>,
    pub opted_out: bool,
}

/// Told whenever the [`BleStatus`] changes (the app emits an event).
pub type Notifier = Arc<dyn Fn(BleStatus) + Send + Sync>;

/// The status and who to tell of a change. Shared with the callbacks the
/// radio and the loops run, so they need no handle on [`BleState`].
#[derive(Default)]
struct StatusHub {
    status: Mutex<BleStatus>,
    notifier: Mutex<Option<Notifier>>,
}

impl StatusHub {
    fn get(&self) -> BleStatus {
        *self.status.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Change the status; tell the notifier only if something changed.
    fn update(&self, change: impl FnOnce(&mut BleStatus)) {
        let now = {
            let mut s = self.status.lock().unwrap_or_else(|p| p.into_inner());
            let before = *s;
            change(&mut s);
            if *s == before {
                return;
            }
            *s
        };
        if let Some(n) = self
            .notifier
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            n(now);
        }
    }
}

/// Called with each advertisement heard.
pub type OnAdvertisement = Box<dyn Fn(Advertisement) + Send + Sync>;

/// Called when the radio stops or resumes being usable while scanning (the
/// adapter switched off, permission taken away): `Some` with why, `None` once
/// it works again.
pub type OnProblem = Arc<dyn Fn(Option<Problem>) + Send + Sync>;

/// Holds the OS back from throttling this process while proximity is on (App
/// Nap on macOS would pause the timers that carry the reports).
pub trait Activity: Send + Sync {
    fn begin(&self, reason: &str);
    fn end(&self);
}

/// The activity of a platform that does not throttle a background process.
pub struct NoActivity;

impl Activity for NoActivity {
    fn begin(&self, _reason: &str) {}
    fn end(&self) {}
}

/// The platform's Bluetooth scanner. An implementation filters on the service
/// UUID where the OS allows, allows duplicates, and reports every
/// advertisement to the callback while scanning; what it means is
/// [`Advertisement::token`]'s job. It asks the OS for permission in `start`
/// and never before.
pub trait Scanner: Send + Sync {
    fn available(&self) -> bool;
    fn start(
        &self,
        on_advertisement: OnAdvertisement,
        on_problem: OnProblem,
    ) -> Result<(), BleError>;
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
    /// Whether the advertisement started is no longer on the air because the
    /// stack gave up on it (Windows reports a publisher "Aborted" some time
    /// after `start` returned). Asked at every step of the rotation.
    fn failure(&self) -> Option<Problem> {
        None
    }
}

/// The scanner of a build that has none.
#[cfg(any(not(any(target_os = "macos", windows, target_os = "linux")), test))]
pub struct NoScanner;

#[cfg(any(not(any(target_os = "macos", windows, target_os = "linux")), test))]
impl Scanner for NoScanner {
    fn available(&self) -> bool {
        false
    }
    fn start(
        &self,
        _on_advertisement: OnAdvertisement,
        _on_problem: OnProblem,
    ) -> Result<(), BleError> {
        Err(BleError::Unavailable)
    }
    fn stop(&self) {}
}

/// The advertiser of a build that has none.
#[cfg(any(not(any(target_os = "macos", windows, target_os = "linux")), test))]
pub struct NoAdvertiser;

#[cfg(any(not(any(target_os = "macos", windows, target_os = "linux")), test))]
impl Advertiser for NoAdvertiser {
    fn available(&self) -> bool {
        false
    }
    fn start(&self, _token: Token) -> Result<(), BleError> {
        Err(BleError::Unavailable)
    }
    fn stop(&self) {}
}

/// The activity hold this platform has.
pub fn platform_activity() -> Box<dyn Activity> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::AppNapHold::new())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(NoActivity)
    }
}

/// The scanner and advertiser this platform has.
pub fn platform() -> (Box<dyn Scanner>, Box<dyn Advertiser>) {
    #[cfg(target_os = "macos")]
    {
        (
            Box::new(macos::MacScanner::new()),
            Box::new(macos::MacAdvertiser::new()),
        )
    }
    #[cfg(windows)]
    {
        (
            Box::new(winrt::WinScanner::new()),
            Box::new(winrt::WinAdvertiser::new()),
        )
    }
    #[cfg(target_os = "linux")]
    {
        (
            Box::new(bluez::BluezScanner::new()),
            Box::new(bluez::BluezAdvertiser::new()),
        )
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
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
    activity: Box<dyn Activity>,
    activity_held: AtomicBool,
    hub: Arc<StatusHub>,
    sightings: Arc<Mutex<SightingBuffer>>,
    listening: Arc<AtomicBool>,
    scanning: Mutex<bool>,
    last_report: Mutex<Option<Instant>>,
    advertising: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    reporting: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Which loop found out the person opted out, so it is not asked to stop
/// itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caller {
    Rotation,
    Reports,
}

impl BleState {
    pub fn new(scanner: Box<dyn Scanner>, advertiser: Box<dyn Advertiser>) -> Self {
        Self {
            scanner,
            advertiser: Arc::from(advertiser),
            activity: Box::new(NoActivity),
            activity_held: AtomicBool::new(false),
            hub: Arc::default(),
            sightings: Arc::default(),
            listening: Arc::default(),
            scanning: Mutex::new(false),
            last_report: Mutex::new(None),
            advertising: tokio::sync::Mutex::new(None),
            reporting: tokio::sync::Mutex::new(None),
        }
    }

    /// Hold the OS back from throttling the process while reports run.
    pub fn with_activity(mut self, activity: Box<dyn Activity>) -> Self {
        self.activity = activity;
        self
    }

    /// Be told whenever [`BleStatus`] changes.
    pub fn set_notifier(&self, notifier: Notifier) {
        *self.hub.notifier.lock().unwrap_or_else(|p| p.into_inner()) = Some(notifier);
    }

    /// What the settings screen shows of the radio.
    pub fn status(&self) -> BleStatus {
        self.hub.get()
    }

    /// Whether this build and machine can do Bluetooth proximity at all.
    pub fn available(&self) -> bool {
        self.scanner.available() && self.advertiser.available()
    }

    /// Start or stop scanning. Starting twice, or stopping when not scanning,
    /// does nothing more. An OS refusal is returned and also kept in the
    /// status for the settings screen.
    pub fn set_scanning(&self, on: bool) -> Result<(), BleError> {
        let mut scanning = self.scanning.lock().unwrap_or_else(|p| p.into_inner());
        if on == *scanning {
            return Ok(());
        }
        if on {
            self.set_listening(true);
            let sightings = Arc::clone(&self.sightings);
            let listening = Arc::clone(&self.listening);
            let hub = Arc::clone(&self.hub);
            let started = self.scanner.start(
                Box::new(move |ad| {
                    let Some(token) = ad.token() else { return };
                    let now = Instant::now();
                    let mut buf = sightings.lock().unwrap_or_else(|p| p.into_inner());
                    if listening.load(Ordering::SeqCst) {
                        buf.record(token, ad.rssi, now);
                    }
                }),
                Arc::new(move |p| hub.update(|s| s.scan_problem = p)),
            );
            if let Err(e) = started {
                self.set_listening(false);
                if let BleError::Refused(p, _) = &e {
                    let p = *p;
                    self.hub.update(|s| s.scan_problem = Some(p));
                }
                return Err(e);
            }
            // Turned on again: a refusal or an opt-out seen before is over.
            self.hub.update(|s| {
                s.scan_problem = None;
                s.opted_out = false;
            });
            *scanning = true;
        } else {
            // Stop keeping reports and forget what was heard before the
            // scanner is told to stop, so nothing heard lingers past opt-out.
            self.set_listening(false);
            self.scanner.stop();
            *scanning = false;
            self.hub.update(|s| s.scan_problem = None);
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
    /// then sends its network part alone, which is never throttled). Reading
    /// does not use up the gap: the caller says [`BleState::mark_reported`]
    /// once the PBX took the report.
    pub fn sightings(&self) -> Vec<Seen> {
        self.sightings_at(Instant::now())
    }

    fn sightings_at(&self, now: Instant) -> Vec<Seen> {
        let mut buf = self.sightings.lock().unwrap_or_else(|p| p.into_inner());
        if !self.listening.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let last = self.last_report.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| now.saturating_duration_since(t) < MIN_REPORT_GAP) {
            return Vec::new();
        }
        buf.current(now)
    }

    /// A report that carried tokens reached the PBX: no more tokens for
    /// [`MIN_REPORT_GAP`]. A report that failed does not call this, so the
    /// same tokens are offered again.
    pub fn mark_reported(&self) {
        self.mark_reported_at(Instant::now());
    }

    fn mark_reported_at(&self, now: Instant) {
        let _buf = self.sightings.lock().unwrap_or_else(|p| p.into_inner());
        if self.listening.load(Ordering::SeqCst) {
            *self.last_report.lock().unwrap_or_else(|p| p.into_inner()) = Some(now);
        }
    }

    /// Start or stop advertising this device's token, fetched from `source`
    /// and rotated as the contract says. Starting while on replaces the
    /// previous run (a changed account, say).
    pub async fn set_advertising(self: &Arc<Self>, on: bool, source: Option<Arc<dyn TokenSource>>) {
        let mut task = self.advertising.lock().await;
        if let Some(handle) = task.take() {
            handle.abort();
            // Wait for it to be gone so it cannot touch the radio after the
            // stop below.
            let _ = handle.await;
            self.advertiser.stop();
        }
        self.hub.update(|s| s.advertising_problem = None);
        if !on {
            return;
        }
        let Some(source) = source else { return };
        let advertiser = Arc::clone(&self.advertiser);
        let me = Arc::clone(self);
        *task = Some(tokio::spawn(async move {
            let hub = Arc::clone(&me.hub);
            let end = rotation::run(
                Rotator::default(),
                source,
                advertiser,
                rotation::unix_now,
                move |p| {
                    hub.update(|s| s.advertising_problem = p);
                },
            )
            .await;
            if end == rotation::RunEnd::OptedOut {
                me.opted_out(Caller::Rotation).await;
            }
        }));
    }

    /// Start or stop sending reports (the network hash and the tokens heard)
    /// from here, on a timer of this process rather than the window's, so the
    /// PBX hears at least once a minute whether or not the window is showing.
    /// While on, the OS is asked not to throttle the process.
    pub async fn set_reporting(self: &Arc<Self>, on: bool, reporter: Option<Arc<dyn Reporter>>) {
        let mut task = self.reporting.lock().await;
        if let Some(handle) = task.take() {
            handle.abort();
            let _ = handle.await;
        }
        self.release_activity();
        if !on {
            return;
        }
        let Some(reporter) = reporter else { return };
        self.hold_activity();
        let me = Arc::clone(self);
        *task = Some(tokio::spawn(report::run(
            me,
            reporter,
            Instant::now,
            report::REPORT_TICK,
        )));
    }

    fn hold_activity(&self) {
        if !self.activity_held.swap(true, Ordering::SeqCst) {
            self.activity
                .begin("Bluetooth proximity reports to the PBX");
        }
    }

    fn release_activity(&self) {
        if self.activity_held.swap(false, Ordering::SeqCst) {
            self.activity.end();
        }
    }

    /// The PBX says the person opted out (403): stop everything now, without
    /// waiting for the settings to be read again.
    async fn opted_out(&self, caller: Caller) {
        self.hub.update(|s| s.opted_out = true);
        let _ = self.set_scanning(false);
        if caller != Caller::Reports {
            if let Some(handle) = self.reporting.lock().await.take() {
                handle.abort();
            }
        }
        self.release_activity();
        if caller != Caller::Rotation {
            if let Some(handle) = self.advertising.lock().await.take() {
                handle.abort();
                let _ = handle.await;
            }
        }
        self.advertiser.stop();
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
            vec![Seen {
                token: hex(0xab),
                age_secs: 7,
                rssi: Some(-62)
            }]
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
        assert!(
            !buf.record(token(1), None, t0 + secs(5)),
            "heard again is not new"
        );
        let got = buf.current(t0 + secs(5));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].token, hex(1), "the most recent sighting comes first");
        assert_eq!(
            got[0].age_secs, 0,
            "its age counts from the last time it was heard"
        );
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
        let seen = Seen {
            token: hex(1),
            age_secs: 7,
            rssi: Some(-62),
        };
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
            Self {
                starts: Mutex::new(0),
                stops: Mutex::new(0),
                callback: Mutex::new(None),
            }
        }
    }

    impl Scanner for Arc<FakeScanner> {
        fn available(&self) -> bool {
            true
        }
        fn start(
            &self,
            on_advertisement: OnAdvertisement,
            _on_problem: OnProblem,
        ) -> Result<(), BleError> {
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
        abort: Mutex<Option<Problem>>,
    }

    impl Advertiser for Arc<FakeAdvertiser> {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, token: Token) -> Result<(), BleError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("start {}", &token.to_hex()[..2]));
            Ok(())
        }
        fn stop(&self) {
            self.log.lock().unwrap().push("stop".into());
            *self.abort.lock().unwrap() = None;
        }
        fn failure(&self) -> Option<Problem> {
            *self.abort.lock().unwrap()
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
        assert_eq!(
            state.set_scanning(false),
            Ok(()),
            "stopping what never ran is fine"
        );
    }

    #[test]
    fn an_advertisement_while_scanning_becomes_a_sighting() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        // Another service, and a payload of an unknown version, are not ours.
        feed(
            &fake,
            Advertisement {
                service_uuids: vec![uuid::Uuid::from_u128(1)],
                ..Default::default()
            },
        );
        let mut v2 = token(8).payload();
        v2[0] = 2;
        feed(
            &fake,
            Advertisement {
                service_data: vec![(SERVICE_UUID, v2.to_vec())],
                ..Default::default()
            },
        );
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
            Advertisement {
                service_uuids: vec![SERVICE_UUID, token(7).to_uuid()],
                rssi: Some(-50),
                ..Default::default()
            },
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
        assert!(
            state.sightings().is_empty(),
            "a report after opting out carries no token"
        );
    }

    #[test]
    fn stopping_clears_what_was_heard() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        state.set_scanning(false).unwrap();
        assert!(
            state.sightings.lock().unwrap().held.is_empty(),
            "the buffer is emptied on stop"
        );
        state.set_scanning(true).unwrap();
        assert!(
            state.sightings().is_empty(),
            "a token heard before the stop is not offered after a restart"
        );
    }

    #[test]
    fn a_late_advertisement_after_stop_is_not_kept() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        // The scanner's callback outlives the stop, as a delayed OS delivery would.
        let held = fake
            .callback
            .lock()
            .unwrap()
            .take()
            .expect("a callback was registered");
        state.set_scanning(false).unwrap();
        held(ad(9, -60));
        assert!(
            state.sightings.lock().unwrap().held.is_empty(),
            "a scanner that reports after stop is ignored"
        );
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
        state.mark_reported_at(t0);
        assert!(
            state.sightings_at(t0 + secs(3)).is_empty(),
            "too soon: the report goes without tokens"
        );
        assert!(state
            .sightings_at(t0 + Duration::from_millis(9_999))
            .is_empty());
        assert_eq!(state.sightings_at(t0 + secs(10)).len(), 1);
    }

    #[test]
    fn reading_the_sightings_does_not_use_up_the_gap_a_failed_post_leaves_them_due() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        let t0 = Instant::now();
        assert_eq!(state.sightings_at(t0).len(), 1);
        // The post failed, so nothing was marked: the next read has them again.
        assert_eq!(state.sightings_at(t0 + secs(1)).len(), 1);
    }

    #[test]
    fn a_report_with_nothing_to_say_does_not_use_up_the_gap() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        let t0 = Instant::now();
        assert!(state.sightings_at(t0).is_empty());
        feed(&fake, ad(7, -60));
        assert_eq!(
            state.sightings_at(t0 + secs(1)).len(),
            1,
            "a token heard first is reported at once"
        );
    }

    #[test]
    fn opting_out_and_in_again_starts_the_gap_afresh() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        let t0 = Instant::now();
        state.mark_reported_at(t0);
        state.set_scanning(false).unwrap();
        state.set_scanning(true).unwrap();
        feed(&fake, ad(7, -60));
        assert_eq!(state.sightings_at(t0 + secs(1)).len(), 1);
    }

    #[test]
    fn a_marked_report_after_scanning_stopped_is_ignored() {
        let fake = Arc::new(FakeScanner::new());
        let state = state(&fake);
        state.set_scanning(true).unwrap();
        state.set_scanning(false).unwrap();
        state.mark_reported_at(Instant::now());
        assert!(state.last_report.lock().unwrap().is_none());
    }

    /// A scanner the OS refuses, as a denied permission or a missing radio does.
    struct Refusing(Problem);

    impl Scanner for Refusing {
        fn available(&self) -> bool {
            true
        }
        fn start(&self, _: OnAdvertisement, _: OnProblem) -> Result<(), BleError> {
            Err(BleError::Refused(self.0, "no".into()))
        }
        fn stop(&self) {}
    }

    fn told(state: &BleState) -> Arc<Mutex<Vec<BleStatus>>> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        state.set_notifier(Arc::new(move |s| sink.lock().unwrap().push(s)));
        log
    }

    #[test]
    fn an_os_refusal_of_scanning_reaches_the_status_and_the_notifier() {
        for problem in [Problem::Permission, Problem::NoRadio, Problem::Restricted] {
            let state = BleState::new(Box::new(Refusing(problem)), Box::new(NoAdvertiser));
            let log = told(&state);
            assert_eq!(
                state.set_scanning(true),
                Err(BleError::Refused(problem, "no".into()))
            );
            assert_eq!(state.status().scan_problem, Some(problem));
            assert_eq!(log.lock().unwrap().len(), 1, "the settings screen is told");
        }
    }

    #[test]
    fn a_refusal_is_cleared_when_scanning_is_turned_off_or_works() {
        let state = BleState::new(
            Box::new(Refusing(Problem::Permission)),
            Box::new(NoAdvertiser),
        );
        let _ = state.set_scanning(true);
        assert_eq!(state.status().scan_problem, Some(Problem::Permission));
        // Turned off, there is nothing to complain of.
        *state.scanning.lock().unwrap() = true;
        state.set_scanning(false).unwrap();
        assert_eq!(state.status().scan_problem, None);
        let fake = Arc::new(FakeScanner::new());
        let ok = self::state(&fake);
        ok.hub.update(|s| s.scan_problem = Some(Problem::NoRadio));
        ok.set_scanning(true).unwrap();
        assert_eq!(
            ok.status().scan_problem,
            None,
            "started, so the old refusal is over"
        );
    }

    #[test]
    fn a_radio_that_goes_away_while_scanning_is_reported_by_the_scanner() {
        struct Radio(Mutex<Option<OnProblem>>);
        impl Scanner for Arc<Radio> {
            fn available(&self) -> bool {
                true
            }
            fn start(&self, _: OnAdvertisement, on_problem: OnProblem) -> Result<(), BleError> {
                *self.0.lock().unwrap() = Some(on_problem);
                Ok(())
            }
            fn stop(&self) {}
        }
        let radio = Arc::new(Radio(Mutex::new(None)));
        let state = BleState::new(Box::new(Arc::clone(&radio)), Box::new(NoAdvertiser));
        state.set_scanning(true).unwrap();
        let on_problem = radio.0.lock().unwrap().clone().unwrap();
        on_problem(Some(Problem::NoRadio));
        assert_eq!(state.status().scan_problem, Some(Problem::NoRadio));
        on_problem(None);
        assert_eq!(state.status().scan_problem, None);
    }

    #[test]
    fn the_status_serializes_as_the_settings_screen_reads_it() {
        let status = BleStatus {
            scan_problem: Some(Problem::NoRadio),
            advertising_problem: None,
            opted_out: true,
        };
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({ "scanProblem": "noRadio", "advertisingProblem": null, "optedOut": true })
        );
    }

    #[test]
    fn windows_bluetooth_errors_map_to_what_the_person_can_do() {
        assert_eq!(problem_of_bluetooth_error(0), None);
        assert_eq!(problem_of_bluetooth_error(1), Some(Problem::NoRadio));
        assert_eq!(problem_of_bluetooth_error(5), Some(Problem::Restricted));
        assert_eq!(problem_of_bluetooth_error(7), Some(Problem::Permission));
        assert_eq!(problem_of_bluetooth_error(4), Some(Problem::Other));
    }

    #[derive(Default)]
    struct FakeActivity(Mutex<Vec<String>>);

    impl Activity for Arc<FakeActivity> {
        fn begin(&self, reason: &str) {
            self.0
                .lock()
                .unwrap()
                .push(format!("begin {}", !reason.is_empty()));
        }
        fn end(&self) {
            self.0.lock().unwrap().push("end".into());
        }
    }

    struct Nothing;

    impl Reporter for Nothing {
        fn report(
            &self,
            _: Vec<Seen>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ReportOutcome> + Send + '_>>
        {
            Box::pin(async { ReportOutcome::Sent })
        }
    }

    #[tokio::test]
    async fn the_os_is_kept_from_napping_the_process_only_while_reports_run() {
        let hold = Arc::new(FakeActivity::default());
        let state = Arc::new(
            BleState::new(Box::new(NoScanner), Box::new(NoAdvertiser))
                .with_activity(Box::new(Arc::clone(&hold))),
        );
        state.set_reporting(true, Some(Arc::new(Nothing))).await;
        state.set_reporting(true, Some(Arc::new(Nothing))).await;
        assert_eq!(
            *hold.0.lock().unwrap(),
            vec!["begin true", "end", "begin true"],
            "a replaced run is one hold"
        );
        state.set_reporting(false, None).await;
        state.set_reporting(false, None).await;
        assert_eq!(
            hold.0.lock().unwrap().last().map(String::as_str),
            Some("end")
        );
        assert_eq!(
            hold.0.lock().unwrap().len(),
            4,
            "turning it off again is quiet"
        );
    }

    #[tokio::test]
    async fn reporting_without_a_reporter_holds_nothing() {
        let hold = Arc::new(FakeActivity::default());
        let state = Arc::new(
            BleState::new(Box::new(NoScanner), Box::new(NoAdvertiser))
                .with_activity(Box::new(Arc::clone(&hold))),
        );
        state.set_reporting(true, None).await;
        assert!(hold.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_opt_out_found_by_the_token_fetch_stops_scanning_and_reports_at_once() {
        let fake = Arc::new(FakeScanner::new());
        let hold = Arc::new(FakeActivity::default());
        let radio = Arc::new(FakeAdvertiser::default());
        let state = Arc::new(
            BleState::new(Box::new(Arc::clone(&fake)), Box::new(Arc::clone(&radio)))
                .with_activity(Box::new(Arc::clone(&hold))),
        );
        state.set_scanning(true).unwrap();
        state.set_reporting(true, Some(Arc::new(Nothing))).await;
        let opted_out: Arc<dyn TokenSource> =
            Arc::new(Issuer(Mutex::new(vec![FetchResult::OptedOut])));
        state.set_advertising(true, Some(opted_out)).await;
        tokio::time::timeout(secs(5), async {
            while !state.status().opted_out {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the 403 is acted on at once");
        assert_eq!(*fake.stops.lock().unwrap(), 1, "scanning stopped");
        assert!(!*state.scanning.lock().unwrap());
        assert_eq!(
            hold.0.lock().unwrap().last().map(String::as_str),
            Some("end"),
            "reports stopped"
        );
        assert!(state.sightings().is_empty());
    }

    #[tokio::test]
    async fn an_advertisement_the_stack_aborts_reaches_the_status() {
        let radio = Arc::new(FakeAdvertiser::default());
        *radio.abort.lock().unwrap() = None;
        let state = Arc::new(BleState::new(
            Box::new(NoScanner),
            Box::new(Arc::clone(&radio)),
        ));
        let log = told(&state);
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        *radio.abort.lock().unwrap() = Some(Problem::Other);
        tokio::time::timeout(secs(10), async {
            while state.status().advertising_problem.is_none() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the abort is seen at the next look");
        assert_eq!(state.status().advertising_problem, Some(Problem::Other));
        assert!(!log.lock().unwrap().is_empty());
        state.set_advertising(false, None).await;
        assert_eq!(
            state.status().advertising_problem,
            None,
            "off, so nothing to complain of"
        );
    }

    struct Issuer(Mutex<Vec<FetchResult>>);

    impl TokenSource for Issuer {
        fn fetch(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = FetchResult> + Send + '_>> {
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
        let state = Arc::new(BleState::new(
            Box::new(NoScanner),
            Box::new(Arc::clone(&radio)),
        ));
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
        let state = Arc::new(BleState::new(
            Box::new(NoScanner),
            Box::new(Arc::clone(&radio)),
        ));
        state.set_advertising(true, None).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(radio.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn starting_again_replaces_the_run() {
        let radio = Arc::new(FakeAdvertiser::default());
        let state = Arc::new(BleState::new(
            Box::new(NoScanner),
            Box::new(Arc::clone(&radio)),
        ));
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.set_advertising(true, Some(issuer(600))).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Off the air between the two, never two at once.
        assert_eq!(
            *radio.log.lock().unwrap(),
            vec!["start 05", "stop", "start 05"]
        );
        state.set_advertising(false, None).await;
    }
}
