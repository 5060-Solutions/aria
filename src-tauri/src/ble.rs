//! Bluetooth proximity for call handoff (docs/call-move.md, "Bluetooth").
//!
//! A phone of the same person advertises its rotating 16-byte token, and this
//! computer hears it. The sightings are kept for a short while and sent with
//! the next proximity report; the PBX decides whether the token is one of this
//! person's own devices, and nothing here ever says whose it is.
//!
//! The platform part (the scanner) is behind [`Scanner`]. This build ships no
//! scanner, so [`NoScanner`] is what runs: the switch in settings stays off and
//! nothing is heard. The advertisement format is not yet in the PBX contract
//! (see the PR body), so this module takes the payload as bytes and does not
//! decide which advertisement carries it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Bytes in one token (`HMAC-SHA256(...)[..16]` on the PBX).
pub const TOKEN_LEN: usize = 16;

/// How long a heard token is still offered in a report. The PBX marks two
/// devices nearby for two minutes after a match, so a token older than that
/// says nothing new.
pub const SIGHTING_TTL: Duration = Duration::from_secs(120);

/// Most tokens one report may carry (the PBX refuses more than 32).
pub const MAX_PER_REPORT: usize = 32;

/// Tokens held at once, whatever their age: a noisy room cannot grow the list.
const MAX_HELD: usize = 256;

/// One token heard, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    pub token: [u8; TOKEN_LEN],
    pub at: Instant,
}

/// The tokens heard lately, newest last, one entry per token.
#[derive(Debug, Default)]
pub struct SightingBuffer {
    held: VecDeque<Sighting>,
}

impl SightingBuffer {
    /// Note that `payload` was heard at `now`. A payload that is not exactly
    /// one token is ignored (returns false), as is any other advertisement.
    pub fn record(&mut self, payload: &[u8], now: Instant) -> bool {
        let Ok(token) = <[u8; TOKEN_LEN]>::try_from(payload) else {
            return false;
        };
        self.held.retain(|s| s.token != token);
        self.held.push_back(Sighting { token, at: now });
        while self.held.len() > MAX_HELD {
            self.held.pop_front();
        }
        true
    }

    /// Forget every token heard.
    pub fn clear(&mut self) {
        self.held.clear();
    }

    /// The tokens heard within [`SIGHTING_TTL`] of `now`, as lowercase hex,
    /// newest first and at most [`MAX_PER_REPORT`]. Older ones are dropped.
    pub fn current(&mut self, now: Instant) -> Vec<String> {
        self.held
            .retain(|s| now.saturating_duration_since(s.at) <= SIGHTING_TTL);
        self.held
            .iter()
            .rev()
            .take(MAX_PER_REPORT)
            .map(|s| s.token.iter().map(|b| format!("{b:02x}")).collect())
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BleError {
    /// This build or this machine has no Bluetooth scanner.
    Unavailable,
}

impl std::fmt::Display for BleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => write!(f, "Bluetooth is not available on this computer."),
        }
    }
}

/// Called with the service-data payload of each advertisement heard.
pub type OnAdvertisement = Box<dyn Fn(&[u8]) + Send + Sync>;

/// The platform's Bluetooth scanner. An implementation reports every
/// advertisement's payload to the callback while scanning; deciding what the
/// payload means is [`SightingBuffer::record`]'s job.
pub trait Scanner: Send + Sync {
    fn available(&self) -> bool;
    fn start(&self, on_advertisement: OnAdvertisement) -> Result<(), BleError>;
    fn stop(&self);
}

/// The scanner of a build that has none.
pub struct NoScanner;

impl Scanner for NoScanner {
    fn available(&self) -> bool {
        false
    }
    fn start(&self, _on_advertisement: OnAdvertisement) -> Result<(), BleError> {
        Err(BleError::Unavailable)
    }
    fn stop(&self) {}
}

/// What the app holds: the scanner, whether it runs, and what it has heard.
///
/// `listening` says whether reports are kept. It is only changed while the
/// `sightings` lock is held, and a report is only recorded under that lock, so
/// a report that arrives as scanning stops is dropped and never offered.
pub struct BleState {
    scanner: Box<dyn Scanner>,
    sightings: Arc<Mutex<SightingBuffer>>,
    listening: Arc<AtomicBool>,
    scanning: Mutex<bool>,
}

impl BleState {
    pub fn new(scanner: Box<dyn Scanner>) -> Self {
        Self {
            scanner,
            sightings: Arc::default(),
            listening: Arc::default(),
            scanning: Mutex::new(false),
        }
    }

    pub fn available(&self) -> bool {
        self.scanner.available()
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
            let started = self.scanner.start(Box::new(move |payload| {
                let now = Instant::now();
                let mut buf = sightings.lock().unwrap_or_else(|p| p.into_inner());
                if listening.load(Ordering::SeqCst) {
                    buf.record(payload, now);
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
        }
    }

    /// The tokens heard lately, as the proximity report carries them. Nothing
    /// is offered unless scanning is on.
    pub fn sightings(&self) -> Vec<String> {
        let mut buf = self.sightings.lock().unwrap_or_else(|p| p.into_inner());
        if !self.listening.load(Ordering::SeqCst) {
            return Vec::new();
        }
        buf.current(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(b: u8) -> [u8; TOKEN_LEN] {
        [b; TOKEN_LEN]
    }

    fn hex(b: u8) -> String {
        format!("{b:02x}").repeat(TOKEN_LEN)
    }

    #[test]
    fn a_token_heard_is_offered_as_lowercase_hex() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        assert!(buf.record(&token(0xab), t0));
        assert_eq!(buf.current(t0), vec!["ab".repeat(TOKEN_LEN)]);
    }

    #[test]
    fn a_payload_that_is_not_one_token_is_ignored() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        assert!(!buf.record(&[1; 15], t0));
        assert!(!buf.record(&[1; 17], t0));
        assert!(!buf.record(&[], t0));
        assert!(buf.current(t0).is_empty());
    }

    #[test]
    fn a_token_is_offered_once_however_often_it_is_heard() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(&token(1), t0);
        buf.record(&token(2), t0);
        buf.record(&token(1), t0 + Duration::from_secs(5));
        let got = buf.current(t0 + Duration::from_secs(5));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], hex(1), "the most recent sighting comes first");
    }

    #[test]
    fn a_token_older_than_the_ttl_is_dropped() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        buf.record(&token(1), t0);
        buf.record(&token(2), t0 + SIGHTING_TTL - Duration::from_secs(1));
        let now = t0 + SIGHTING_TTL + Duration::from_secs(1);
        assert_eq!(buf.current(now), vec![hex(2)]);
        assert_eq!(buf.current(now), vec![hex(2)], "dropping is kept");
    }

    #[test]
    fn a_report_carries_at_most_the_most_recent_tokens() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        for i in 0..(MAX_PER_REPORT as u8 + 5) {
            buf.record(&token(i), t0 + Duration::from_millis(u64::from(i)));
        }
        let got = buf.current(t0 + Duration::from_secs(1));
        assert_eq!(got.len(), MAX_PER_REPORT);
        assert_eq!(got[0], hex(MAX_PER_REPORT as u8 + 4));
    }

    #[test]
    fn the_buffer_holds_a_bounded_number_of_tokens() {
        let mut buf = SightingBuffer::default();
        let t0 = Instant::now();
        for i in 0..=(MAX_HELD as u32) {
            let mut t = [0u8; TOKEN_LEN];
            t[..4].copy_from_slice(&i.to_be_bytes());
            buf.record(&t, t0);
        }
        assert_eq!(buf.held.len(), MAX_HELD);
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
        fn start(&self, on_advertisement: OnAdvertisement) -> Result<(), BleError> {
            *self.starts.lock().unwrap() += 1;
            *self.callback.lock().unwrap() = Some(on_advertisement);
            Ok(())
        }
        fn stop(&self) {
            *self.stops.lock().unwrap() += 1;
        }
    }

    #[test]
    fn no_scanner_is_unavailable_and_hears_nothing() {
        let state = BleState::new(Box::new(NoScanner));
        assert!(!state.available());
        assert_eq!(state.set_scanning(true), Err(BleError::Unavailable));
        assert!(state.sightings().is_empty());
        assert_eq!(state.set_scanning(false), Ok(()), "stopping what never ran is fine");
    }

    #[test]
    fn an_advertisement_while_scanning_becomes_a_sighting() {
        let fake = Arc::new(FakeScanner::new());
        let state = BleState::new(Box::new(Arc::clone(&fake)));
        state.set_scanning(true).unwrap();
        let cb = fake.callback.lock().unwrap().take();
        // The callback is the scanner's; it is put back so the test can use it.
        let cb = cb.expect("a callback was registered");
        cb(&token(7));
        cb(&[0; 3]);
        assert_eq!(state.sightings(), vec![hex(7)]);
    }

    #[test]
    fn scanning_starts_and_stops_once_per_change() {
        let fake = Arc::new(FakeScanner::new());
        let state = BleState::new(Box::new(Arc::clone(&fake)));
        state.set_scanning(true).unwrap();
        state.set_scanning(true).unwrap();
        state.set_scanning(false).unwrap();
        state.set_scanning(false).unwrap();
        assert_eq!(*fake.starts.lock().unwrap(), 1);
        assert_eq!(*fake.stops.lock().unwrap(), 1);
    }

    #[test]
    fn nothing_is_offered_once_scanning_is_off() {
        let fake = Arc::new(FakeScanner::new());
        let state = BleState::new(Box::new(Arc::clone(&fake)));
        state.set_scanning(true).unwrap();
        let cb = fake.callback.lock().unwrap().take().expect("a callback was registered");
        cb(&token(7));
        assert_eq!(state.sightings(), vec![hex(7)]);
        state.set_scanning(false).unwrap();
        assert!(state.sightings().is_empty(), "a report after opting out carries no token");
    }

    #[test]
    fn stopping_clears_what_was_heard() {
        let fake = Arc::new(FakeScanner::new());
        let state = BleState::new(Box::new(Arc::clone(&fake)));
        state.set_scanning(true).unwrap();
        let cb = fake.callback.lock().unwrap().take().expect("a callback was registered");
        cb(&token(7));
        state.set_scanning(false).unwrap();
        assert!(state.sightings.lock().unwrap().held.is_empty(), "the buffer is emptied on stop");
        state.set_scanning(true).unwrap();
        assert!(state.sightings().is_empty(), "a token heard before the stop is not offered after a restart");
    }

    #[test]
    fn a_late_advertisement_after_stop_is_not_kept() {
        let fake = Arc::new(FakeScanner::new());
        let state = BleState::new(Box::new(Arc::clone(&fake)));
        state.set_scanning(true).unwrap();
        let cb = fake.callback.lock().unwrap().take().expect("a callback was registered");
        state.set_scanning(false).unwrap();
        cb(&token(9));
        assert!(state.sightings.lock().unwrap().held.is_empty(), "a scanner that reports after stop is ignored");
        assert!(state.sightings().is_empty());
    }
}
