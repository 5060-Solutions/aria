//! The recording consent tone: a short beep played to both parties when a
//! recording starts, and again every period if the user chose that.
//!
//! This is the signal and its mixing only. It produces 16-bit PCM bursts and
//! adds them into a frame of samples, so the outgoing audio and the local
//! playback can both carry it. Wiring it into the media path needs a hook in
//! rtp-engine (mixing into the outgoing PCM and into local playback), which
//! this crate does not own; see the PR.

/// The beep's pitch, in hertz.
const TONE_HZ: f64 = 1000.0;
/// How long each beep lasts, in milliseconds.
const BURST_MS: u32 = 300;
/// The beep's level as a fraction of full scale, so it sits under the call.
const LEVEL: f64 = 0.25;

/// A consent beep that restarts every `period` and is mixed into a stream of
/// PCM frames. It is fed the frames in order, so a beep that straddles two
/// frames comes out the same as one in a single frame.
#[derive(Debug, Clone)]
pub struct ConsentTone {
    burst: Vec<i16>,
    period_samples: u64,
    /// Samples of the stream fed so far; the position within the period is
    /// this modulo `period_samples`.
    position: u64,
}

impl ConsentTone {
    /// A tone for a stream at `sample_rate`, repeated every `period_secs`
    /// seconds. A period of 0 plays once, at the start, and never again.
    pub fn new(sample_rate: u32, period_secs: u32) -> Self {
        let burst_len = (sample_rate * BURST_MS / 1000) as usize;
        let burst = (0..burst_len)
            .map(|n| {
                let t = n as f64 / f64::from(sample_rate);
                let envelope = fade(n, burst_len);
                let s = (2.0 * std::f64::consts::PI * TONE_HZ * t).sin();
                (s * envelope * LEVEL * f64::from(i16::MAX)) as i16
            })
            .collect();
        let period_samples = if period_secs == 0 {
            u64::MAX
        } else {
            u64::from(sample_rate) * u64::from(period_secs)
        };
        Self {
            burst,
            period_samples,
            position: 0,
        }
    }

    /// Mixes the tone into `frame` in place and advances the stream by its
    /// length. Samples outside a beep are left as they are.
    pub fn mix_into(&mut self, frame: &mut [i16]) {
        for (i, sample) in frame.iter_mut().enumerate() {
            let at = self.position.wrapping_add(i as u64) % self.period_samples;
            if let Ok(offset) = usize::try_from(at) {
                if let Some(&tone) = self.burst.get(offset) {
                    *sample = sample.saturating_add(tone);
                }
            }
        }
        self.position = self.position.wrapping_add(frame.len() as u64);
    }
}

/// A short linear fade in and out, so the beep does not click.
fn fade(n: usize, len: usize) -> f64 {
    let ramp = (len / 20).max(1);
    let edge = n.min(len - 1 - n).min(ramp);
    edge as f64 / ramp as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 8000;

    fn silence(len: usize) -> Vec<i16> {
        vec![0; len]
    }

    #[test]
    fn a_beep_is_300_ms_at_the_stream_rate() {
        let tone = ConsentTone::new(RATE, 15);
        assert_eq!(tone.burst.len(), 2400);
    }

    #[test]
    fn the_beep_starts_at_the_start_of_the_stream() {
        let mut tone = ConsentTone::new(RATE, 15);
        let mut frame = silence(160);
        tone.mix_into(&mut frame);
        assert!(frame.iter().any(|&s| s != 0), "no beep in the first frame");
    }

    #[test]
    fn the_stream_is_silent_between_beeps() {
        let mut tone = ConsentTone::new(RATE, 1);
        // Run past the 300 ms beep; the next 160 samples are the gap.
        let mut beep = silence(2400);
        tone.mix_into(&mut beep);
        let mut gap = silence(160);
        tone.mix_into(&mut gap);
        assert!(gap.iter().all(|&s| s == 0));
    }

    #[test]
    fn the_beep_repeats_every_period() {
        let mut tone = ConsentTone::new(RATE, 1);
        let mut frame = silence(RATE as usize * 2);
        tone.mix_into(&mut frame);
        let period = RATE as usize;
        assert_eq!(&frame[..2400], &frame[period..period + 2400]);
    }

    #[test]
    fn a_zero_period_plays_once() {
        let mut tone = ConsentTone::new(RATE, 0);
        let mut frame = silence(RATE as usize * 60);
        tone.mix_into(&mut frame);
        assert!(frame[..2400].iter().any(|&s| s != 0));
        assert!(frame[2400..].iter().all(|&s| s == 0));
    }

    #[test]
    fn splitting_the_stream_does_not_change_the_mix() {
        let mut whole = ConsentTone::new(RATE, 1);
        let mut one = silence(RATE as usize);
        whole.mix_into(&mut one);

        let mut split = ConsentTone::new(RATE, 1);
        let mut out = Vec::new();
        for chunk in silence(RATE as usize).chunks(160) {
            let mut frame = chunk.to_vec();
            split.mix_into(&mut frame);
            out.extend(frame);
        }
        assert_eq!(one, out);
    }

    #[test]
    fn mixing_into_full_scale_audio_clips_instead_of_wrapping() {
        let mut tone = ConsentTone::new(RATE, 1);
        let mut loud = vec![i16::MAX; 2400];
        tone.mix_into(&mut loud);
        // A wrapping add would turn the top of the range negative.
        assert!(loud.iter().all(|&s| s > 0));
    }

    #[test]
    fn the_beep_fades_in_and_out() {
        let tone = ConsentTone::new(RATE, 1);
        let peak = |range: std::ops::Range<usize>| {
            tone.burst[range]
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap()
        };
        let last = tone.burst.len();
        assert!(peak(0..10) < peak(1000..1200));
        assert!(peak(last - 10..last) < peak(last - 1200..last - 1000));
    }
}
