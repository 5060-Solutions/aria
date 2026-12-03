//! Reading a call recording back as its two legs, and transcribing each one.
//!
//! rtp-engine records a call as a stereo 16-bit WAV. The left channel is the
//! local microphone (its TX path), and the right is the remote party's audio
//! as decoded from RTP (its RX path). Both are at the codec's rate, so the
//! recording keeps the two sides apart and transcription can say who spoke.
//!
//! The two channels share one clock: rtp-engine places each side's audio at
//! the moment it was heard, padding gaps with silence, so sample N of both
//! channels is the same instant of the call. A segment's start time is
//! measured from sample 0, so it is the same instant on either side. That
//! holds for recordings made by rtp-engine builds with time-aligned recording
//! (the rtp-engine change this one depends on). Earlier stereo recordings
//! were not aligned, and their segments cannot be ordered against each other.
//!
//! Recordings from older builds are mono: one mixed track, with both sides in
//! it. They are transcribed as they always were, every segment attributed to
//! the remote side, because there is nothing to separate them with.

use aria_ai_core::audio::{SincResampler, TARGET_RATE_HZ};
use aria_ai_core::stt::{TranscribeRequest, Transcriber};
use aria_ai_core::types::{Speaker, TranscriptSegment};
use std::path::Path;

/// One recording, as the legs it was recorded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Legs {
    /// A single mixed track: a mono recording.
    Mixed { rate: u32, samples: Vec<i16> },
    /// rtp-engine's stereo layout, one leg per channel. Both legs have the
    /// same length, and sample N of each is the same instant of the call.
    ///
    /// The local leg is tapped after rtp-engine's echo cancellation and noise
    /// suppression, when the host has them on. So remote speech that leaks
    /// from the speaker into the microphone is reduced on that leg, but not
    /// guaranteed to be gone: with echo cancellation off, or when the canceller
    /// misses, the same words can still appear on both legs.
    Split {
        rate: u32,
        local: Vec<i16>,
        remote: Vec<i16>,
    },
}

impl Legs {
    /// The sample rate the legs were recorded at.
    #[must_use]
    pub const fn rate(&self) -> u32 {
        match self {
            Self::Mixed { rate, .. } | Self::Split { rate, .. } => *rate,
        }
    }

    /// The length of the recording in whole seconds.
    #[must_use]
    pub fn duration_secs(&self) -> u32 {
        let frames = match self {
            Self::Mixed { samples, .. } => samples.len(),
            Self::Split { local, .. } => local.len(),
        };
        let rate = self.rate();
        if rate == 0 {
            return 0;
        }
        u32::try_from(frames / rate as usize).unwrap_or(u32::MAX)
    }
}

/// Below this RMS (about -54 dBFS) a leg is silence: a muted microphone, or a
/// quiet line. Whisper writes text over silence, so a leg this quiet is not
/// sent to it at all.
const SILENT_RMS: f64 = 64.0;

/// Whether `samples` is quiet enough to be treated as silence. An empty leg is
/// silent too.
#[must_use]
pub fn is_silent(samples: &[i16]) -> bool {
    if samples.is_empty() {
        return true;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let count = f64::from(u32::try_from(samples.len()).unwrap_or(u32::MAX));
    (sum / count).sqrt() < SILENT_RMS
}

/// Interleave the segments from each leg into one timeline, ordered by start.
/// Segments that start together keep the order of `legs`, so the local side
/// comes first when it is listed first.
///
/// Overlapping segments are all kept: people talk over each other, and the
/// transcript shows both.
#[must_use]
pub fn merge_by_start<T>(legs: Vec<Vec<T>>, start_ms: impl Fn(&T) -> u32) -> Vec<T> {
    let mut all: Vec<T> = legs.into_iter().flatten().collect();
    all.sort_by_key(|s| start_ms(s));
    all
}

/// Read a recording file as its legs.
///
/// # Errors
/// A message naming the file when it cannot be read or is not 16-bit PCM.
pub fn read_legs(path: &Path) -> Result<Legs, String> {
    read_legs_with(path, crate::at_rest::read_recording_bytes)
}

/// [`read_legs`] with the file reader named. Recordings are encrypted at rest,
/// so the reader decrypts in memory and the audio never goes back to disk as
/// plaintext; tests pass one over a fake keychain.
fn read_legs_with(
    path: &Path,
    read: impl FnOnce(&Path) -> Result<Vec<u8>, String>,
) -> Result<Legs, String> {
    let bytes = read(path)?;
    parse_legs(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Decode a WAV file's bytes into its legs.
///
/// # Errors
/// If the bytes are not RIFF/WAVE, are not uncompressed 16-bit PCM, or have no
/// data chunk. Two channels are split into legs; any other count is averaged
/// to one mixed track.
pub fn parse_legs(bytes: &[u8]) -> Result<Legs, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".to_string());
    }

    let mut pos = 12;
    // (format, channels, rate, bits) from the `fmt ` chunk, once seen.
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32_at(bytes, pos + 4) as usize;
        let body = pos + 8;
        // Some encoders over-declare the last chunk. Read what is there.
        let end = body.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " if end - body >= 16 => {
                fmt = Some((
                    u16_at(bytes, body),
                    u16_at(bytes, body + 2),
                    u32_at(bytes, body + 4),
                    u16_at(bytes, body + 14),
                ));
            }
            b"data" => {
                let Some((format, channels, rate, bits)) = fmt else {
                    return Err("data chunk before fmt chunk".to_string());
                };
                if format != 1 {
                    return Err(format!(
                        "only uncompressed PCM is supported (format {format})"
                    ));
                }
                if bits != 16 {
                    return Err(format!("only 16-bit PCM is supported (got {bits})"));
                }
                return decode(&bytes[body..end], channels, rate);
            }
            _ => {}
        }
        // Chunks are word-aligned.
        pos = body.saturating_add(size).saturating_add(size & 1);
    }
    Err("no data chunk".to_string())
}

fn u16_at(bytes: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([bytes[o], bytes[o + 1]])
}

fn u32_at(bytes: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
}

fn decode(data: &[u8], channels: u16, rate: u32) -> Result<Legs, String> {
    // A trailing odd byte is not a whole sample, so `as_chunks` leaves it out.
    let (words, _) = data.as_chunks::<2>();
    let samples: Vec<i16> = words.iter().map(|&b| i16::from_le_bytes(b)).collect();
    match channels {
        // A zero channel count is read as mono, as it always was.
        0 | 1 => Ok(Legs::Mixed { rate, samples }),
        2 => {
            // Frame by frame: a trailing partial frame is dropped, so the two
            // legs always come out the same length.
            let pairs = samples.len() / 2;
            let local = (0..pairs).map(|i| samples[2 * i]).collect();
            let remote = (0..pairs).map(|i| samples[2 * i + 1]).collect();
            Ok(Legs::Split {
                rate,
                local,
                remote,
            })
        }
        // Not a layout rtp-engine writes, but a file with more channels is
        // still audio: average them to one mixed track, as the mono reader
        // always did, rather than refusing the recording.
        n => {
            let channels = usize::from(n);
            let divisor = i32::from(n);
            let mixed = samples
                .chunks_exact(channels)
                .map(|frame| {
                    let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
                    // The mean of i16 values always fits in i16.
                    i16::try_from(sum / divisor).unwrap_or(0)
                })
                .collect();
            Ok(Legs::Mixed {
                rate,
                samples: mixed,
            })
        }
    }
}

/// What the transcriber made of a recording's legs.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcribed {
    /// Ordered by start time, every segment attributed to its leg.
    pub segments: Vec<TranscriptSegment>,
    /// The language the first leg with speech reported. Empty when no leg had
    /// any.
    pub language: String,
}

/// Transcribe each leg on its own and merge the results into one timeline.
///
/// A silent leg is not sent to the engine. A mixed (mono) recording is one
/// leg, attributed to the remote side as it always was.
///
/// # Errors
/// If resampling or the engine fails for any leg. The whole recording fails
/// rather than returning one side's transcript.
pub fn transcribe_legs(legs: &Legs, transcriber: &dyn Transcriber) -> Result<Transcribed, String> {
    let parts: Vec<(Speaker, u32, &[i16])> = match legs {
        Legs::Mixed { rate, samples } => vec![(Speaker::Remote, *rate, samples.as_slice())],
        Legs::Split {
            rate,
            local,
            remote,
        } => [(Speaker::Local, local), (Speaker::Remote, remote)]
            .into_iter()
            .filter(|(_, samples)| !is_silent(samples))
            .map(|(speaker, samples)| (speaker, *rate, samples.as_slice()))
            .collect(),
    };

    let mut per_leg = Vec::with_capacity(parts.len());
    let mut language = String::new();
    for (speaker, rate, samples) in parts {
        let pcm = SincResampler::resample_all(rate, TARGET_RATE_HZ, samples)
            .map_err(|e| e.to_string())?;
        let req = TranscribeRequest {
            samples: &pcm,
            sample_rate: TARGET_RATE_HZ,
            speaker,
            language: None,
        };
        let out = transcriber.transcribe(&req).map_err(|e| e.to_string())?;
        if language.is_empty() {
            language = out.language;
        }
        per_leg.push(
            out.utterances
                .into_iter()
                .map(|u| TranscriptSegment {
                    speaker,
                    start_ms: u.start_ms,
                    end_ms: u.end_ms,
                    text: u.text,
                    confidence: u.confidence,
                })
                .collect::<Vec<_>>(),
        );
    }

    Ok(Transcribed {
        segments: merge_by_start(per_leg, |s| s.start_ms),
        language,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aria_ai_core::stt::{TranscribeOutput, Utterance};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// A PCM WAV with `channels` interleaved channels. Test-only, so a length
    /// that does not fit a u32 is a broken test.
    fn wav(channels: u16, rate: u32, frames: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = frames.iter().flat_map(|s| s.to_le_bytes()).collect();
        let data_len = u32::try_from(data.len()).expect("fits a u32");
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16_u32.to_le_bytes());
        v.extend_from_slice(&1_u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16_u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.extend_from_slice(&data);
        v
    }

    /// Interleave two legs into the stereo frames rtp-engine writes.
    fn stereo(local: &[i16], remote: &[i16]) -> Vec<i16> {
        local
            .iter()
            .zip(remote)
            .flat_map(|(&l, &r)| [l, r])
            .collect()
    }

    /// Speech-level audio: loud enough to be a leg, not silence.
    fn speech(len: usize) -> Vec<i16> {
        (0..len)
            .map(|i| if i % 2 == 0 { 3000 } else { -3000 })
            .collect()
    }

    fn utt(start_ms: u32, end_ms: u32, text: &str) -> Utterance {
        Utterance {
            start_ms,
            end_ms,
            text: text.to_string(),
            confidence: 0.9,
        }
    }

    /// Returns the utterances it was given for each speaker, and records which
    /// legs the engine was asked to transcribe.
    struct FakeStt {
        by_speaker: HashMap<Speaker, Vec<Utterance>>,
        asked: Mutex<Vec<Speaker>>,
    }

    impl FakeStt {
        fn new(by_speaker: Vec<(Speaker, Vec<Utterance>)>) -> Self {
            Self {
                by_speaker: by_speaker.into_iter().collect(),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<Speaker> {
            self.asked.lock().expect("lock").clone()
        }
    }

    impl Transcriber for FakeStt {
        fn model_id(&self) -> String {
            "fake".to_string()
        }

        fn transcribe(
            &self,
            req: &TranscribeRequest<'_>,
        ) -> aria_ai_core::Result<TranscribeOutput> {
            self.asked.lock().expect("lock").push(req.speaker);
            Ok(TranscribeOutput {
                utterances: self
                    .by_speaker
                    .get(&req.speaker)
                    .cloned()
                    .unwrap_or_default(),
                language: "en".to_string(),
            })
        }
    }

    /// A sealed recording is decrypted for transcription, so the transcript is
    /// the same as from the plain file it was made from.
    #[test]
    fn an_encrypted_recording_is_read_like_the_plain_one() {
        use crate::at_rest::tests::{FakeVault, TempDir};
        use crate::at_rest::AtRest;
        let dir = TempDir::new();
        let at_rest = AtRest::new(Box::new(FakeVault::default()), dir.path());
        let path = dir.path().join("call.wav");
        std::fs::write(
            &path,
            wav(2, 16_000, &stereo(&speech(1_600), &speech(1_600))),
        )
        .unwrap();
        let plain = read_legs_with(&path, |p| std::fs::read(p).map_err(|e| e.to_string())).unwrap();

        at_rest.protect_recording(&path).unwrap();
        assert!(
            parse_legs(&std::fs::read(&path).unwrap()).is_err(),
            "sealed on disk"
        );
        let sealed =
            read_legs_with(&path, |p| at_rest.read_recording(p).map_err(String::from)).unwrap();

        assert_eq!(sealed.duration_secs(), plain.duration_secs());
        assert_eq!(sealed.rate(), plain.rate());
    }

    #[test]
    fn a_stereo_recording_splits_left_to_local_and_right_to_remote() {
        let bytes = wav(2, 8_000, &stereo(&[1, 2, 3], &[10, 20, 30]));
        let legs = parse_legs(&bytes).expect("parse");
        assert_eq!(
            legs,
            Legs::Split {
                rate: 8_000,
                local: vec![1, 2, 3],
                remote: vec![10, 20, 30],
            }
        );
    }

    #[test]
    fn a_mono_recording_stays_one_mixed_track() {
        let bytes = wav(1, 8_000, &[7, 8, 9]);
        assert_eq!(
            parse_legs(&bytes).expect("parse"),
            Legs::Mixed {
                rate: 8_000,
                samples: vec![7, 8, 9],
            }
        );
    }

    #[test]
    fn a_chunk_before_data_is_skipped() {
        let mut v = wav(2, 8_000, &stereo(&[5], &[6]));
        let data_at = v.windows(4).position(|w| w == b"data").expect("data");
        v.splice(
            data_at..data_at,
            b"LIST\x04\x00\x00\x00INFO".iter().copied(),
        );
        let riff_len = u32::try_from(v.len() - 8).expect("fits");
        v[4..8].copy_from_slice(&riff_len.to_le_bytes());
        assert_eq!(
            parse_legs(&v).expect("parse"),
            Legs::Split {
                rate: 8_000,
                local: vec![5],
                remote: vec![6],
            }
        );
    }

    #[test]
    fn a_trailing_partial_frame_is_dropped_so_the_legs_match() {
        let mut v = wav(2, 8_000, &stereo(&[1, 2], &[3, 4]));
        // Two stray bytes at the end of the data chunk: half a frame.
        let data_at = v.windows(4).position(|w| w == b"data").expect("data");
        let len_at = data_at + 4;
        let declared = u32::from_le_bytes([v[len_at], v[len_at + 1], v[len_at + 2], v[len_at + 3]]);
        v.extend_from_slice(&[0x55, 0x55]);
        v[len_at..len_at + 4].copy_from_slice(&(declared + 2).to_le_bytes());
        let Legs::Split { local, remote, .. } = parse_legs(&v).expect("parse") else {
            panic!("expected a split recording");
        };
        assert_eq!(local, vec![1, 2]);
        assert_eq!(remote, vec![3, 4]);
    }

    #[test]
    fn an_over_declared_data_chunk_is_read_to_the_end_of_the_file() {
        let mut v = wav(1, 8_000, &[11, 12]);
        let data_at = v.windows(4).position(|w| w == b"data").expect("data");
        v[data_at + 4..data_at + 8].copy_from_slice(&1_000_u32.to_le_bytes());
        assert_eq!(
            parse_legs(&v).expect("parse"),
            Legs::Mixed {
                rate: 8_000,
                samples: vec![11, 12],
            }
        );
    }

    #[test]
    fn files_that_are_not_16_bit_pcm_mono_or_stereo_are_rejected() {
        assert!(parse_legs(b"this is not a wav").is_err());

        let mut eight_bit = wav(1, 8_000, &[1]);
        let bits_at = eight_bit
            .windows(4)
            .position(|w| w == b"fmt ")
            .expect("fmt")
            + 8
            + 14;
        eight_bit[bits_at..bits_at + 2].copy_from_slice(&8_u16.to_le_bytes());
        let err = parse_legs(&eight_bit).expect_err("8-bit");
        assert!(err.contains("16-bit"), "{err}");

        let mut float = wav(1, 8_000, &[1]);
        let fmt_at = float.windows(4).position(|w| w == b"fmt ").expect("fmt") + 8;
        float[fmt_at..fmt_at + 2].copy_from_slice(&3_u16.to_le_bytes());
        let err = parse_legs(&float).expect_err("float");
        assert!(err.contains("uncompressed"), "{err}");

        let mut no_data = wav(1, 8_000, &[1]);
        let data_at = no_data.windows(4).position(|w| w == b"data").expect("data");
        no_data[data_at..data_at + 4].copy_from_slice(b"junk");
        assert!(parse_legs(&no_data).is_err());
    }

    #[test]
    fn more_than_two_channels_are_averaged_to_one_mixed_track_as_before() {
        // Frames of three channels: (3, 6, 9) averages to 6, (-3, 0, 3) to 0.
        let three = wav(3, 8_000, &[3, 6, 9, -3, 0, 3]);
        assert_eq!(
            parse_legs(&three).expect("three channels"),
            Legs::Mixed {
                rate: 8_000,
                samples: vec![6, 0],
            }
        );

        // Four channels, all equal: the average is the value itself.
        let four = wav(4, 8_000, &[4, 4, 4, 4, -8, -8, -8, -8]);
        assert_eq!(
            parse_legs(&four).expect("four channels"),
            Legs::Mixed {
                rate: 8_000,
                samples: vec![4, -8],
            }
        );
    }

    #[test]
    fn duration_is_whole_seconds_of_the_local_leg() {
        let legs = Legs::Split {
            rate: 8_000,
            local: vec![0; 20_000],
            remote: vec![0; 20_000],
        };
        assert_eq!(legs.duration_secs(), 2);
        assert_eq!(
            Legs::Mixed {
                rate: 0,
                samples: vec![1]
            }
            .duration_secs(),
            0
        );
    }

    #[test]
    fn silence_is_quiet_audio_and_an_empty_leg() {
        assert!(is_silent(&[]));
        assert!(is_silent(&[0; 160]));
        // Hiss a few counts either side of zero.
        assert!(is_silent(&[10, -12, 8, -9, 11, -10]));
        assert!(!is_silent(&speech(160)));
    }

    #[test]
    fn segments_from_both_legs_are_merged_in_time_order() {
        let merged = merge_by_start(
            vec![
                vec![(2_000, "local-late")],
                vec![(500, "remote-early"), (3_000, "remote-late")],
            ],
            |s| s.0,
        );
        let names: Vec<&str> = merged.iter().map(|s| s.1).collect();
        assert_eq!(names, ["remote-early", "local-late", "remote-late"]);
    }

    #[test]
    fn segments_that_start_together_keep_the_order_of_the_legs() {
        let merged = merge_by_start(vec![vec![(1_000, "local")], vec![(1_000, "remote")]], |s| {
            s.0
        });
        let names: Vec<&str> = merged.iter().map(|s| s.1).collect();
        assert_eq!(names, ["local", "remote"]);
    }

    #[test]
    fn a_split_recording_labels_each_leg_with_its_speaker() {
        let legs = Legs::Split {
            rate: 8_000,
            local: speech(8_000),
            remote: speech(8_000),
        };
        let stt = FakeStt::new(vec![
            (Speaker::Local, vec![utt(0, 900, "hello there")]),
            (Speaker::Remote, vec![utt(1_500, 2_400, "hi, it's me")]),
        ]);
        let out = transcribe_legs(&legs, &stt).expect("transcribe");
        let got: Vec<(Speaker, &str)> = out
            .segments
            .iter()
            .map(|s| (s.speaker, s.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Speaker::Local, "hello there"),
                (Speaker::Remote, "hi, it's me"),
            ]
        );
        assert_eq!(out.language, "en");
    }

    #[test]
    fn overlapping_speech_keeps_both_sides_in_start_order() {
        let legs = Legs::Split {
            rate: 8_000,
            local: speech(8_000),
            remote: speech(8_000),
        };
        let stt = FakeStt::new(vec![
            (Speaker::Local, vec![utt(400, 1_200, "I was saying")]),
            (Speaker::Remote, vec![utt(0, 1_000, "wait, let me")]),
        ]);
        let out = transcribe_legs(&legs, &stt).expect("transcribe");
        let got: Vec<(Speaker, u32)> = out
            .segments
            .iter()
            .map(|s| (s.speaker, s.start_ms))
            .collect();
        assert_eq!(got, [(Speaker::Remote, 0), (Speaker::Local, 400)]);
    }

    #[test]
    fn a_silent_leg_is_not_sent_to_the_engine() {
        let legs = Legs::Split {
            rate: 8_000,
            local: speech(8_000),
            remote: vec![0; 8_000],
        };
        let stt = FakeStt::new(vec![(Speaker::Local, vec![utt(0, 500, "only me")])]);
        let out = transcribe_legs(&legs, &stt).expect("transcribe");
        assert_eq!(stt.asked(), [Speaker::Local]);
        assert_eq!(out.segments.len(), 1);
        assert_eq!(out.segments[0].speaker, Speaker::Local);
    }

    #[test]
    fn a_recording_that_is_silent_on_both_legs_transcribes_nothing() {
        let legs = Legs::Split {
            rate: 8_000,
            local: vec![0; 8_000],
            remote: vec![0; 8_000],
        };
        let stt = FakeStt::new(vec![]);
        let out = transcribe_legs(&legs, &stt).expect("transcribe");
        assert!(stt.asked().is_empty());
        assert!(out.segments.is_empty());
        assert_eq!(out.language, "");
    }

    #[test]
    fn a_mono_recording_is_transcribed_as_one_remote_track_as_before() {
        let legs = Legs::Mixed {
            rate: 8_000,
            samples: speech(8_000),
        };
        let stt = FakeStt::new(vec![(Speaker::Remote, vec![utt(0, 800, "legacy")])]);
        let out = transcribe_legs(&legs, &stt).expect("transcribe");
        assert_eq!(stt.asked(), [Speaker::Remote]);
        assert_eq!(out.segments.len(), 1);
        assert_eq!(out.segments[0].speaker, Speaker::Remote);
    }
}
