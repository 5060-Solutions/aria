//! Cutting a live audio stream into utterances for the transcriber.
//!
//! Whisper is run on whole phrases, not on a continuous stream: a chunk that
//! ends mid-word is transcribed badly, and transcribing silence wastes CPU.
//! This module decides where the phrases are with a plain energy detector:
//!
//! - a 30 ms frame is "speech" when its RMS level is at or above
//!   [`SPEECH_RMS`];
//! - an utterance starts at the first speech frame (with [`PRE_ROLL`] of audio
//!   kept from before it, so the first syllable is not clipped);
//! - it ends after [`HANGOVER`] of continuous silence, so a pause mid-sentence
//!   does not split it;
//! - it is emitted only if it had at least [`MIN_SPEECH`] of speech, so clicks
//!   and coughs do not reach the model;
//! - an utterance longer than [`MAX_UTTERANCE`] is cut there, so the captions
//!   keep moving during a long monologue.
//!
//! The detector is deliberately simple. It has no noise-floor tracking; the
//! threshold is for normal call levels (see the PR for the measured numbers).
//! Input is mono `f32` in `[-1, 1]` at any sample rate, and the output does not
//! depend on how the input was split across `push` calls.

use std::collections::VecDeque;

/// RMS (about -40 dBFS) at or above which a frame counts as speech.
pub const SPEECH_RMS: f32 = 0.01;
pub const FRAME_MS: u32 = 30;
pub const PRE_ROLL_MS: u32 = 300;
pub const HANGOVER_MS: u32 = 600;
pub const MIN_SPEECH_MS: u32 = 500;
pub const MAX_UTTERANCE_MS: u32 = 8_000;

/// One utterance, ready for the transcriber.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// Where the chunk starts, in milliseconds from the first sample pushed.
    pub start_ms: u64,
    pub samples: Vec<f32>,
}

#[derive(Debug)]
enum State {
    Silent,
    Speaking {
        start_frame: u64,
        /// Frames since the last speech frame, for the hangover.
        silent_frames: u32,
        /// Frames of speech, counting only speech frames.
        speech_frames: u32,
        frames: u32,
    },
}

pub struct Chunker {
    frame_len: usize,
    frame_ms: u64,
    pre_roll_frames: usize,
    hangover_frames: u32,
    min_speech_frames: u32,
    max_frames: u32,
    /// Samples not yet making a whole frame.
    pending: Vec<f32>,
    /// Whole frames from before a speech start, kept for the pre-roll.
    pre_roll: VecDeque<Vec<f32>>,
    /// Samples of the utterance in progress.
    current: Vec<f32>,
    state: State,
    frames_seen: u64,
}

fn frames_for(ms: u32, frame_ms: u32) -> u32 {
    ms.div_ceil(frame_ms)
}

impl Chunker {
    pub fn new(sample_rate: u32) -> Self {
        let frame_len = (sample_rate as usize * FRAME_MS as usize / 1000).max(1);
        Self {
            frame_len,
            frame_ms: FRAME_MS as u64,
            pre_roll_frames: frames_for(PRE_ROLL_MS, FRAME_MS) as usize,
            hangover_frames: frames_for(HANGOVER_MS, FRAME_MS),
            min_speech_frames: frames_for(MIN_SPEECH_MS, FRAME_MS),
            max_frames: frames_for(MAX_UTTERANCE_MS, FRAME_MS),
            pending: Vec::new(),
            pre_roll: VecDeque::new(),
            current: Vec::new(),
            state: State::Silent,
            frames_seen: 0,
        }
    }

    /// Feed samples; returns the utterances that ended in them.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Chunk> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= self.frame_len {
            let frame: Vec<f32> = self.pending.drain(..self.frame_len).collect();
            if let Some(chunk) = self.frame(frame) {
                out.push(chunk);
            }
        }
        out
    }

    /// Emit the utterance in progress, if it is long enough. Call when the
    /// call ends so the last sentence is not lost.
    pub fn flush(&mut self) -> Option<Chunk> {
        match self.state {
            State::Speaking { .. } => {
                // The partial frame still pending is the end of the phrase too.
                let rest = std::mem::take(&mut self.pending);
                self.current.extend(rest);
                self.finish()
            }
            State::Silent => None,
        }
    }

    fn frame(&mut self, frame: Vec<f32>) -> Option<Chunk> {
        let is_speech = rms(&frame) >= SPEECH_RMS;
        let index = self.frames_seen;
        self.frames_seen += 1;

        match &mut self.state {
            State::Silent => {
                if is_speech {
                    let pre = self.pre_roll.len() as u64;
                    self.current.clear();
                    for f in self.pre_roll.drain(..) {
                        self.current.extend(f);
                    }
                    self.current.extend(frame);
                    self.state = State::Speaking {
                        start_frame: index - pre,
                        silent_frames: 0,
                        speech_frames: 1,
                        frames: pre as u32 + 1,
                    };
                } else {
                    if self.pre_roll.len() == self.pre_roll_frames {
                        self.pre_roll.pop_front();
                    }
                    if self.pre_roll_frames > 0 {
                        self.pre_roll.push_back(frame);
                    }
                }
                None
            }
            State::Speaking {
                silent_frames,
                speech_frames,
                frames,
                ..
            } => {
                self.current.extend(frame);
                *frames += 1;
                if is_speech {
                    *silent_frames = 0;
                    *speech_frames += 1;
                } else {
                    *silent_frames += 1;
                }
                let ended = *silent_frames >= self.hangover_frames;
                let too_long = *frames >= self.max_frames;
                if ended || too_long {
                    self.finish()
                } else {
                    None
                }
            }
        }
    }

    /// Close the utterance in progress and return it if it had enough speech.
    fn finish(&mut self) -> Option<Chunk> {
        let State::Speaking {
            start_frame,
            speech_frames,
            ..
        } = self.state
        else {
            return None;
        };
        self.state = State::Silent;
        let samples = std::mem::take(&mut self.current);
        if speech_frames < self.min_speech_frames {
            return None;
        }
        Some(Chunk {
            start_ms: start_frame * self.frame_ms,
            samples,
        })
    }
}

fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f32 = frame.iter().map(|x| x * x).sum();
    (sum / frame.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    /// `ms` of a steady tone at `level` (RMS about `level`).
    fn tone(ms: u32, level: f32) -> Vec<f32> {
        let n = (RATE * ms / 1000) as usize;
        // A square wave at `level` has RMS `level`.
        (0..n)
            .map(|i| if (i / 40) % 2 == 0 { level } else { -level })
            .collect()
    }

    fn silence(ms: u32) -> Vec<f32> {
        vec![0.0; (RATE * ms / 1000) as usize]
    }

    fn speech(ms: u32) -> Vec<f32> {
        tone(ms, 0.2)
    }

    #[test]
    fn silence_produces_nothing() {
        let mut c = Chunker::new(RATE);
        assert!(c.push(&silence(10_000)).is_empty());
        assert!(c.flush().is_none());
    }

    #[test]
    fn a_phrase_followed_by_a_pause_is_one_chunk() {
        let mut c = Chunker::new(RATE);
        let mut input = silence(500);
        input.extend(speech(1_200));
        input.extend(silence(HANGOVER_MS + 100));
        let chunks = c.push(&input);
        assert_eq!(chunks.len(), 1);
        // The chunk starts a little before the speech, by the pre-roll, and
        // not at zero.
        assert!(chunks[0].start_ms >= 500 - PRE_ROLL_MS as u64 - 30);
        assert!(chunks[0].start_ms <= 500);
        assert!(chunks[0].samples.len() as u32 >= RATE * 1_200 / 1000);
    }

    #[test]
    fn a_pause_shorter_than_the_hangover_does_not_split_a_sentence() {
        let mut c = Chunker::new(RATE);
        let mut input = speech(800);
        input.extend(silence(HANGOVER_MS / 2));
        input.extend(speech(800));
        input.extend(silence(HANGOVER_MS + 50));
        assert_eq!(c.push(&input).len(), 1);
    }

    #[test]
    fn a_click_shorter_than_the_minimum_is_dropped() {
        let mut c = Chunker::new(RATE);
        let mut input = speech(200);
        input.extend(silence(HANGOVER_MS + 50));
        assert!(c.push(&input).is_empty());
    }

    #[test]
    fn a_long_monologue_is_cut_at_the_maximum() {
        let mut c = Chunker::new(RATE);
        let chunks = c.push(&speech(MAX_UTTERANCE_MS * 2 + 500));
        assert!(chunks.len() >= 2, "got {} chunks", chunks.len());
        for chunk in &chunks {
            assert!(chunk.samples.len() as u32 <= RATE * (MAX_UTTERANCE_MS + FRAME_MS) / 1000);
        }
    }

    #[test]
    fn flush_emits_a_phrase_still_in_progress_at_hangup() {
        let mut c = Chunker::new(RATE);
        assert!(c.push(&speech(1_000)).is_empty());
        let last = c.flush().expect("the unfinished phrase");
        assert!(last.samples.len() as u32 >= RATE * 1_000 / 1000);
        assert!(c.flush().is_none(), "flush is idempotent");
    }

    #[test]
    fn output_does_not_depend_on_how_the_input_is_split() {
        let mut input = silence(400);
        input.extend(speech(900));
        input.extend(silence(HANGOVER_MS + 200));
        input.extend(speech(600));
        input.extend(silence(HANGOVER_MS + 200));

        let mut whole = Chunker::new(RATE);
        let expected = whole.push(&input);

        let mut split = Chunker::new(RATE);
        let mut got = Vec::new();
        for piece in input.chunks(137) {
            got.extend(split.push(piece));
        }
        assert_eq!(got, expected);
        assert_eq!(expected.len(), 2);
    }

    #[test]
    fn works_at_telephony_rates() {
        let mut c = Chunker::new(8_000);
        let mut input = vec![0.0; 4_000];
        input.extend(tone(1_000, 0.2).iter().step_by(2));
        input.extend(vec![0.0; 8_000]);
        let chunks = c.push(&input);
        assert_eq!(chunks.len(), 1);
    }
}
