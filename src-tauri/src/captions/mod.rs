//! Live captions: utterances cut from a call's audio, transcribed one at a time
//! on this device, and reported as text.
//!
//! The pipeline holds only the utterance in progress and the audio of the chunk
//! being transcribed. Each chunk's samples are dropped as soon as its text is
//! produced, and nothing is written to disk: the captions exist on screen and
//! nowhere else. Turning captions off drops the pipeline, which drops any audio
//! it holds.
//!
//! The transcriber is behind [`ChunkTranscriber`], so the pipeline is tested
//! with a fake and the Whisper model (see `whisper`, behind the `ai` feature)
//! is one implementation.

pub mod chunker;

use chunker::{Chunk, Chunker};

/// One line of captions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caption {
    /// Where the utterance started, in milliseconds from when captions began.
    pub start_ms: u64,
    pub text: String,
}

/// Turns one utterance into text. Implementations run the model; an error is
/// reported as a message and the pipeline carries on with the next chunk.
pub trait ChunkTranscriber: Send {
    fn transcribe(&mut self, chunk: &Chunk) -> Result<String, String>;
}

pub struct CaptionPipeline {
    chunker: Chunker,
    transcriber: Box<dyn ChunkTranscriber>,
    /// Errors from the transcriber, for the log. The pipeline keeps going.
    errors: Vec<String>,
}

impl CaptionPipeline {
    pub fn new(sample_rate: u32, transcriber: Box<dyn ChunkTranscriber>) -> Self {
        Self {
            chunker: Chunker::new(sample_rate),
            transcriber,
            errors: Vec::new(),
        }
    }

    /// Feed mono samples at the pipeline's rate; returns the captions for the
    /// utterances that finished in them.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Caption> {
        let chunks = self.chunker.push(samples);
        self.transcribe_all(chunks)
    }

    /// Caption the utterance still in progress, when the call ends.
    pub fn finish(&mut self) -> Vec<Caption> {
        let chunks: Vec<Chunk> = self.chunker.flush().into_iter().collect();
        self.transcribe_all(chunks)
    }

    /// Take the transcriber errors seen so far.
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    fn transcribe_all(&mut self, chunks: Vec<Chunk>) -> Vec<Caption> {
        let mut out = Vec::new();
        for chunk in chunks {
            match self.transcriber.transcribe(&chunk) {
                Ok(text) => {
                    let text = text.trim().to_string();
                    if !text.is_empty() {
                        out.push(Caption {
                            start_ms: chunk.start_ms,
                            text,
                        });
                    }
                }
                Err(e) => self.errors.push(e),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Says the number of samples it was given, so the tests can see which
    /// chunk produced which caption.
    struct Counting {
        fail_every: Option<usize>,
        calls: usize,
    }

    impl ChunkTranscriber for Counting {
        fn transcribe(&mut self, chunk: &Chunk) -> Result<String, String> {
            self.calls += 1;
            if self
                .fail_every
                .is_some_and(|n| self.calls.is_multiple_of(n))
            {
                return Err(format!("model failed on chunk {}", self.calls));
            }
            Ok(format!("  {} samples  ", chunk.samples.len()))
        }
    }

    fn speech(ms: u32) -> Vec<f32> {
        // Square wave at RMS 0.2, 16 kHz.
        (0..16 * ms as usize)
            .map(|i| if (i / 40) % 2 == 0 { 0.2 } else { -0.2 })
            .collect()
    }

    fn silence(ms: u32) -> Vec<f32> {
        vec![0.0; 16 * ms as usize]
    }

    #[test]
    fn each_phrase_becomes_one_trimmed_caption_with_its_start() {
        let mut p = CaptionPipeline::new(
            16_000,
            Box::new(Counting {
                fail_every: None,
                calls: 0,
            }),
        );
        let mut input = silence(1_000);
        input.extend(speech(1_000));
        input.extend(silence(800));
        let captions = p.push(&input);
        assert_eq!(captions.len(), 1);
        assert!(captions[0].text.ends_with("samples"));
        assert!(!captions[0].text.starts_with(' '));
        // The pre-roll is 300 ms before the first speech frame at about 1 s.
        assert!(captions[0].start_ms >= 600 && captions[0].start_ms <= 1_000);
    }

    #[test]
    fn a_failing_chunk_is_reported_and_the_next_one_still_captions() {
        let mut p = CaptionPipeline::new(
            16_000,
            Box::new(Counting {
                fail_every: Some(2),
                calls: 0,
            }),
        );
        let mut input = Vec::new();
        for _ in 0..3 {
            input.extend(speech(1_000));
            input.extend(silence(800));
        }
        let captions = p.push(&input);
        assert_eq!(captions.len(), 2);
        assert_eq!(p.take_errors(), vec!["model failed on chunk 2".to_string()]);
        assert!(p.take_errors().is_empty());
    }

    #[test]
    fn finish_captions_the_phrase_that_was_still_open() {
        let mut p = CaptionPipeline::new(
            16_000,
            Box::new(Counting {
                fail_every: None,
                calls: 0,
            }),
        );
        assert!(p.push(&speech(1_000)).is_empty());
        assert_eq!(p.finish().len(), 1);
        assert!(p.finish().is_empty());
    }

    struct Blank;
    impl ChunkTranscriber for Blank {
        fn transcribe(&mut self, _: &Chunk) -> Result<String, String> {
            Ok("   ".into())
        }
    }

    #[test]
    fn whitespace_only_text_is_not_a_caption() {
        let mut p = CaptionPipeline::new(16_000, Box::new(Blank));
        let mut input = speech(1_000);
        input.extend(silence(800));
        assert!(p.push(&input).is_empty());
    }
}
