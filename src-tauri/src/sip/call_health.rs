//! In-call health: the live figures behind the call screen's quality
//! indicator and its stats panel, the same ones the phones show.
//!
//! The media engine measures each packet (loss that ignores stream restarts,
//! recent loss, jitter, the time since the last packet), the send side (late
//! wake-ups of the 20 ms send grid, microphone samples the device skipped)
//! and reads the far end's RTCP reports (its view of our stream and the round
//! trip). This module adds what needs a clock between reads: packets per
//! second, this process's CPU use, whether the computer is too busy for clean
//! audio, and an estimated MOS with a good/fair/poor rating.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rtp_engine::{CodecType, RtpStats};

/// The good/fair/poor rating on the call screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CallQuality {
    Good,
    Fair,
    Poor,
    Unknown,
}

/// What the stats panel shows for one call. Mirrors the phones' `CallStats`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallHealth {
    pub call_id: String,
    pub codec: String,
    pub clock_rate: u32,
    pub encrypted: bool,
    pub on_hold: bool,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// Over the last few seconds; `None` until reads span a second.
    pub sent_per_second: Option<f64>,
    pub received_per_second: Option<f64>,
    /// Incoming loss over the whole call (stream restarts are not loss).
    pub packets_expected: u64,
    pub packets_lost: u64,
    pub loss_percent: f64,
    /// Incoming loss over the last ten seconds or so.
    pub recent_loss_percent: f64,
    pub jitter_ms: f64,
    /// `None` until the first packet arrives.
    pub ms_since_last_packet: Option<u64>,
    /// From the far end's RTCP reports, when it sends them.
    pub rtt_ms: Option<f64>,
    /// How the far end says our audio reaches it: its loss of our packets
    /// since its previous report, and their jitter.
    pub remote_loss_percent: Option<f64>,
    pub remote_jitter_ms: Option<f64>,
    /// Where our media goes (the learned address when symmetric RTP moved
    /// it), and our RTP port.
    pub remote_address: String,
    pub local_port: u16,
    pub mos: Option<f64>,
    pub quality: CallQuality,
    /// 20 ms frames of microphone audio the device skipped.
    pub mic_gaps: u64,
    /// 20 ms send slots the send thread woke late for.
    pub late_sends: u64,
    /// This process's CPU use, in percent of one core; `None` until a second
    /// of readings.
    pub cpu_percent: Option<f64>,
    /// At least one late send a second over the last few seconds: the
    /// computer is too busy for clean audio.
    pub heavy_load: bool,
    pub duration_secs: Option<u64>,
}

/// What a call contributes to [`CallHealth`] besides its media stats.
pub struct CallFacts<'a> {
    pub call_id: &'a str,
    pub codec: CodecType,
    pub encrypted: bool,
    pub on_hold: bool,
    pub remote_address: String,
    pub local_port: u16,
    pub duration_secs: Option<u64>,
    /// How long the call has been answered, in ms; `None` before then. The
    /// media session can start earlier, on a 183 with silent early media.
    pub ms_since_connect: Option<u64>,
}

/// A far-end RTCP report older than this no longer describes the call: the
/// far end stopped reporting.
const REMOTE_REPORT_STALE_MS: u64 = 30_000;

// ── Rates between reads ────────────────────────────────────────────────────

const RATE_WINDOW: Duration = Duration::from_secs(5);
const RATE_MIN_SPAN: Duration = Duration::from_secs(1);

/// Late send slots per second, over the rate window, from which the
/// computer counts as too busy for clean audio (one frame in fifty).
const HEAVY_LOAD_LATE_PER_SECOND: f64 = 1.0;

type Samples<const N: usize> = VecDeque<(Instant, [u64; N])>;

/// Record `values` (cumulative counters) at `now` and return each one's
/// rate per second against the oldest sample in the window: `None` until
/// the window spans at least a second. A counter that went backward (the
/// call's media restarted) starts the window afresh.
fn rate_from_samples<const N: usize>(
    samples: &mut Samples<N>,
    now: Instant,
    values: [u64; N],
) -> Option<[f64; N]> {
    if samples
        .back()
        .is_some_and(|(_, last)| last.iter().zip(values).any(|(old, new)| new < *old))
    {
        samples.clear();
    }
    while samples
        .front()
        .is_some_and(|(at, _)| now.saturating_duration_since(*at) > RATE_WINDOW)
    {
        samples.pop_front();
    }
    let rates = samples.front().and_then(|(at, old)| {
        let span = now.saturating_duration_since(*at);
        (span >= RATE_MIN_SPAN).then(|| {
            let secs = span.as_secs_f64();
            std::array::from_fn(|i| values[i].saturating_sub(old[i]) as f64 / secs)
        })
    });
    // At most one sample per 250 ms, so many readers do not grow it.
    let fresh = samples
        .back()
        .is_none_or(|(at, _)| now.saturating_duration_since(*at) >= Duration::from_millis(250));
    if fresh {
        samples.push_back((now, values));
    }
    rates
}

/// Per-call samples for the packet and late-send rates, and the process's
/// CPU samples.
#[derive(Default)]
struct Samplers {
    calls: HashMap<String, Samples<3>>,
    cpu: Samples<1>,
}

static SAMPLERS: LazyLock<Mutex<Samplers>> = LazyLock::new(Mutex::default);

fn samplers() -> MutexGuard<'static, Samplers> {
    SAMPLERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Forget the samples of calls that are no longer up.
pub fn retain_calls(live: &[&str]) {
    samplers().calls.retain(|id, _| live.contains(&id.as_str()));
}

// ── CPU ────────────────────────────────────────────────────────────────────

/// CPU time this process has used, user and system, in microseconds.
#[cfg(unix)]
fn process_cpu_us() -> Option<u64> {
    // SAFETY: getrusage only writes the struct it is given.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let us = |t: libc::timeval| {
        u64::try_from(t.tv_sec).unwrap_or(0) * 1_000_000 + u64::try_from(t.tv_usec).unwrap_or(0)
    };
    Some(us(usage.ru_utime) + us(usage.ru_stime))
}

/// CPU time this process has used, kernel and user, in microseconds.
#[cfg(windows)]
fn process_cpu_us() -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the pseudo-handle of the current process needs no closing, and
    // GetProcessTimes only writes the four structs it is given.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
        .ok()?;
    }
    // FILETIME counts 100 ns intervals.
    let hundred_ns = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some((hundred_ns(kernel) + hundred_ns(user)) / 10)
}

#[cfg(not(any(unix, windows)))]
fn process_cpu_us() -> Option<u64> {
    None
}

// ── Estimated MOS ──────────────────────────────────────────────────────────

/// Below this many expected packets (one second of 20 ms audio) there is too
/// little to judge the call by.
const MIN_PACKETS_FOR_MOS: u64 = 50;

/// No audio at all this long into a live, unheld call is reported as poor.
const SILENCE_IS_POOR: Duration = Duration::from_secs(3);

/// Equipment impairment `Ie` and packet-loss robustness `Bpl` of a codec
/// (ITU-T G.113 Appendix I where it has an entry), the same figures the
/// phones use: every codec gets G.113's "random loss, no PLC" robustness
/// (`Bpl` 4.3), so the estimate errs on the side of calling loss audible.
/// G.729's `Ie` is G.113's 11. Opus has no G.113 entry; it is given G.711's
/// quality, an assumption rather than a published figure.
fn codec_impairment(codec: CodecType) -> (f64, f64) {
    const NO_PLC_BPL: f64 = 4.3;
    match codec {
        CodecType::G729 => (11.0, NO_PLC_BPL),
        _ => (0.0, NO_PLC_BPL),
    }
}

/// Estimated MOS (1.0 to 4.5) from a simplified ITU-T G.107 E-model:
/// `R = 93.2 - Id - Ie_eff`, `Id` from the one-way delay by Cole and
/// Rosenbluth's fit, and `Ie_eff = Ie + (95 - Ie) * loss / (loss + Bpl)`.
/// The one-way delay is `rtt/2 + 20 ms` of packetization plus `2 * jitter`
/// (a rule of thumb for what absorbing jitter costs). With the round trip
/// unknown, network delay counts as zero, so the estimate is optimistic on
/// a long path.
pub fn estimate_mos(
    codec: CodecType,
    loss_percent: f64,
    jitter_ms: f64,
    rtt_ms: Option<f64>,
) -> f64 {
    let loss = loss_percent.clamp(0.0, 100.0);
    let delay = rtt_ms.unwrap_or(0.0).max(0.0) / 2.0 + 2.0 * jitter_ms.max(0.0) + 20.0;
    let id = 0.024 * delay
        + if delay > 177.3 {
            0.11 * (delay - 177.3)
        } else {
            0.0
        };
    let (ie, bpl) = codec_impairment(codec);
    let ie_eff = ie + (95.0 - ie) * loss / (loss + bpl);
    mos_from_r(93.2 - id - ie_eff)
}

/// G.107 Annex B: R factor to MOS.
fn mos_from_r(r: f64) -> f64 {
    if r <= 0.0 {
        1.0
    } else if r >= 100.0 {
        4.5
    } else {
        1.0 + 0.035 * r + 7.0e-6 * r * (r - 60.0) * (100.0 - r)
    }
}

pub fn rate(mos: f64) -> CallQuality {
    if mos >= 4.0 {
        CallQuality::Good
    } else if mos >= 3.6 {
        CallQuality::Fair
    } else {
        CallQuality::Poor
    }
}

/// The MOS and rating of a call. No MOS while held, before a second of
/// audio, or while the far end has paused sending (its hold, silence
/// suppression, DTX): unknown, not poor, since that is not a bad network.
/// Poor only when no audio at all has arrived 3 s into the call.
pub fn assess(
    codec: CodecType,
    rx: &rtp_engine::RxQualitySnapshot,
    rtt_ms: Option<f64>,
    on_hold: bool,
) -> (Option<f64>, CallQuality) {
    if on_hold {
        return (None, CallQuality::Unknown);
    }
    let silence = SILENCE_IS_POOR.as_millis() as u64;
    match rx.ms_since_last_packet {
        None if rx.ms_since_start >= silence => return (None, CallQuality::Poor),
        Some(ms) if ms >= silence => return (None, CallQuality::Unknown),
        _ => {}
    }
    // Rate on the last few seconds once there are enough of them, so a bad
    // patch early on does not color the rest of the call.
    let loss = if rx.recent_expected >= MIN_PACKETS_FOR_MOS {
        rx.recent_loss_percent()
    } else if rx.packets_expected >= MIN_PACKETS_FOR_MOS {
        rx.loss_percent()
    } else {
        return (None, CallQuality::Unknown);
    };
    let mos = estimate_mos(codec, loss, rx.jitter_ms, rtt_ms);
    (Some(mos), rate(mos))
}

// ── Putting it together ────────────────────────────────────────────────────

/// A call's health from its media stats, read now.
pub fn call_health(facts: CallFacts<'_>, stats: &RtpStats) -> CallHealth {
    let now = Instant::now();
    let (rates, cpu_percent) = {
        let mut s = samplers();
        let rates = rate_from_samples(
            s.calls.entry(facts.call_id.to_owned()).or_default(),
            now,
            [
                stats.packets_sent,
                stats.packets_received,
                stats.tx.late_sends,
            ],
        );
        // CPU microseconds per second, as a percentage of one core. A failed
        // read adds no sample, so it cannot make the next rate look huge.
        let cpu_percent = process_cpu_us().and_then(|cpu_us| {
            rate_from_samples(&mut s.cpu, now, [cpu_us]).map(|[per_second]| per_second / 10_000.0)
        });
        (rates, cpu_percent)
    };
    from_parts(facts, stats, rates, cpu_percent)
}

fn from_parts(
    facts: CallFacts<'_>,
    stats: &RtpStats,
    rates: Option<[f64; 3]>,
    cpu_percent: Option<f64>,
) -> CallHealth {
    let q = &stats.quality;
    let remote = stats
        .remote
        .as_ref()
        .filter(|r| r.age_ms < REMOTE_REPORT_STALE_MS);
    let rtt_ms = remote.and_then(|r| r.rtt_ms);
    // "No audio 3 s into the call" counts from the answer, not from a
    // session that may have started on a silent 183.
    let rated = rtp_engine::RxQualitySnapshot {
        ms_since_start: q.ms_since_start.min(facts.ms_since_connect.unwrap_or(0)),
        ..q.clone()
    };
    let (mos, quality) = assess(facts.codec, &rated, rtt_ms, facts.on_hold);
    CallHealth {
        call_id: facts.call_id.to_owned(),
        codec: facts.codec.name().to_owned(),
        clock_rate: facts.codec.clock_rate(),
        encrypted: facts.encrypted,
        on_hold: facts.on_hold,
        packets_sent: stats.packets_sent,
        packets_received: stats.packets_received,
        bytes_sent: stats.bytes_sent,
        bytes_received: stats.bytes_received,
        sent_per_second: rates.map(|r| r[0]),
        received_per_second: rates.map(|r| r[1]),
        packets_expected: q.packets_expected,
        packets_lost: q.packets_lost,
        loss_percent: q.loss_percent(),
        recent_loss_percent: q.recent_loss_percent(),
        jitter_ms: q.jitter_ms,
        ms_since_last_packet: q.ms_since_last_packet,
        rtt_ms,
        remote_loss_percent: remote.map(|r| r.fraction_lost_percent),
        remote_jitter_ms: remote.map(|r| r.jitter_ms),
        remote_address: facts.remote_address,
        local_port: facts.local_port,
        mos,
        quality,
        mic_gaps: stats.tx.mic_gaps,
        late_sends: stats.tx.late_sends,
        cpu_percent,
        heavy_load: rates.is_some_and(|r| r[2] >= HEAVY_LOAD_LATE_PER_SECOND),
        duration_secs: facts.duration_secs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtp_engine::RxQualitySnapshot;

    fn facts(on_hold: bool) -> CallFacts<'static> {
        CallFacts {
            call_id: "c1",
            codec: CodecType::Pcmu,
            encrypted: true,
            on_hold,
            remote_address: "203.0.113.5:40000".into(),
            local_port: 50_000,
            duration_secs: Some(12),
            ms_since_connect: Some(12_000),
        }
    }

    #[test]
    fn rates_need_a_second_and_forget_old_samples() {
        let mut samples = VecDeque::new();
        let t0 = Instant::now();
        assert_eq!(rate_from_samples(&mut samples, t0, [0, 0]), None);
        let half = t0 + Duration::from_millis(500);
        assert_eq!(rate_from_samples(&mut samples, half, [25, 25]), None);
        let [tx, rx] =
            rate_from_samples(&mut samples, t0 + Duration::from_secs(2), [82, 100]).unwrap();
        assert!((tx - 41.0).abs() < 1e-9);
        assert!((rx - 50.0).abs() < 1e-9);
        for i in 3..=12u64 {
            rate_from_samples(
                &mut samples,
                t0 + Duration::from_secs(i),
                [82 + (i - 2) * 50, 0],
            );
        }
        assert!(samples.len() <= 6, "{}", samples.len());
        let [tx, _] = rate_from_samples(
            &mut samples,
            t0 + Duration::from_secs(13),
            [82 + 11 * 50, 0],
        )
        .unwrap();
        assert!((tx - 50.0).abs() < 1e-9);
    }

    #[test]
    fn many_reads_keep_few_samples() {
        let mut samples = VecDeque::new();
        let t0 = Instant::now();
        for i in 0..1000u64 {
            rate_from_samples(&mut samples, t0 + Duration::from_millis(i), [0]);
        }
        assert!(samples.len() <= 5, "{}", samples.len());
    }

    /// The media restarted (a re-INVITE to a new address): its counters
    /// start from zero, which must not read as a huge negative rate or keep
    /// the old window.
    #[test]
    fn a_counter_going_back_restarts_the_window() {
        let mut samples = VecDeque::new();
        let t0 = Instant::now();
        rate_from_samples(&mut samples, t0, [1000]);
        assert!(rate_from_samples(&mut samples, t0 + Duration::from_secs(2), [1100]).is_some());
        assert_eq!(
            rate_from_samples(&mut samples, t0 + Duration::from_secs(3), [10]),
            None
        );
        let [r] = rate_from_samples(&mut samples, t0 + Duration::from_secs(4), [60]).unwrap();
        assert!((r - 50.0).abs() < 1e-9);
    }

    #[test]
    fn process_cpu_time_is_read_and_grows() {
        let before = process_cpu_us().expect("process CPU time");
        let mut x = 0u64;
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(50) {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
        }
        assert!(process_cpu_us().expect("process CPU time") > before);
    }

    /// One late slot a second over the window is heavy load; fewer is not.
    #[test]
    fn heavy_load_is_one_late_send_a_second() {
        let stats = RtpStats::default();
        let busy = from_parts(facts(false), &stats, Some([50.0, 50.0, 1.0]), None);
        assert!(busy.heavy_load);
        let fine = from_parts(facts(false), &stats, Some([50.0, 50.0, 0.4]), None);
        assert!(!fine.heavy_load);
        let unknown = from_parts(facts(false), &stats, None, None);
        assert!(!unknown.heavy_load);
    }

    #[test]
    fn the_far_ends_report_fills_round_trip_and_outgoing_loss() {
        let stats = RtpStats {
            remote: Some(rtp_engine::RemoteReport {
                fraction_lost_percent: 2.5,
                cumulative_lost: 7,
                jitter_ms: 4.0,
                rtt_ms: Some(80.0),
                age_ms: 100,
            }),
            ..RtpStats::default()
        };
        let h = from_parts(facts(false), &stats, None, Some(12.0));
        assert_eq!(h.rtt_ms, Some(80.0));
        assert_eq!(h.remote_loss_percent, Some(2.5));
        assert_eq!(h.remote_jitter_ms, Some(4.0));
        assert_eq!(h.cpu_percent, Some(12.0));
        let none = from_parts(facts(false), &RtpStats::default(), None, None);
        assert_eq!((none.rtt_ms, none.remote_loss_percent), (None, None));
    }

    #[test]
    fn mos_of_a_clean_g711_call_is_near_the_narrowband_ceiling() {
        let mos = estimate_mos(CodecType::Pcmu, 0.0, 0.0, None);
        assert!((4.35..=4.45).contains(&mos), "{mos}");
        assert_eq!(rate(mos), CallQuality::Good);
    }

    #[test]
    fn g729_starts_lower_than_g711() {
        let g711 = estimate_mos(CodecType::Pcma, 0.0, 5.0, Some(40.0));
        let g729 = estimate_mos(CodecType::G729, 0.0, 5.0, Some(40.0));
        assert!(g729 < g711);
        assert!((3.9..4.2).contains(&g729), "{g729}");
    }

    #[test]
    fn mos_falls_with_loss_jitter_and_delay() {
        let base = estimate_mos(CodecType::Pcmu, 0.0, 0.0, Some(20.0));
        assert!(estimate_mos(CodecType::Pcmu, 1.0, 0.0, Some(20.0)) < base);
        assert!(estimate_mos(CodecType::Pcmu, 0.0, 40.0, Some(20.0)) < base);
        assert!(estimate_mos(CodecType::Pcmu, 0.0, 0.0, Some(600.0)) < base);
        let lossy = estimate_mos(CodecType::Pcmu, 3.0, 10.0, Some(80.0));
        assert_eq!(rate(lossy), CallQuality::Poor, "{lossy}");
    }

    #[test]
    fn mos_stays_in_range() {
        assert_eq!(
            estimate_mos(CodecType::Pcmu, 100.0, 500.0, Some(5000.0)),
            1.0
        );
        let m = estimate_mos(CodecType::Opus, -5.0, -1.0, Some(-3.0));
        assert!((1.0..=4.5).contains(&m));
    }

    #[test]
    fn known_r_to_mos_points() {
        assert!((mos_from_r(93.2) - 4.41).abs() < 0.01);
        assert!((mos_from_r(70.0) - 3.60).abs() < 0.01);
        assert!((mos_from_r(50.0) - 2.58).abs() < 0.01);
    }

    #[test]
    fn assess_is_unknown_on_hold_and_before_enough_audio() {
        let rx = RxQualitySnapshot {
            packets_expected: 10,
            ms_since_last_packet: Some(20),
            ms_since_start: 200,
            ..Default::default()
        };
        assert_eq!(
            assess(CodecType::Pcmu, &rx, None, false),
            (None, CallQuality::Unknown)
        );
        assert_eq!(
            assess(CodecType::Pcmu, &rx, None, true),
            (None, CallQuality::Unknown)
        );
    }

    /// Audio flowed, then stopped: the far end paused (its hold, VAD), which
    /// says nothing about the network. Nothing ever arriving is poor.
    #[test]
    fn assess_is_poor_only_when_no_audio_ever_arrived() {
        let paused = RxQualitySnapshot {
            packets_expected: 500,
            ms_since_last_packet: Some(4000),
            ms_since_start: 20_000,
            ..Default::default()
        };
        assert_eq!(
            assess(CodecType::Pcmu, &paused, None, false),
            (None, CallQuality::Unknown)
        );
        let never = RxQualitySnapshot {
            ms_since_start: 5000,
            ..Default::default()
        };
        assert_eq!(
            assess(CodecType::Pcmu, &never, None, false).1,
            CallQuality::Poor
        );
        // Not while held.
        assert_eq!(
            assess(CodecType::Pcmu, &never, None, true).1,
            CallQuality::Unknown
        );
    }

    #[test]
    fn assess_rates_on_recent_loss() {
        let rx = RxQualitySnapshot {
            packets_expected: 5000,
            packets_lost: 500,
            recent_expected: 500,
            recent_lost: 0,
            jitter_ms: 2.0,
            ms_since_last_packet: Some(20),
            ms_since_start: 100_000,
        };
        let (mos, q) = assess(CodecType::Pcmu, &rx, None, false);
        assert!(mos.unwrap() > 4.3);
        assert_eq!(q, CallQuality::Good);
    }

    /// Silent early media: the session started on a 183 ten seconds ago,
    /// the call was answered a moment ago and nothing has arrived yet. Not
    /// poor until 3 s after the answer.
    #[test]
    fn no_audio_counts_from_the_answer() {
        let stats = RtpStats {
            quality: RxQualitySnapshot {
                ms_since_start: 10_000,
                ..Default::default()
            },
            ..RtpStats::default()
        };
        let just = CallFacts {
            ms_since_connect: Some(500),
            ..facts(false)
        };
        assert_eq!(
            from_parts(just, &stats, None, None).quality,
            CallQuality::Unknown
        );
        let later = CallFacts {
            ms_since_connect: Some(3_500),
            ..facts(false)
        };
        assert_eq!(
            from_parts(later, &stats, None, None).quality,
            CallQuality::Poor
        );
    }

    /// A far end that stopped reporting: its last round trip is not shown.
    #[test]
    fn a_stale_remote_report_is_dropped() {
        let stats = RtpStats {
            remote: Some(rtp_engine::RemoteReport {
                fraction_lost_percent: 0.0,
                cumulative_lost: 0,
                jitter_ms: 1.0,
                rtt_ms: Some(50.0),
                age_ms: 45_000,
            }),
            ..RtpStats::default()
        };
        let h = from_parts(facts(false), &stats, None, None);
        assert_eq!((h.rtt_ms, h.remote_loss_percent), (None, None));
    }

    #[test]
    fn health_serializes_for_the_ui() {
        let h = from_parts(facts(true), &RtpStats::default(), None, None);
        let v = serde_json::to_value(&h).unwrap();
        assert_eq!(v["quality"], "unknown");
        assert_eq!(v["callId"], "c1");
        assert_eq!(v["codec"], "PCMU");
        assert_eq!(v["clockRate"], 8000);
        assert_eq!(v["onHold"], true);
        assert!(v["rttMs"].is_null());
        assert!(v.get("heavyLoad").is_some());
    }
}
