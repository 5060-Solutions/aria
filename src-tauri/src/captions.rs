//! Live captions: on-device speech to text while a call is in progress.
//!
//! The pipeline per call is
//!
//! ```text
//!   tap (20 ms frames, codec rate)
//!     -> ingest thread: resample to 16 kHz, cut into speech chunks (VAD)
//!     -> bounded chunk queue
//!     -> one transcriber thread: Whisper on a chunk, emit a caption line
//! ```
//!
//! The ingest side never waits for the transcriber, so a slow model costs
//! captions (counted as skipped chunks), never audio. Nothing runs on the audio
//! path or on the async runtime's core threads: both stages are plain threads.
//! Captions live in memory and in events to the call screen; this module writes
//! no audio and no text to disk.

use serde::{Deserialize, Serialize};

/// Sample rate the recognizer wants.
pub const RECOGNIZER_RATE: u32 = 16_000;

/// Length of one VAD analysis frame, which is also the tap's frame length.
const FRAME_MS: u64 = 20;
const FRAME_SAMPLES: usize = (RECOGNIZER_RATE as u64 * FRAME_MS / 1000) as usize;

/// A stretch of speech cut from the stream, ready for the recognizer.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// Mono 16 kHz.
    pub samples: Vec<i16>,
    /// Position in the stream, from the count of samples seen (not a clock).
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Tunables for [`VadChunker`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    /// Quietest RMS (16-bit scale) that can count as speech, whatever the
    /// noise estimate says.
    pub min_speech_rms: f32,
    /// Speech must exceed the tracked noise floor by this factor.
    pub noise_factor: f32,
    /// Silence that closes a chunk.
    pub hangover_ms: u64,
    /// Voiced audio below this is a click or a breath, not a caption.
    pub min_speech_ms: u64,
    /// A chunk is cut at this length even mid-speech, so captions keep
    /// arriving while someone talks without pausing.
    pub max_chunk_ms: u64,
    /// Audio kept from before speech was detected, so first words survive.
    pub preroll_ms: u64,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            min_speech_rms: 300.0,
            noise_factor: 3.0,
            hangover_ms: 500,
            min_speech_ms: 240,
            max_chunk_ms: 6_000,
            preroll_ms: 200,
        }
    }
}

/// Trailing audio kept after the last voiced frame, so word endings survive.
const TAIL_PAD_MS: u64 = 100;

/// A chunk being collected.
struct OpenChunk {
    start_sample: u64,
    samples: Vec<i16>,
    voiced_frames: u64,
    silent_run: u64,
    /// Length of `samples` just after the last voiced frame.
    voiced_end: usize,
}

/// Energy-based voice activity detection that cuts a 16 kHz stream into
/// speech chunks. Deterministic and dependency-free, so it is tested with
/// synthetic audio.
pub struct VadChunker {
    config: VadConfig,
    /// Input not yet a whole frame.
    pending: Vec<i16>,
    /// Samples consumed in whole frames: the stream clock.
    position: u64,
    preroll: std::collections::VecDeque<Vec<i16>>,
    open: Option<OpenChunk>,
    /// Running estimate of the level of the quiet between speech.
    noise_floor: f32,
}

fn ms_to_samples(ms: u64) -> u64 {
    ms * u64::from(RECOGNIZER_RATE) / 1000
}

fn samples_to_ms(samples: u64) -> u64 {
    samples * 1000 / u64::from(RECOGNIZER_RATE)
}

fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum / frame.len() as f64).sqrt() as f32
}

impl VadChunker {
    pub fn new(config: VadConfig) -> Self {
        Self {
            config,
            pending: Vec::with_capacity(FRAME_SAMPLES),
            position: 0,
            preroll: std::collections::VecDeque::new(),
            open: None,
            noise_floor: 0.0,
        }
    }

    /// Feed audio; returns the chunks that closed.
    pub fn push(&mut self, samples: &[i16]) -> Vec<Chunk> {
        let mut out = Vec::new();
        let mut rest = samples;
        while !rest.is_empty() {
            let need = FRAME_SAMPLES - self.pending.len();
            let take = need.min(rest.len());
            self.pending.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.pending.len() == FRAME_SAMPLES {
                let frame = std::mem::take(&mut self.pending);
                out.extend(self.frame(frame));
                self.pending = Vec::with_capacity(FRAME_SAMPLES);
            }
        }
        out
    }

    /// Close and return the chunk in progress, if it holds enough speech.
    pub fn finish(&mut self) -> Option<Chunk> {
        self.pending.clear();
        self.preroll.clear();
        self.close()
    }

    /// Account for `ms` of audio that never arrived: close the chunk in
    /// progress (so two sides of a hole are not spliced) and move the clock.
    pub fn skip(&mut self, ms: u64) -> Option<Chunk> {
        let closed = self.finish();
        self.position += ms_to_samples(ms);
        closed
    }

    fn threshold(&self) -> f32 {
        self.config
            .min_speech_rms
            .max(self.noise_floor * self.config.noise_factor)
    }

    fn frame(&mut self, frame: Vec<i16>) -> Option<Chunk> {
        let start = self.position;
        self.position += FRAME_SAMPLES as u64;
        let voiced = rms(&frame) > self.threshold();

        let Some(open) = self.open.as_mut() else {
            if voiced {
                let mut samples: Vec<i16> = self.preroll.drain(..).flatten().collect();
                let start_sample = start - samples.len() as u64;
                samples.extend_from_slice(&frame);
                let voiced_end = samples.len();
                self.open = Some(OpenChunk {
                    start_sample,
                    samples,
                    voiced_frames: 1,
                    silent_run: 0,
                    voiced_end,
                });
            } else {
                // Only the quiet between speech says what quiet is.
                self.noise_floor = self.noise_floor * 0.98 + rms(&frame) * 0.02;
                let keep = (self.config.preroll_ms / FRAME_MS).max(1) as usize;
                self.preroll.push_back(frame);
                while self.preroll.len() > keep {
                    self.preroll.pop_front();
                }
            }
            return None;
        };

        open.samples.extend_from_slice(&frame);
        if voiced {
            open.voiced_frames += 1;
            open.silent_run = 0;
            open.voiced_end = open.samples.len();
        } else {
            open.silent_run += 1;
        }
        let too_long = samples_to_ms(open.samples.len() as u64) >= self.config.max_chunk_ms;
        let quiet_long_enough = open.silent_run * FRAME_MS >= self.config.hangover_ms;
        if too_long || quiet_long_enough {
            return self.close();
        }
        None
    }

    fn close(&mut self) -> Option<Chunk> {
        let mut open = self.open.take()?;
        if open.voiced_frames * FRAME_MS < self.config.min_speech_ms {
            return None;
        }
        let keep = open.voiced_end + ms_to_samples(TAIL_PAD_MS) as usize;
        open.samples.truncate(keep);
        let end_sample = open.start_sample + open.samples.len() as u64;
        Some(Chunk {
            samples: open.samples,
            start_ms: samples_to_ms(open.start_sample),
            end_ms: samples_to_ms(end_sample),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    Remote,
    Local,
}

/// A caption line, as sent to the call screen.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionLine {
    pub call_id: String,
    /// Increases with each line of a call.
    pub id: u64,
    pub speaker: Speaker,
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// How long the recognizer took on this chunk.
    pub transcribe_ms: u64,
}

/// What was lost along the way. Counted, never fatal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptionStats {
    /// Tap frames (20 ms each) the audio side dropped because we fell behind.
    pub dropped_frames: u64,
    /// Speech chunks skipped because the recognizer had a backlog.
    pub skipped_chunks: u64,
    /// Chunks the recognizer failed on.
    pub failed_chunks: u64,
}

/// Where lines and status go. The app's implementation emits Tauri events.
pub trait CaptionSink: Send + Sync + 'static {
    fn line(&self, line: CaptionLine);
    /// `running` is false once, when the session has ended.
    fn status(&self, call_id: &str, running: bool, stats: CaptionStats);
}

/// A live source of tap frames.
pub trait FrameSource: Send + 'static {
    fn recv(
        &mut self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Option<rtp_engine::AudioTapFrame>> + Send + '_>,
    >;
    fn dropped_frames(&self) -> u64;
}

/// Speech to text for one chunk of 16 kHz mono audio. Blocking, and slow.
pub trait ChunkTranscriber: Send + 'static {
    fn transcribe(&mut self, samples: &[i16]) -> Result<String, String>;
}

/// The taps of one call.
pub struct Sources {
    pub remote: Box<dyn FrameSource>,
    pub mic: Option<Box<dyn FrameSource>>,
}

/// Chunks that may wait for the recognizer. More than this and new speech is
/// skipped (and counted) rather than letting captions fall further behind.
const CHUNK_QUEUE: usize = 4;

/// A chunk on its way to the recognizer.
struct Job {
    speaker: Speaker,
    chunk: Chunk,
}

/// State the threads of one session share.
struct Shared {
    cancel: tokio_util::sync::CancellationToken,
    finished: std::sync::atomic::AtomicBool,
    next_id: std::sync::atomic::AtomicU64,
    /// Latest drop count of each tap: remote, then microphone.
    dropped: [std::sync::atomic::AtomicU64; 2],
    skipped: std::sync::atomic::AtomicU64,
    failed: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn stats(&self) -> CaptionStats {
        use std::sync::atomic::Ordering::Relaxed;
        CaptionStats {
            dropped_frames: self.dropped[0].load(Relaxed) + self.dropped[1].load(Relaxed),
            skipped_chunks: self.skipped.load(Relaxed),
            failed_chunks: self.failed.load(Relaxed),
        }
    }
}

/// A chunk quieter than this (RMS, 16-bit scale) is mostly line noise, and
/// Whisper tends to invent sign-offs for it.
const LOW_ENERGY_RMS: f32 = 200.0;

/// Phrases Whisper is known to produce on silence and noise. Matched on the
/// whole text, ignoring case and punctuation, whatever the chunk's energy.
const FILLERS: [&str; 7] = [
    "you",
    "bye",
    "bye bye",
    "thank you",
    "thanks",
    "thanks for watching",
    "thank you for watching",
];

/// Longer invented phrases, dropped only when the chunk is quiet.
const QUIET_PHRASES: [&str; 4] = [
    "thanks for watching",
    "thank you for watching",
    "subtitles by",
    "amara org",
];

/// The text in lower case with punctuation and extra spaces removed.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the recognizer says about silence and music, which is not a caption,
/// and the stock phrases it makes up for noise. `samples` is the chunk the text
/// came from: its energy tells a real sign-off from an invented one.
fn caption_text(raw: &str, samples: &[i16]) -> Option<String> {
    let text = raw.trim();
    let bracketed = |open: char, close: char| text.starts_with(open) && text.ends_with(close);
    if text.is_empty() || bracketed('[', ']') || bracketed('(', ')') || bracketed('*', '*') {
        return None;
    }
    let plain = plain(text);
    if FILLERS.contains(&plain.as_str()) {
        return None;
    }
    if rms(samples) < LOW_ENERGY_RMS && QUIET_PHRASES.iter().any(|p| plain.contains(p)) {
        return None;
    }
    Some(text.to_string())
}

/// One call's captioning, running on its own threads.
pub struct CaptionSession {
    shared: std::sync::Arc<Shared>,
}

impl CaptionSession {
    /// Start captioning. `handle` is only used to wait on the taps, from
    /// threads of our own.
    pub fn start(
        call_id: String,
        sources: Sources,
        transcriber: Box<dyn ChunkTranscriber>,
        sink: std::sync::Arc<dyn CaptionSink>,
        handle: tokio::runtime::Handle,
    ) -> Self {
        let shared = std::sync::Arc::new(Shared {
            cancel: tokio_util::sync::CancellationToken::new(),
            finished: std::sync::atomic::AtomicBool::new(false),
            next_id: std::sync::atomic::AtomicU64::new(0),
            dropped: [
                std::sync::atomic::AtomicU64::new(0),
                std::sync::atomic::AtomicU64::new(0),
            ],
            skipped: std::sync::atomic::AtomicU64::new(0),
            failed: std::sync::atomic::AtomicU64::new(0),
        });
        let (jobs, queue) = std::sync::mpsc::sync_channel::<Job>(CHUNK_QUEUE);

        let spawn_ingest = |source: Box<dyn FrameSource>, speaker: Speaker, slot: usize| {
            let (shared, jobs, handle) = (shared.clone(), jobs.clone(), handle.clone());
            std::thread::Builder::new()
                .name(format!("captions-ingest-{speaker:?}"))
                .spawn(move || ingest(&handle, source, speaker, slot, &shared, &jobs))
                .map_err(|e| log::error!("captions: could not start ingest thread: {e}"))
                .ok();
        };
        spawn_ingest(sources.remote, Speaker::Remote, 0);
        if let Some(mic) = sources.mic {
            spawn_ingest(mic, Speaker::Local, 1);
        }
        // Only the ingest threads hold senders now, so the transcriber thread
        // ends when the last of them does.
        drop(jobs);

        let worker_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("captions-transcribe".to_string())
            .spawn(move || transcribe_loop(&call_id, transcriber, &queue, &worker_shared, &*sink));
        if let Err(e) = spawned {
            log::error!("captions: could not start transcriber thread: {e}");
            shared.cancel.cancel();
            shared
                .finished
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Self { shared }
    }

    /// Ask the session to end. Does not wait: a chunk already in the
    /// recognizer finishes first, and its text is discarded.
    pub fn stop(&self) {
        self.shared.cancel.cancel();
    }

    pub fn is_finished(&self) -> bool {
        self.shared
            .finished
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

impl Drop for CaptionSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Read one tap: resample, cut into speech chunks, queue them. Never waits on
/// the recognizer, so the tap's own queue keeps draining.
fn ingest(
    handle: &tokio::runtime::Handle,
    mut source: Box<dyn FrameSource>,
    speaker: Speaker,
    slot: usize,
    shared: &Shared,
    jobs: &std::sync::mpsc::SyncSender<Job>,
) {
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::mpsc::TrySendError;

    let mut resampler = rtp_engine::AudioTapResampler::new(RECOGNIZER_RATE);
    let mut vad = VadChunker::new(VadConfig::default());
    let mut last_index: Option<u64> = None;

    // False when the recognizer's queue is gone and there is no point going on.
    let queue = |chunk: Option<Chunk>| -> bool {
        let Some(chunk) = chunk else { return true };
        match jobs.try_send(Job { speaker, chunk }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                shared.skipped.fetch_add(1, Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    };

    loop {
        let frame = handle.block_on(async {
            tokio::select! {
                biased;
                () = shared.cancel.cancelled() => None,
                frame = source.recv() => frame,
            }
        });
        shared.dropped[slot].store(source.dropped_frames(), Relaxed);
        let Some(frame) = frame else { break };

        // A jump in the index is audio the tap dropped. Close the chunk on
        // this side of the hole so the two halves are not spliced.
        if let Some(prev) = last_index.filter(|&prev| frame.index > prev + 1) {
            if !queue(vad.skip((frame.index - prev - 1) * FRAME_MS)) {
                return;
            }
        }
        last_index = Some(frame.index);

        for chunk in vad.push(&resampler.process(&frame)) {
            if !queue(Some(chunk)) {
                return;
            }
        }
    }
    // The call ended mid-sentence: what was said is still a caption. A stop
    // asked for by the user is not an invitation to keep working.
    if !shared.cancel.is_cancelled() {
        queue(vad.finish());
    }
}

/// Recognize queued chunks one at a time, on this thread only.
fn transcribe_loop(
    call_id: &str,
    mut transcriber: Box<dyn ChunkTranscriber>,
    queue: &std::sync::mpsc::Receiver<Job>,
    shared: &Shared,
    sink: &dyn CaptionSink,
) {
    use std::sync::atomic::Ordering::{Relaxed, Release};

    for job in queue {
        if shared.cancel.is_cancelled() {
            break;
        }
        let started = std::time::Instant::now();
        let result = transcriber.transcribe(&job.chunk.samples);
        // The call ended or captions were turned off while this ran: the text
        // belongs to something that is over.
        if shared.cancel.is_cancelled() {
            break;
        }
        match result {
            Ok(raw) => {
                if let Some(text) = caption_text(&raw, &job.chunk.samples) {
                    sink.line(CaptionLine {
                        call_id: call_id.to_string(),
                        id: shared.next_id.fetch_add(1, Relaxed),
                        speaker: job.speaker,
                        text,
                        start_ms: job.chunk.start_ms,
                        end_ms: job.chunk.end_ms,
                        transcribe_ms: u64::try_from(started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                    });
                }
            }
            Err(e) => {
                log::warn!("captions: could not transcribe a chunk: {e}");
                shared.failed.fetch_add(1, Relaxed);
            }
        }
        sink.status(call_id, true, shared.stats());
    }
    // Dropping the transcriber here frees the model.
    drop(transcriber);
    sink.status(call_id, false, shared.stats());
    shared.finished.store(true, Release);
}

// ── settings, gating and the per-call manager ───────────────────────────────

/// The two switches. Both are off until the user turns them on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptionSettings {
    /// "Live captions".
    pub enabled: bool,
    /// "Caption my side too": also tap the microphone.
    pub include_mine: bool,
}

impl CaptionSettings {
    /// A missing or damaged file is "off": captions listen to a call, so
    /// anything unclear must not turn them on.
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Why captions did not start. The code is what the call screen matches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptionError {
    /// The "Live captions" setting is off.
    Disabled,
    /// This build was made without on-device transcription.
    AiUnavailable,
    /// No speech model is installed.
    ModelMissing,
    /// The call has no media session to tap (not connected yet, or over).
    NoMedia,
    /// The recognizer could not be started.
    Engine(String),
    /// A stop (hold, hang-up, setting change) or a newer start came while this
    /// one was loading the model, so it was abandoned.
    Canceled,
}

impl CaptionError {
    pub fn code(&self) -> String {
        match self {
            Self::Disabled => "disabled".to_string(),
            Self::AiUnavailable => "ai-unavailable".to_string(),
            Self::ModelMissing => "model-missing".to_string(),
            Self::NoMedia => "no-media".to_string(),
            Self::Engine(e) => format!("engine: {e}"),
            Self::Canceled => "canceled".to_string(),
        }
    }
}

/// Whether captions may start at all: the setting is on and the build has
/// transcription. Checked before anything is loaded or subscribed.
pub fn gate(settings: &CaptionSettings, ai_built: bool) -> Result<(), CaptionError> {
    if !settings.enabled {
        return Err(CaptionError::Disabled);
    }
    if !ai_built {
        return Err(CaptionError::AiUnavailable);
    }
    Ok(())
}

/// One loaded recognizer shared by every session that uses the same model.
/// It holds only a weak reference, so the model is freed when the last session
/// drops it, and the lock is held across a load, so two starts at once never
/// leave two copies resident.
#[cfg(any(feature = "ai", test))]
pub struct ModelCache<T: ?Sized> {
    slot: std::sync::Mutex<Option<(String, std::sync::Weak<T>)>>,
}

#[cfg(any(feature = "ai", test))]
impl<T: ?Sized> ModelCache<T> {
    pub const fn new() -> Self {
        Self {
            slot: std::sync::Mutex::new(None),
        }
    }

    /// The model called `key`: the loaded one if some session still holds it,
    /// else whatever `load` makes.
    pub fn get_or_load(
        &self,
        key: &str,
        load: impl FnOnce() -> Result<std::sync::Arc<T>, CaptionError>,
    ) -> Result<std::sync::Arc<T>, CaptionError> {
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((k, weak)) = slot.as_ref() {
            if k == key {
                if let Some(model) = weak.upgrade() {
                    return Ok(model);
                }
            }
        }
        let model = load()?;
        *slot = Some((key.to_string(), std::sync::Arc::downgrade(&model)));
        Ok(model)
    }
}

#[cfg(any(feature = "ai", test))]
impl<T: ?Sized> Default for ModelCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Hands out a call's taps. The SIP manager is the real one.
pub trait TapProvider: Sync {
    /// `None` when the call has no media session.
    fn subscribe(
        &self,
        call_id: &str,
        include_mic: bool,
    ) -> impl std::future::Future<Output = Option<Sources>> + Send;
}

/// Tap queue depth: 5 seconds of 20 ms frames. A recognizer that stalls
/// longer than that loses audio, which is counted.
const TAP_CAPACITY: usize = 250;

impl FrameSource for rtp_engine::AudioTapReceiver {
    fn recv(
        &mut self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Option<rtp_engine::AudioTapFrame>> + Send + '_>,
    > {
        Box::pin(rtp_engine::AudioTapReceiver::recv(self))
    }

    fn dropped_frames(&self) -> u64 {
        rtp_engine::AudioTapReceiver::dropped_frames(self)
    }
}

impl TapProvider for crate::sip::SipManager {
    async fn subscribe(&self, call_id: &str, include_mic: bool) -> Option<Sources> {
        let (remote, mic) = self
            .subscribe_audio_taps(call_id, include_mic, TAP_CAPACITY)
            .await?;
        Some(Sources {
            remote: Box::new(remote),
            mic: mic.map(|m| Box::new(m) as Box<dyn FrameSource>),
        })
    }
}

/// Every call's captioning, and the settings that gate it.
pub struct CaptionManager {
    settings_path: Option<std::path::PathBuf>,
    settings: std::sync::Mutex<CaptionSettings>,
    sessions: std::sync::Mutex<std::collections::HashMap<String, CaptionSession>>,
    /// The start in flight for each call, by ticket. A stop, or a newer start,
    /// takes the ticket away, and the start then abandons itself instead of
    /// subscribing to a call that has since been held or ended.
    pending: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    /// Calls captions were started on and not stopped since. A media
    /// replacement resubscribes these, and nothing else. Changed only under
    /// the `sessions` lock, so a stop and a start cannot disagree about it.
    wanted: std::sync::Mutex<std::collections::HashSet<String>>,
    next_ticket: std::sync::atomic::AtomicU64,
}

impl CaptionManager {
    pub fn new(settings_path: Option<std::path::PathBuf>) -> Self {
        let settings = settings_path
            .as_deref()
            .map(CaptionSettings::load)
            .unwrap_or_default();
        Self {
            settings_path,
            settings: std::sync::Mutex::new(settings),
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            wanted: std::sync::Mutex::new(std::collections::HashSet::new()),
            next_ticket: std::sync::atomic::AtomicU64::new(1),
        }
    }

    pub fn settings(&self) -> CaptionSettings {
        *self.settings.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Save new settings. Any change ends the captions now running: they were
    /// started under the old settings, and the call screen starts them again
    /// under the new ones (which, for "off", means not at all).
    pub fn set_settings(&self, settings: CaptionSettings) -> Result<CaptionSettings, String> {
        if let Some(path) = self.settings_path.as_deref() {
            settings.save(path).map_err(|e| e.to_string())?;
        }
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings;
        self.stop_all();
        Ok(settings)
    }

    /// Start captioning a call: the setting and the build are checked first,
    /// then the model is loaded (slowly, off the runtime), and only then is
    /// the call tapped, so nothing listens to a call that cannot be captioned.
    pub async fn start<P: TapProvider>(
        &self,
        call_id: &str,
        ai_built: bool,
        load_transcriber: impl FnOnce() -> Result<Box<dyn ChunkTranscriber>, CaptionError>
            + Send
            + 'static,
        provider: &P,
        sink: std::sync::Arc<dyn CaptionSink>,
        handle: tokio::runtime::Handle,
    ) -> Result<(), CaptionError> {
        gate(&self.settings(), ai_built)?;
        let ticket = self
            .next_ticket
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(call_id.to_string(), ticket);
        let result = self
            .start_with_ticket(
                call_id,
                ticket,
                ai_built,
                load_transcriber,
                provider,
                sink,
                handle,
            )
            .await;
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        if pending.get(call_id) == Some(&ticket) {
            pending.remove(call_id);
        }
        result
    }

    fn is_current(&self, call_id: &str, ticket: u64) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(call_id)
            == Some(&ticket)
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_with_ticket<P: TapProvider>(
        &self,
        call_id: &str,
        ticket: u64,
        ai_built: bool,
        load_transcriber: impl FnOnce() -> Result<Box<dyn ChunkTranscriber>, CaptionError>
            + Send
            + 'static,
        provider: &P,
        sink: std::sync::Arc<dyn CaptionSink>,
        handle: tokio::runtime::Handle,
    ) -> Result<(), CaptionError> {
        let transcriber = tokio::task::spawn_blocking(load_transcriber)
            .await
            .map_err(|e| CaptionError::Engine(e.to_string()))??;
        // Loading takes seconds, during which the setting may have been
        // turned off, or the call held or ended. Check again; the stop wins.
        let settings = self.settings();
        gate(&settings, ai_built)?;
        if !self.is_current(call_id, ticket) {
            return Err(CaptionError::Canceled);
        }
        let sources = provider
            .subscribe(call_id, settings.include_mine)
            .await
            .ok_or(CaptionError::NoMedia)?;
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        // The subscribe above is another await, so look once more. `stop`
        // revokes the ticket before it takes this lock, so a stop either
        // lands before this check or finds the session inserted below.
        if !self.is_current(call_id, ticket) {
            return Err(CaptionError::Canceled);
        }
        let session =
            CaptionSession::start(call_id.to_string(), sources, transcriber, sink, handle);
        sessions.retain(|_, s| !s.is_finished());
        if let Some(old) = sessions.insert(call_id.to_string(), session) {
            old.stop();
        }
        self.wanted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(call_id.to_string());
        Ok(())
    }

    /// The call's media session was replaced (a re-INVITE moved it). The taps
    /// of the old session are gone with it, so captions that are wanted for
    /// the call are subscribed to the new one. A call not being captioned is
    /// left alone: the call screen decides when captions start.
    pub async fn media_replaced<P: TapProvider>(
        &self,
        call_id: &str,
        ai_built: bool,
        load_transcriber: impl FnOnce() -> Result<Box<dyn ChunkTranscriber>, CaptionError>
            + Send
            + 'static,
        provider: &P,
        sink: std::sync::Arc<dyn CaptionSink>,
        handle: tokio::runtime::Handle,
    ) -> Result<(), CaptionError> {
        let wanted = self
            .wanted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(call_id);
        if !wanted {
            return Ok(());
        }
        self.start(call_id, ai_built, load_transcriber, provider, sink, handle)
            .await
    }

    #[cfg(test)]
    pub fn is_running(&self, call_id: &str) -> bool {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions.retain(|_, s| !s.is_finished());
        sessions.contains_key(call_id)
    }

    pub fn stop(&self, call_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(call_id);
        let removed = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            self.wanted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(call_id);
            sessions.remove(call_id)
        };
        if let Some(session) = removed {
            session.stop();
        }
    }

    pub fn stop_all(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        let all: Vec<CaptionSession> = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            self.wanted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            sessions.drain().map(|(_, s)| s).collect()
        };
        for session in all {
            session.stop();
        }
    }
}

/// Carries lines and status to the call screen as Tauri events.
pub struct TauriSink {
    pub app: tauri::AppHandle,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatusEvent<'a> {
    call_id: &'a str,
    running: bool,
    #[serde(flatten)]
    stats: CaptionStats,
}

impl CaptionSink for TauriSink {
    fn line(&self, line: CaptionLine) {
        use tauri::Emitter;
        if let Err(e) = self.app.emit_to("main", "call-caption", &line) {
            log::warn!("captions: could not emit a line: {e}");
        }
    }

    fn status(&self, call_id: &str, running: bool, stats: CaptionStats) {
        use tauri::Emitter;
        let event = StatusEvent {
            call_id,
            running,
            stats,
        };
        if let Err(e) = self.app.emit_to("main", "call-caption-status", &event) {
            log::warn!("captions: could not emit status: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ms` of a 200 Hz tone at about 3000 RMS, standing in for speech.
    fn tone(ms: u64) -> Vec<i16> {
        let n = (RECOGNIZER_RATE as u64 * ms / 1000) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / RECOGNIZER_RATE as f32;
                ((t * 200.0 * std::f32::consts::TAU).sin() * 4_200.0) as i16
            })
            .collect()
    }

    fn silence(ms: u64) -> Vec<i16> {
        vec![0; (RECOGNIZER_RATE as u64 * ms / 1000) as usize]
    }

    fn run(parts: &[Vec<i16>]) -> Vec<Chunk> {
        let mut v = VadChunker::new(VadConfig::default());
        let mut out = Vec::new();
        for p in parts {
            out.extend(v.push(p));
        }
        out.extend(v.finish());
        out
    }

    #[test]
    fn silence_alone_yields_no_chunks() {
        assert!(run(&[silence(5_000)]).is_empty());
    }

    #[test]
    fn one_utterance_becomes_one_chunk_with_preroll_and_hangover() {
        let chunks = run(&[silence(1_000), tone(1_000), silence(2_000)]);
        assert_eq!(chunks.len(), 1);
        let c = &chunks[0];
        // Starts a little before the speech at 1000 ms, ends after the hangover.
        assert!((780..=1_000).contains(&c.start_ms), "start {}", c.start_ms);
        assert!((1_900..=2_100).contains(&c.end_ms), "end {}", c.end_ms);
        assert_eq!(
            c.samples.len() as u64,
            (c.end_ms - c.start_ms) * RECOGNIZER_RATE as u64 / 1000
        );
    }

    #[test]
    fn a_pause_longer_than_the_hangover_splits_two_utterances() {
        let chunks = run(&[tone(800), silence(1_500), tone(800), silence(1_000)]);
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].end_ms <= chunks[1].start_ms);
    }

    #[test]
    fn a_short_pause_does_not_split_an_utterance() {
        let chunks = run(&[tone(600), silence(200), tone(600), silence(1_000)]);
        assert_eq!(chunks.len(), 1);
    }

    #[test]
    fn a_click_is_not_speech() {
        assert!(run(&[silence(500), tone(60), silence(2_000)]).is_empty());
    }

    #[test]
    fn continuous_speech_is_cut_at_the_maximum_chunk_length() {
        let chunks = run(&[tone(15_000), silence(1_000)]);
        assert!(chunks.len() >= 3, "{} chunks", chunks.len());
        for c in &chunks {
            assert!(
                c.end_ms - c.start_ms <= 6_200,
                "{:?}",
                (c.start_ms, c.end_ms)
            );
        }
    }

    #[test]
    fn splitting_the_input_arbitrarily_gives_the_same_chunks() {
        let whole: Vec<i16> = [
            silence(500),
            tone(900),
            silence(1_200),
            tone(700),
            silence(900),
        ]
        .concat();
        let reference = run(std::slice::from_ref(&whole));
        // 7-sample slices do not line up with 20 ms frames.
        let sliced: Vec<Vec<i16>> = whole.chunks(7).map(<[i16]>::to_vec).collect();
        assert_eq!(run(&sliced), reference);
    }

    #[test]
    fn steady_low_level_noise_is_not_speech() {
        // About 100 RMS of hiss, well under the floor.
        let hiss: Vec<i16> = (0..RECOGNIZER_RATE as usize * 4)
            .map(|i| if i % 2 == 0 { 100 } else { -100 })
            .collect();
        assert!(run(&[hiss]).is_empty());
    }

    #[test]
    fn a_hole_in_the_stream_closes_the_chunk_and_moves_the_clock() {
        let mut v = VadChunker::new(VadConfig::default());
        assert!(v.push(&tone(1_000)).is_empty());
        let closed = v.skip(400).expect("speech before the hole is kept");
        assert_eq!(closed.start_ms, 0);
        assert_eq!(closed.end_ms, 1_000);
        // Speech after the hole starts at 1400 ms, not 1000 ms.
        let mut after = v.push(&tone(600));
        after.extend(v.push(&silence(1_000)));
        assert_eq!(after.len(), 1);
        assert!(after[0].start_ms >= 1_400 - 200);
        assert!(after[0].start_ms <= 1_400);
    }

    // ── pipeline ────────────────────────────────────────────────────────────

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use rtp_engine::AudioTapFrame;
    use tokio::sync::mpsc;

    struct FakeSource {
        rx: mpsc::Receiver<AudioTapFrame>,
        dropped: Arc<AtomicU64>,
    }

    impl FrameSource for FakeSource {
        fn recv(
            &mut self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<AudioTapFrame>> + Send + '_>>
        {
            Box::pin(self.rx.recv())
        }
        fn dropped_frames(&self) -> u64 {
            self.dropped.load(Ordering::Relaxed)
        }
    }

    /// The feeding end of a fake tap, which numbers frames the way the real
    /// one does.
    struct Feed {
        tx: mpsc::Sender<AudioTapFrame>,
        rate: u32,
        next: u64,
        dropped: Arc<AtomicU64>,
    }

    fn fake_tap(rate: u32, capacity: usize) -> (Feed, FakeSource) {
        let (tx, rx) = mpsc::channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        (
            Feed {
                tx,
                rate,
                next: 0,
                dropped: dropped.clone(),
            },
            FakeSource { rx, dropped },
        )
    }

    impl Feed {
        /// Send `pcm` (16 kHz) as 20 ms frames at this feed's rate.
        async fn send(&mut self, pcm16k: &[i16]) {
            for f in pcm16k.chunks(FRAME_SAMPLES) {
                // Crude, but a 200 Hz tone survives either way.
                let samples: Vec<i16> = if self.rate >= RECOGNIZER_RATE {
                    let rep = (self.rate / RECOGNIZER_RATE) as usize;
                    f.iter()
                        .flat_map(|&s| std::iter::repeat_n(s, rep))
                        .collect()
                } else {
                    let step = (RECOGNIZER_RATE / self.rate) as usize;
                    f.iter().step_by(step).copied().collect()
                };
                let frame = AudioTapFrame {
                    index: self.next,
                    sample_rate: self.rate,
                    samples,
                };
                self.next += 1;
                self.tx.send(frame).await.expect("session stopped reading");
            }
        }
        /// Skip `frames` indices, as when the audio side dropped them.
        fn lose(&mut self, frames: u64) {
            self.next += frames;
            self.dropped.fetch_add(frames, Ordering::Relaxed);
        }
    }

    #[derive(Default)]
    struct TestSink {
        lines: Mutex<Vec<CaptionLine>>,
        status: Mutex<Vec<(bool, CaptionStats)>>,
    }

    impl CaptionSink for TestSink {
        fn line(&self, line: CaptionLine) {
            self.lines.lock().unwrap().push(line);
        }
        fn status(&self, _call_id: &str, running: bool, stats: CaptionStats) {
            self.status.lock().unwrap().push((running, stats));
        }
    }

    impl TestSink {
        fn texts(&self) -> Vec<String> {
            self.lines
                .lock()
                .unwrap()
                .iter()
                .map(|l| l.text.clone())
                .collect()
        }
        fn last_stats(&self) -> CaptionStats {
            self.status.lock().unwrap().last().expect("a status").1
        }
        fn ended(&self) -> bool {
            self.status.lock().unwrap().last().is_some_and(|s| !s.0)
        }
    }

    /// Answers each chunk from a script, then "more".
    struct ScriptedTranscriber {
        answers: std::vec::IntoIter<String>,
        calls: Arc<AtomicU64>,
    }

    impl ChunkTranscriber for ScriptedTranscriber {
        fn transcribe(&mut self, samples: &[i16]) -> Result<String, String> {
            assert!(!samples.is_empty());
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(self.answers.next().unwrap_or_else(|| "more".to_string()))
        }
    }

    fn scripted(answers: &[&str]) -> (Box<dyn ChunkTranscriber>, Arc<AtomicU64>) {
        let calls = Arc::new(AtomicU64::new(0));
        let t = ScriptedTranscriber {
            answers: answers
                .iter()
                .map(|a| (*a).to_string())
                .collect::<Vec<_>>()
                .into_iter(),
            calls: calls.clone(),
        };
        (Box::new(t), calls)
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start(
        sources: Sources,
        transcriber: Box<dyn ChunkTranscriber>,
    ) -> (CaptionSession, Arc<TestSink>) {
        let sink = Arc::new(TestSink::default());
        let session = CaptionSession::start(
            "call-1".to_string(),
            sources,
            transcriber,
            sink.clone(),
            tokio::runtime::Handle::current(),
        );
        (session, sink)
    }

    fn utterance() -> Vec<i16> {
        [silence(300), tone(900), silence(900)].concat()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn speech_on_the_remote_tap_becomes_a_caption_line() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["hello there"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        feed.send(&utterance()).await;
        wait_until("a line", || !sink.texts().is_empty());
        let line = sink.lines.lock().unwrap()[0].clone();
        assert_eq!(line.text, "hello there");
        assert_eq!(line.speaker, Speaker::Remote);
        assert_eq!(line.call_id, "call-1");
        assert!(line.end_ms > line.start_ms);
        session.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn codec_rates_are_resampled_before_the_recognizer_sees_them() {
        for rate in [8_000, 16_000, 48_000] {
            let (mut feed, src) = fake_tap(rate, 64);
            let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
            struct Len(Arc<Mutex<Vec<usize>>>);
            impl ChunkTranscriber for Len {
                fn transcribe(&mut self, s: &[i16]) -> Result<String, String> {
                    self.0.lock().unwrap().push(s.len());
                    Ok("x".into())
                }
            }
            let (session, sink) = start(
                Sources {
                    remote: Box::new(src),
                    mic: None,
                },
                Box::new(Len(seen.clone())),
            );
            feed.send(&utterance()).await;
            wait_until("a line", || !sink.texts().is_empty());
            // About 1.2 s to 1.6 s of speech at 16 kHz, whatever the tap rate.
            let n = seen.lock().unwrap()[0];
            assert!((17_000..=27_000).contains(&n), "{rate} Hz gave {n} samples");
            session.stop();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_microphone_is_captioned_only_when_its_tap_is_given() {
        let (mut remote_feed, remote) = fake_tap(16_000, 64);
        let (mut mic_feed, mic) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["them", "me"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(remote),
                mic: Some(Box::new(mic)),
            },
            t,
        );
        remote_feed.send(&utterance()).await;
        wait_until("remote line", || sink.texts().len() == 1);
        mic_feed.send(&utterance()).await;
        wait_until("local line", || sink.texts().len() == 2);
        let lines = sink.lines.lock().unwrap().clone();
        assert_eq!(lines[0].speaker, Speaker::Remote);
        assert_eq!(lines[1].speaker, Speaker::Local);
        assert!(lines[1].id > lines[0].id);
        session.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_microphone_tap_nothing_local_is_ever_captioned() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["a", "b"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        feed.send(&utterance()).await;
        feed.send(&utterance()).await;
        wait_until("lines", || sink.texts().len() == 2);
        assert!(sink
            .lines
            .lock()
            .unwrap()
            .iter()
            .all(|l| l.speaker == Speaker::Remote));
        session.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn when_the_call_ends_the_tap_closes_and_everything_is_released() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["see you tomorrow"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        // Speech still in progress when the call ends is not lost.
        feed.send(&[silence(300), tone(900)].concat()).await;
        drop(feed);
        wait_until("session end", || session.is_finished());
        assert_eq!(sink.texts(), vec!["see you tomorrow"]);
        assert!(sink.ended());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_ends_the_session_even_though_the_tap_is_still_open() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, calls) = scripted(&[]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        feed.send(&silence(200)).await;
        session.stop();
        wait_until("session end", || session.is_finished());
        assert!(sink.ended());
        // The tap's receiver is gone: nobody is listening any more.
        let frame = AudioTapFrame {
            index: 99,
            sample_rate: 16_000,
            samples: vec![0; 320],
        };
        assert!(feed.tx.send(frame).await.is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_chunk_still_queued_when_stopped_is_not_transcribed() {
        let (mut feed, src) = fake_tap(16_000, 256);
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let calls = Arc::new(AtomicU64::new(0));
        struct Gated(std::sync::mpsc::Receiver<()>, Arc<AtomicU64>);
        impl ChunkTranscriber for Gated {
            fn transcribe(&mut self, _: &[i16]) -> Result<String, String> {
                self.1.fetch_add(1, Ordering::Relaxed);
                let _ = self.0.recv();
                Ok("late".into())
            }
        }
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            Box::new(Gated(gate_rx, calls.clone())),
        );
        for _ in 0..3 {
            feed.send(&utterance()).await;
        }
        wait_until("first chunk in the recognizer", || {
            calls.load(Ordering::Relaxed) == 1
        });
        session.stop();
        drop(gate_tx);
        wait_until("session end", || session.is_finished());
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "queued chunks were still transcribed"
        );
        assert!(
            sink.texts().is_empty(),
            "text after stop must not reach the screen"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dropped_tap_frames_are_counted_and_do_not_stall_anything() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["before", "after"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        feed.send(&[silence(200), tone(700)].concat()).await;
        feed.lose(25);
        feed.send(&[tone(700), silence(900)].concat()).await;
        wait_until("both halves", || sink.texts().len() == 2);
        // The hole splits what was said before from what came after.
        assert_eq!(sink.texts(), vec!["before", "after"]);
        assert_eq!(sink.last_stats().dropped_frames, 25);
        session.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_recognizer_never_stalls_the_tap() {
        // A tiny tap queue: if ingest ever waited on the recognizer, sending
        // would block and the timeout below would fire.
        let (mut feed, src) = fake_tap(16_000, 2);
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        struct Gated(std::sync::mpsc::Receiver<()>);
        impl ChunkTranscriber for Gated {
            fn transcribe(&mut self, _: &[i16]) -> Result<String, String> {
                let _ = self.0.recv();
                Ok("slow".into())
            }
        }
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            Box::new(Gated(gate_rx)),
        );
        let all: Vec<i16> = (0..20).flat_map(|_| utterance()).collect();
        tokio::time::timeout(Duration::from_secs(10), feed.send(&all))
            .await
            .expect("the tap stalled behind the recognizer");
        drop(gate_tx);
        drop(feed);
        wait_until("session end", || session.is_finished());
        assert!(
            sink.last_stats().skipped_chunks >= 10,
            "{:?}",
            sink.last_stats()
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_chunk_is_counted_and_the_next_one_still_works() {
        let (mut feed, src) = fake_tap(16_000, 64);
        struct Flaky(u32);
        impl ChunkTranscriber for Flaky {
            fn transcribe(&mut self, _: &[i16]) -> Result<String, String> {
                self.0 += 1;
                if self.0 == 1 {
                    Err("boom".into())
                } else {
                    Ok("fine".into())
                }
            }
        }
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            Box::new(Flaky(0)),
        );
        feed.send(&utterance()).await;
        feed.send(&utterance()).await;
        wait_until("a line", || sink.texts() == vec!["fine"]);
        assert_eq!(sink.last_stats().failed_chunks, 1);
        session.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn blank_markers_and_empty_text_are_not_shown() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["[BLANK_AUDIO]", "  ", "(music)", " real words "]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        for _ in 0..4 {
            feed.send(&utterance()).await;
        }
        wait_until("the real line", || !sink.texts().is_empty());
        assert_eq!(sink.texts(), vec!["real words"]);
        session.stop();
    }

    // ── settings, gating and the per-call manager ───────────────────────────

    fn temp_settings_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aria-captions-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn settings_are_off_by_default() {
        let s = CaptionSettings::default();
        assert!(!s.enabled);
        assert!(!s.include_mine);
    }

    #[test]
    fn settings_round_trip_through_a_file() {
        let path = temp_settings_path("captions.json");
        let on = CaptionSettings {
            enabled: true,
            include_mine: true,
        };
        on.save(&path).unwrap();
        assert_eq!(CaptionSettings::load(&path), on);
    }

    #[test]
    fn a_missing_or_damaged_settings_file_means_off() {
        let path = temp_settings_path("captions.json");
        assert_eq!(CaptionSettings::load(&path), CaptionSettings::default());
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(CaptionSettings::load(&path), CaptionSettings::default());
        // A file from a build that knew fewer settings keeps its off defaults.
        std::fs::write(&path, br#"{"enabled":true}"#).unwrap();
        assert_eq!(
            CaptionSettings::load(&path),
            CaptionSettings {
                enabled: true,
                include_mine: false
            }
        );
    }

    #[test]
    fn the_gate_needs_the_setting_and_a_build_with_transcription() {
        let off = CaptionSettings::default();
        let on = CaptionSettings {
            enabled: true,
            include_mine: false,
        };
        assert_eq!(gate(&off, true), Err(CaptionError::Disabled));
        assert_eq!(gate(&off, false), Err(CaptionError::Disabled));
        assert_eq!(gate(&on, false), Err(CaptionError::AiUnavailable));
        assert_eq!(gate(&on, true), Ok(()));
    }

    #[test]
    fn refusals_have_stable_codes_for_the_call_screen() {
        assert_eq!(CaptionError::Disabled.code(), "disabled");
        assert_eq!(CaptionError::AiUnavailable.code(), "ai-unavailable");
        assert_eq!(CaptionError::ModelMissing.code(), "model-missing");
        assert_eq!(CaptionError::NoMedia.code(), "no-media");
        assert_eq!(CaptionError::Engine("x".into()).code(), "engine: x");
    }

    /// A call's taps, with the test holding the feeding ends.
    struct FakeProvider {
        asked: Mutex<Vec<(String, bool)>>,
        feeds: Mutex<Vec<Feed>>,
        has_media: bool,
    }

    impl FakeProvider {
        fn new(has_media: bool) -> Self {
            Self {
                asked: Mutex::new(Vec::new()),
                feeds: Mutex::new(Vec::new()),
                has_media,
            }
        }
        fn asks(&self) -> Vec<(String, bool)> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl TapProvider for FakeProvider {
        async fn subscribe(&self, call_id: &str, include_mic: bool) -> Option<Sources> {
            self.asked
                .lock()
                .unwrap()
                .push((call_id.to_string(), include_mic));
            if !self.has_media {
                return None;
            }
            let (remote_feed, remote) = fake_tap(16_000, 64);
            self.feeds.lock().unwrap().push(remote_feed);
            let mic = include_mic.then(|| {
                let (mic_feed, mic) = fake_tap(16_000, 64);
                self.feeds.lock().unwrap().push(mic_feed);
                Box::new(mic) as Box<dyn FrameSource>
            });
            Some(Sources {
                remote: Box::new(remote),
                mic,
            })
        }
    }

    fn manager(enabled: bool, include_mine: bool) -> Arc<CaptionManager> {
        let m = Arc::new(CaptionManager::new(Some(temp_settings_path(
            "captions.json",
        ))));
        m.set_settings(CaptionSettings {
            enabled,
            include_mine,
        })
        .unwrap();
        m
    }

    type Loaded = Result<Box<dyn ChunkTranscriber>, CaptionError>;

    fn loader(calls: &Arc<AtomicU64>) -> impl FnOnce() -> Loaded + Send + 'static {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(scripted(&[]).0)
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn with_the_setting_off_nothing_is_loaded_or_subscribed() {
        let m = manager(false, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        let r = m
            .start(
                "c1",
                true,
                loader(&loads),
                &provider,
                sink,
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::Disabled));
        assert_eq!(loads.load(Ordering::Relaxed), 0);
        assert!(provider.asks().is_empty());
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_build_without_transcription_refuses_before_touching_anything() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let r = m
            .start(
                "c1",
                false,
                loader(&loads),
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::AiUnavailable));
        assert_eq!(loads.load(Ordering::Relaxed), 0);
        assert!(provider.asks().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_model_means_the_call_is_never_tapped() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let r = m
            .start(
                "c1",
                true,
                || -> Loaded { Err(CaptionError::ModelMissing) },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::ModelMissing));
        assert!(provider.asks().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_without_media_cannot_be_captioned() {
        let m = manager(true, false);
        let provider = FakeProvider::new(false);
        let loads = Arc::new(AtomicU64::new(0));
        let r = m
            .start(
                "c1",
                true,
                loader(&loads),
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::NoMedia));
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_microphone_is_tapped_only_if_the_second_setting_is_on() {
        for include_mine in [false, true] {
            let m = manager(true, include_mine);
            let provider = FakeProvider::new(true);
            let loads = Arc::new(AtomicU64::new(0));
            m.start(
                "c1",
                true,
                loader(&loads),
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await
            .unwrap();
            assert_eq!(provider.asks(), vec![("c1".to_string(), include_mine)]);
            assert_eq!(
                provider.feeds.lock().unwrap().len(),
                if include_mine { 2 } else { 1 }
            );
            m.stop_all();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn captions_run_until_stopped_and_then_everything_ends() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        m.start(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        assert!(m.is_running("c1"));
        m.stop("c1");
        assert!(!m.is_running("c1"));
        wait_until("status", || sink.ended());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn when_the_call_ends_its_session_is_no_longer_running() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        m.start(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        // The media session stopping closes the taps.
        provider.feeds.lock().unwrap().clear();
        wait_until("session end", || !m.is_running("c1"));
        assert!(sink.ended());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turning_the_setting_off_ends_captions_on_every_call() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        for id in ["c1", "c2"] {
            m.start(
                id,
                true,
                loader(&loads),
                &provider,
                sink.clone(),
                tokio::runtime::Handle::current(),
            )
            .await
            .unwrap();
        }
        m.set_settings(CaptionSettings {
            enabled: false,
            include_mine: false,
        })
        .unwrap();
        assert!(!m.is_running("c1"));
        assert!(!m.is_running("c2"));
        // And it stays off after a restart: the file says so.
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn changing_either_setting_ends_running_captions_so_they_restart_under_the_new_one() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        m.start(
            "c1",
            true,
            loader(&loads),
            &provider,
            Arc::new(TestSink::default()),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        m.set_settings(CaptionSettings {
            enabled: true,
            include_mine: true,
        })
        .unwrap();
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turning_it_off_while_the_model_loads_wins() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let m2 = m.clone();
        let r = m
            .start(
                "c1",
                true,
                move || -> Loaded {
                    m2.set_settings(CaptionSettings {
                        enabled: false,
                        include_mine: false,
                    })
                    .unwrap();
                    Ok(scripted(&[]).0)
                },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::Disabled));
        assert!(
            provider.asks().is_empty(),
            "the call was tapped after the setting went off"
        );
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn starting_again_for_a_call_replaces_its_session() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        for _ in 0..2 {
            m.start(
                "c1",
                true,
                loader(&loads),
                &provider,
                sink.clone(),
                tokio::runtime::Handle::current(),
            )
            .await
            .unwrap();
        }
        // The first session ended; one status of ended exists for it.
        wait_until("first session end", || {
            sink.status.lock().unwrap().iter().any(|s| !s.0)
        });
        assert!(m.is_running("c1"));
        m.stop_all();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn captions_write_nothing_to_disk() {
        let path = temp_settings_path("captions.json");
        let dir = path.parent().unwrap().to_path_buf();
        let m = Arc::new(CaptionManager::new(Some(path)));
        m.set_settings(CaptionSettings {
            enabled: true,
            include_mine: false,
        })
        .unwrap();
        let before: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        let handle = tokio::runtime::Handle::current();
        m.start("c1", true, loader(&loads), &provider, sink.clone(), handle)
            .await
            .unwrap();
        let mut feed = provider.feeds.lock().unwrap().remove(0);
        feed.send(&utterance()).await;
        wait_until("a line", || !sink.texts().is_empty());
        m.stop_all();
        wait_until("end", || sink.ended());
        let after: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before, after);
    }

    // ── stale starts, hallucinations, model sharing ─────────────────────────

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_while_the_model_loads_wins() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let m2 = m.clone();
        let r = m
            .start(
                "c1",
                true,
                move || -> Loaded {
                    // The call went on hold while the model was loading.
                    m2.stop("c1");
                    Ok(scripted(&[]).0)
                },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::Canceled));
        assert!(provider.asks().is_empty(), "a stopped call was tapped");
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ending_every_session_while_the_model_loads_wins() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let m2 = m.clone();
        let r = m
            .start(
                "c1",
                true,
                move || -> Loaded {
                    m2.stop_all();
                    Ok(scripted(&[]).0)
                },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Err(CaptionError::Canceled));
        assert!(provider.asks().is_empty());
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_another_call_does_not_cancel_a_load() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let m2 = m.clone();
        let r = m
            .start(
                "c1",
                true,
                move || -> Loaded {
                    m2.stop("c2");
                    Ok(scripted(&[]).0)
                },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r, Ok(()));
        assert!(m.is_running("c1"));
        m.stop("c1");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_then_a_new_start_during_a_load_leaves_only_the_new_one() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let m2 = m.clone();
        // The first start is slow and the call is held while it loads. Then
        // the call resumes and starts again.
        let r1 = m
            .start(
                "c1",
                true,
                move || -> Loaded {
                    m2.stop("c1");
                    Ok(scripted(&[]).0)
                },
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r1, Err(CaptionError::Canceled));
        let loads = Arc::new(AtomicU64::new(0));
        let r2 = m
            .start(
                "c1",
                true,
                loader(&loads),
                &provider,
                Arc::new(TestSink::default()),
                tokio::runtime::Handle::current(),
            )
            .await;
        assert_eq!(r2, Ok(()));
        assert!(m.is_running("c1"));
        m.stop("c1");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn captions_resume_on_the_new_session_after_a_media_replacement() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        m.start(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        // The re-INVITE replaces the media session: the old taps close.
        provider.feeds.lock().unwrap().clear();
        wait_until("the old session to end", || sink.ended());

        m.media_replaced(
            "c1",
            true,
            || Ok(scripted(&["after the move"]).0),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        assert_eq!(provider.asks().len(), 2, "the new session was not tapped");
        assert!(m.is_running("c1"));

        let mut feed = provider.feeds.lock().unwrap().pop().unwrap();
        feed.send(&utterance()).await;
        wait_until("a line from the new session", || !sink.texts().is_empty());
        assert_eq!(sink.texts(), vec!["after the move".to_string()]);
        m.stop("c1");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_media_replacement_does_not_restart_captions_that_were_stopped() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        m.start(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        // Held: the call screen stops captions, and the media moves on.
        m.stop("c1");
        m.media_replaced(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        assert_eq!(provider.asks().len(), 1, "a stopped call was tapped again");
        assert!(!m.is_running("c1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_media_replacement_taps_nothing_when_captions_were_never_started() {
        let m = manager(true, false);
        let provider = FakeProvider::new(true);
        let loads = Arc::new(AtomicU64::new(0));
        let sink = Arc::new(TestSink::default());
        m.media_replaced(
            "c1",
            true,
            loader(&loads),
            &provider,
            sink.clone(),
            tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        assert!(provider.asks().is_empty());
        assert_eq!(loads.load(Ordering::Relaxed), 0);
    }

    fn quiet() -> Vec<i16> {
        vec![40; 16_000]
    }

    #[test]
    fn whisper_sign_offs_are_not_captions() {
        let loud = tone(900);
        for filler in [
            "Thank you.",
            "you",
            "Bye.",
            "Thanks for watching!",
            " thank you ",
        ] {
            assert_eq!(caption_text(filler, &loud), None, "{filler}");
            assert_eq!(caption_text(filler, &quiet()), None, "{filler}");
        }
    }

    #[test]
    fn invented_phrases_on_a_quiet_chunk_are_dropped_but_speech_is_kept() {
        let text = "Thanks for watching, see you next time";
        assert_eq!(caption_text(text, &quiet()), None);
        assert_eq!(caption_text(text, &tone(900)).as_deref(), Some(text));
        assert_eq!(
            caption_text("Thank you for calling", &tone(900)).as_deref(),
            Some("Thank you for calling")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hallucinated_filler_never_reaches_the_sink() {
        let (mut feed, src) = fake_tap(16_000, 64);
        let (t, _) = scripted(&["Thank you.", "real words"]);
        let (session, sink) = start(
            Sources {
                remote: Box::new(src),
                mic: None,
            },
            t,
        );
        for _ in 0..2 {
            feed.send(&utterance()).await;
        }
        wait_until("the real line", || !sink.texts().is_empty());
        assert_eq!(sink.texts(), vec!["real words"]);
        session.stop();
    }

    #[test]
    fn one_model_is_loaded_for_all_users_and_freed_after_the_last() {
        let cache: ModelCache<String> = ModelCache::new();
        let loads = AtomicU64::new(0);
        let load = |name: &str| {
            let name = name.to_string();
            let loads = &loads;
            move || {
                loads.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(name))
            }
        };
        let a = cache.get_or_load("base", load("base")).unwrap();
        let b = cache.get_or_load("base", load("base")).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(loads.load(Ordering::Relaxed), 1);
        let weak = Arc::downgrade(&a);
        drop(a);
        assert!(weak.upgrade().is_some(), "freed while still in use");
        drop(b);
        assert!(weak.upgrade().is_none(), "the cache kept the model alive");
        let _c = cache.get_or_load("base", load("base")).unwrap();
        assert_eq!(loads.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_different_model_is_not_served_from_the_cache() {
        let cache: ModelCache<String> = ModelCache::new();
        let a = cache
            .get_or_load("tiny", || Ok(Arc::new("tiny".to_string())))
            .unwrap();
        let b = cache
            .get_or_load("base", || Ok(Arc::new("base".to_string())))
            .unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("tiny", "base"));
    }

    #[test]
    fn concurrent_starts_load_the_model_once() {
        let cache: Arc<ModelCache<String>> = Arc::new(ModelCache::new());
        let loads = Arc::new(AtomicU64::new(0));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (cache, loads) = (cache.clone(), loads.clone());
                std::thread::spawn(move || {
                    cache
                        .get_or_load("base", || {
                            loads.fetch_add(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(50));
                            Ok(Arc::new("base".to_string()))
                        })
                        .unwrap()
                })
            })
            .collect();
        let models: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(loads.load(Ordering::Relaxed), 1);
        assert!(models.windows(2).all(|w| Arc::ptr_eq(&w[0], &w[1])));
    }
}
