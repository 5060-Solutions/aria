//! On-device transcription for the desktop app.
//!
//! The desktop already writes call recordings as WAV, so unlike the mobile core
//! — which taps live RTP because it has no recording to read — this transcribes
//! a finished file. Nothing runs during the call, and the media path is
//! untouched.
//!
//! Everything here has a no-op counterpart compiled when the `ai` feature is
//! off, so one binary can answer [`ai_available`] at runtime rather than the
//! frontend inferring support from a build flavour.

use serde::{Deserialize, Serialize};

/// A model as the frontend sees it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelDto {
    pub id: String,
    pub display_name: String,
    /// "stt" or "llm".
    pub kind: String,
    pub size_bytes: u64,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDownloadProgressDto {
    pub model_id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    /// "queued", "downloading", "verifying", "completed", "failed", "cancelled".
    pub state: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSegmentDto {
    /// "local" or "remote".
    pub speaker: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiInsightDto {
    pub call_id: String,
    pub created_at: i64,
    pub duration_secs: u32,
    pub segments: Vec<AiSegmentDto>,
    pub language: Option<String>,
    pub summary_headline: Option<String>,
    pub summary_points: Vec<String>,
    pub status: String,
    /// The call was carried at 8 kHz, so accuracy is materially worse and the
    /// UI has to say so.
    pub narrowband: bool,
    /// Who the model said owes each follow-up, and what it is. Empty when the
    /// summary had none or there was no summary.
    pub action_items: Vec<AiActionItemDto>,
    /// The summary is the plain-text fallback, because the model's output did
    /// not parse as structured. The UI says so rather than presenting it as
    /// checked.
    pub degraded: bool,
    /// A transcription finished and was stored, even when it found no speech
    /// and `segments` is empty. Tells "no speech" apart from "not transcribed".
    #[serde(default)]
    pub has_transcript: bool,
}

/// One follow-up the summary model extracted from the call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiActionItemDto {
    /// "local", "remote" or "unassigned".
    pub owner: String,
    pub text: String,
}

/// The prefix of the insight row a voicemail transcription is stored under.
///
/// Voicemail transcripts share the encrypted insight store rather than get a
/// second one. The prefix keeps them out of the call-recording list, and it
/// cannot collide with a SIP Call-ID in practice, which never starts with it.
pub const VOICEMAIL_PREFIX: &str = "voicemail:";

/// The insight row for one voicemail. Message ids are only unique within a
/// mailbox, so the account is part of the key. The pair is encoded as a JSON
/// array, which keeps a colon in either part from making two keys collide.
pub fn voicemail_call_id(account_id: &str, message_id: &str) -> String {
    let pair = serde_json::to_string(&(account_id, message_id))
        .unwrap_or_else(|_| format!("{account_id}\u{0}{message_id}"));
    format!("{VOICEMAIL_PREFIX}{pair}")
}

/// Whether a stored voicemail transcript is final and can be shown without
/// transcribing again. A no-speech result is final too, so it counts.
pub fn is_voicemail_transcript_cached(insight: &AiInsightDto) -> bool {
    insight.has_transcript
}

/// Remove the stored transcript for a voicemail that was just deleted. `delete`
/// is the store's delete, passed in so the key that is removed can be checked.
pub fn forget_voicemail_transcript(
    account_id: &str,
    message_id: &str,
    delete: impl FnOnce(&str) -> Result<bool, String>,
) -> Result<bool, String> {
    delete(&voicemail_call_id(account_id, message_id))
}

// Only the insight list filters with it, and that exists when the store does.
#[cfg(any(feature = "ai", test))]
pub fn is_voicemail_call_id(call_id: &str) -> bool {
    call_id.starts_with(VOICEMAIL_PREFIX)
}

/// A PBX message id as a file name: letters, digits, `-` and `_` only, so an
/// id cannot walk out of the directory it is joined to.
pub fn safe_file_stem(id: &str) -> String {
    let stem: String = id
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "voicemail".to_string()
    } else {
        stem
    }
}

/// A stored insight in list form, without the transcript text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiInsightSummaryDto {
    pub call_id: String,
    pub created_at: i64,
    pub duration_secs: u32,
    pub status: String,
}

#[cfg(feature = "ai")]
pub use enabled::*;

#[cfg(not(feature = "ai"))]
pub use disabled::*;

#[cfg(feature = "ai")]
mod enabled {
    use super::{
        is_voicemail_call_id, safe_file_stem, voicemail_call_id, AiActionItemDto,
        AiDownloadProgressDto, AiInsightDto, AiInsightSummaryDto, AiModelDto, AiSegmentDto,
    };
    use aria_ai_core::engine::{AiConfig, AiEngine};
    use aria_ai_core::types::ActionOwner;
    use aria_ai_core::insights::InsightStore;
    use aria_ai_core::models::catalog::ModelKind;
    use aria_ai_core::models::DeviceCapability;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    struct Desktop {
        engine: AiEngine,
        /// `None` when the store could not be opened. A failed store costs
        /// history, not transcription itself.
        store: Option<InsightStore>,
    }

    static STATE: OnceLock<Mutex<Option<Desktop>>> = OnceLock::new();

    fn state() -> &'static Mutex<Option<Desktop>> {
        STATE.get_or_init(|| Mutex::new(None))
    }

    /// Where models and the insight database live.
    ///
    /// This used to join a hardcoded `com.5060.aria`, which is not the bundle
    /// identifier, so it sat outside the app data directory Tauri manages.
    /// Correcting it moves the location: any models or insights written by an
    /// earlier build stay at the old path and are not read from here. They can
    /// be deleted, and models will be re-downloaded on demand.
    fn storage_root() -> Result<PathBuf, String> {
        crate::app_data_root()
            .map(|d| d.join("ai"))
            .ok_or_else(|| "no data directory on this platform".to_string())
    }

    /// The key transcripts are encrypted with at rest, created on first use.
    ///
    /// The desktop has no keystore the way Android does, so the key is a file
    /// beside the database with owner-only permissions. That protects it from
    /// other users on the machine, not from someone with this account — which
    /// is the honest limit, and worth stating rather than implying more.
    fn insight_key(root: &Path) -> Result<Vec<u8>, String> {
        let path = root.join("insights.key");
        if let Ok(existing) = std::fs::read(&path) {
            if existing.len() == 32 {
                return Ok(existing);
            }
            log::warn!("insight key was malformed; generating a new one");
        }
        let mut key = vec![0_u8; 32];
        getrandom(&mut key)?;
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        // Created with its final mode rather than written and then chmod'ed:
        // between those two steps the key sat world-readable under the
        // default umask, and the key decrypts every transcript.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut file = options.open(&path).map_err(|e| e.to_string())?;
        file.write_all(&key).map_err(|e| e.to_string())?;
        Ok(key)
    }

    fn getrandom(buf: &mut [u8]) -> Result<(), String> {
        use rand::Rng;
        rand::rng().fill_bytes(buf);
        Ok(())
    }

    /// Bring the engine up if it is not already. Safe to call repeatedly.
    fn ensure_init() -> Result<(), String> {
        let mut guard = state()
            .lock()
            .map_err(|_| "AI state poisoned".to_string())?;
        if guard.is_some() {
            return Ok(());
        }
        let root = storage_root()?;
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let config = AiConfig::new(&root, DeviceCapability::desktop_default());
        let engine = AiEngine::new(config).map_err(|e| e.to_string())?;

        let store = match insight_key(&root) {
            Ok(key) => match InsightStore::open(root.join("insights.db"), &key) {
                Ok(s) => Some(s),
                Err(e) => {
                    log::error!("insight store unavailable, transcripts will not persist: {e}");
                    None
                }
            },
            Err(e) => {
                log::error!("no insight key, transcripts will not persist: {e}");
                None
            }
        };
        *guard = Some(Desktop { engine, store });
        Ok(())
    }

    /// Run `f` against the initialised state.
    fn with<T>(f: impl FnOnce(&Desktop) -> Result<T, String>) -> Result<T, String> {
        ensure_init()?;
        let guard = state()
            .lock()
            .map_err(|_| "AI state poisoned".to_string())?;
        let desktop = guard
            .as_ref()
            .ok_or_else(|| "AI not initialised".to_string())?;
        f(desktop)
    }

    pub fn ai_available() -> bool {
        true
    }

    /// Whether finished recordings should be transcribed automatically.
    ///
    /// Off until asked for. A recording existing is not consent to transcribe
    /// it, and the file is a flag beside the models rather than frontend state
    /// so the backend can check it without a round trip.
    pub fn auto_transcribe() -> bool {
        storage_root().is_ok_and(|r| r.join("auto-transcribe").exists())
    }

    pub fn set_auto_transcribe(on: bool) -> Result<(), String> {
        let root = storage_root()?;
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let flag = root.join("auto-transcribe");
        if on {
            std::fs::write(&flag, b"1").map_err(|e| e.to_string())
        } else {
            match std::fs::remove_file(&flag) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }

    /// Transcribe a recording in the background, if the user asked for that.
    ///
    /// Deliberately fire-and-forget: this runs off the back of a hangup, and a
    /// transcription problem must not surface as a call-teardown failure.
    pub fn maybe_transcribe_in_background(call_id: &str, wav_path: &Path) {
        if !auto_transcribe() {
            return;
        }
        let call_id = call_id.to_string();
        let path = wav_path.to_path_buf();
        std::thread::spawn(move || match transcribe_recording(&call_id, &path, "") {
            Ok(i) => log::info!(
                "Transcribed {call_id}: {} segments ({})",
                i.segments.len(),
                i.status
            ),
            Err(e) => log::warn!("Could not transcribe {call_id}: {e}"),
        });
    }

    /// Speech models in the order live captions prefer them. Captions need a
    /// model that keeps up with speech on the CPU, which is not the one that
    /// transcribes a finished recording best: measured on an M4 Max, base ran
    /// at about 0.3x real time, small at 0.8x to 2x, and the large turbo model
    /// at 5x to 6x, which falls ever further behind a live call.
    const CAPTION_MODEL_ORDER: [&str; 3] =
        ["whisper-base-q5_1", "whisper-tiny-q5_1", "whisper-small-q5_1"];

    /// The installed model to caption with: the fastest listed above, else
    /// whichever speech model is installed (which may lag; lag is counted).
    fn pick_caption_model(installed: &[String]) -> Option<String> {
        CAPTION_MODEL_ORDER
            .iter()
            .find(|id| installed.iter().any(|i| i == **id))
            .map(|id| (*id).to_string())
            .or_else(|| installed.first().cloned())
    }

    /// The loaded caption recognizer, shared by every call captioning with the
    /// same model and freed when the last of them stops.
    static CAPTION_MODEL: crate::captions::ModelCache<dyn aria_ai_core::stt::Transcriber> =
        crate::captions::ModelCache::new();

    /// The recognizer for live captions, from the installed speech models.
    /// Loading takes seconds and memory in proportion to the model, so callers
    /// run it off the runtime. Calls share one loaded copy: holding and
    /// resuming a call does not load the model again while another call still
    /// uses it.
    pub fn caption_transcriber(
    ) -> Result<Box<dyn crate::captions::ChunkTranscriber>, crate::captions::CaptionError> {
        use crate::captions::CaptionError;
        let id = with(|d| {
            let installed: Vec<String> = d
                .engine
                .installed_models()
                .into_iter()
                .map(|m| m.id)
                .filter(|id| {
                    d.engine
                        .descriptor(id)
                        .is_ok_and(|m| m.kind == ModelKind::Stt)
                })
                .collect();
            Ok(pick_caption_model(&installed))
        })
        .map_err(CaptionError::Engine)?
        .ok_or(CaptionError::ModelMissing)?;
        let transcriber = CAPTION_MODEL.get_or_load(&id, || {
            with(|d| d.engine.transcriber(&id).map_err(|e| e.to_string()))
                .map_err(CaptionError::Engine)
        })?;
        Ok(Box::new(WhisperChunks(transcriber)))
    }

    /// Adapts the engine's recognizer to the caption pipeline's chunks.
    struct WhisperChunks(std::sync::Arc<dyn aria_ai_core::stt::Transcriber>);

    impl crate::captions::ChunkTranscriber for WhisperChunks {
        fn transcribe(&mut self, samples: &[i16]) -> Result<String, String> {
            let pcm: Vec<f32> = samples.iter().map(|&s| f32::from(s) / 32_768.0).collect();
            let req = aria_ai_core::stt::TranscribeRequest {
                samples: &pcm,
                sample_rate: aria_ai_core::audio::TARGET_RATE_HZ,
                speaker: aria_ai_core::types::Speaker::Remote,
                language: None,
            };
            let out = self.0.transcribe(&req).map_err(|e| e.to_string())?;
            Ok(out
                .utterances
                .iter()
                .map(|u| u.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" "))
        }
    }

    pub fn models() -> Result<Vec<AiModelDto>, String> {
        with(|d| {
            let installed: Vec<String> = d
                .engine
                .installed_models()
                .into_iter()
                .map(|m| m.id)
                .collect();
            Ok(d.engine
                .availability()
                .into_iter()
                .map(|a| AiModelDto {
                    id: a.model.id.clone(),
                    display_name: a.model.display_name.clone(),
                    kind: match a.model.kind {
                        ModelKind::Stt => "stt",
                        ModelKind::Llm => "llm",
                        ModelKind::Vad => "vad",
                    }
                    .to_string(),
                    size_bytes: a.model.size_bytes,
                    available: a.available,
                    unavailable_reason: a.reason.clone(),
                    installed: installed.iter().any(|i| i == &a.model.id),
                })
                .collect())
        })
    }

    pub fn start_download(model_id: &str) -> Result<(), String> {
        with(|d| d.engine.start_download(model_id).map_err(|e| e.to_string()))
    }

    pub fn download_progress(model_id: &str) -> Result<Option<AiDownloadProgressDto>, String> {
        with(|d| {
            Ok(d.engine.download_progress(model_id).map(|p| {
                use aria_ai_core::models::DownloadState;
                // The reason travels in `error` rather than inside the state
                // string, so the frontend can match on a stable set of states.
                let (state, error) = match &p.state {
                    DownloadState::Queued => ("queued", None),
                    DownloadState::Running => ("downloading", None),
                    DownloadState::Verifying => ("verifying", None),
                    DownloadState::Completed => ("completed", None),
                    DownloadState::Cancelled => ("cancelled", None),
                    DownloadState::Failed { reason } => ("failed", Some(reason.clone())),
                };
                AiDownloadProgressDto {
                    model_id: model_id.to_string(),
                    downloaded_bytes: p.downloaded_bytes,
                    total_bytes: p.total_bytes,
                    state: state.to_string(),
                    error,
                }
            }))
        })
    }

    pub fn cancel_download(model_id: &str) -> Result<(), String> {
        with(|d| {
            d.engine.cancel_download(model_id);
            Ok(())
        })
    }

    pub fn delete_model(model_id: &str) -> Result<u64, String> {
        with(|d| d.engine.delete_model(model_id).map_err(|e| e.to_string()))
    }

    /// Transcribe a finished recording and store the result under `call_id`.
    ///
    /// Blocking and slow — seconds to minutes — so callers must run it off the
    /// UI thread. Tauri commands marked `async` already do.
    pub fn transcribe_recording(
        call_id: &str,
        wav_path: &Path,
        remote_label: &str,
    ) -> Result<AiInsightDto, String> {
        // Inference takes seconds to minutes. Holding the state lock across it
        // would block every other command — listing models, polling a download
        // — for that whole time, so the lock is only held to hand out the
        // transcriber, and again at the end to store the result.
        let (stt_id, transcriber) = with(|d| {
            let stt_id = d
                .engine
                .recommended(ModelKind::Stt)
                .map(|m| m.id.clone())
                .ok_or_else(|| "no speech-to-text model installed".to_string())?;
            let transcriber = d.engine.transcriber(&stt_id).map_err(|e| e.to_string())?;
            Ok((stt_id, transcriber))
        })?;

        let (samples, rate) =
            aria_ai_core::audio::wav::read_mono_i16(wav_path).map_err(|e| e.to_string())?;
        // A recording is one mixed track, so both sides are already in it.
        // There is no per-leg separation to recover here, which is why every
        // segment comes back attributed to the remote side rather than guessed
        // at.
        let narrowband = rate <= 8_000;
        let pcm = aria_ai_core::audio::SincResampler::resample_all(
            rate,
            aria_ai_core::audio::TARGET_RATE_HZ,
            &samples,
        )
        .map_err(|e| e.to_string())?;

        let duration_secs = if rate == 0 {
            0
        } else {
            u32::try_from(samples.len() / rate as usize).unwrap_or(u32::MAX)
        };

        let req = aria_ai_core::stt::TranscribeRequest {
            samples: &pcm,
            sample_rate: aria_ai_core::audio::TARGET_RATE_HZ,
            speaker: aria_ai_core::types::Speaker::Remote,
            language: None,
        };
        let out = transcriber.transcribe(&req).map_err(|e| e.to_string())?;

        let segments: Vec<aria_ai_core::types::TranscriptSegment> = out
            .utterances
            .iter()
            .map(|u| aria_ai_core::types::TranscriptSegment {
                speaker: aria_ai_core::types::Speaker::Remote,
                start_ms: u.start_ms,
                end_ms: u.end_ms,
                text: u.text.clone(),
                confidence: u.confidence,
            })
            .collect();

        let transcript = aria_ai_core::types::Transcript {
            call_id: call_id.to_string(),
            language: out.language.clone(),
            duration_ms: duration_secs.saturating_mul(1000),
            segments,
            narrowband,
            lost_audio: false,
        };

        let (summary, llm_model_id, status) =
            summarize_transcript(&transcript, remote_label, duration_secs);
        let insight = aria_ai_core::types::CallInsight {
            call_id: call_id.to_string(),
            created_at: now_secs(),
            duration_secs,
            transcript: Some(transcript),
            summary,
            stt_model_id: Some(stt_id),
            llm_model_id,
            status,
        };

        // Best effort, for the same reason it is on mobile: the caller already
        // holds the transcript, and losing history is not a reason to report
        // the transcription as failed.
        let _ = with(|d| {
            if let Some(store) = d.store.as_ref() {
                if let Err(e) = store.put(&insight) {
                    log::warn!("could not persist insight for {}: {e}", insight.call_id);
                }
            }
            Ok(())
        });
        Ok(to_dto(&insight))
    }

    /// The headline and key points for a transcript, from the summary model
    /// the user installed: a build with `ai-summaries` and a model on disk.
    /// Anything short of that leaves the transcript as the whole result and
    /// says why, so the UI can show the text and the reason side by side.
    #[cfg(feature = "ai-summaries")]
    fn summarize_transcript(
        transcript: &aria_ai_core::types::Transcript,
        remote_label: &str,
        duration_secs: u32,
    ) -> (
        Option<aria_ai_core::types::Summary>,
        Option<String>,
        aria_ai_core::types::InsightStatus,
    ) {
        use aria_ai_core::llm::{summarize, CallContext, SummaryConfig};
        use aria_ai_core::types::InsightStatus;

        let only = |reason: String| InsightStatus::TranscriptOnly { reason };
        let Some(llm_id) = models().ok().and_then(|ms| {
            ms.into_iter()
                .find(|m| m.kind == "llm" && m.installed)
                .map(|m| m.id)
        }) else {
            return (None, None, only("no summary model installed".to_string()));
        };
        let summarizer = match with(|d| d.engine.summarizer(&llm_id).map_err(|e| e.to_string())) {
            Ok(s) => s,
            Err(e) => {
                return (
                    None,
                    Some(llm_id),
                    only(format!("summary model could not be loaded: {e}")),
                )
            }
        };
        let ctx = CallContext {
            remote_label: remote_label.to_string(),
            date_label: super::date_label(now_secs()),
            duration_secs,
        };
        match summarize(
            transcript,
            summarizer.as_ref(),
            &ctx,
            &SummaryConfig::default(),
        ) {
            Ok(outcome) => (
                Some(outcome.summary),
                Some(outcome.model_id),
                InsightStatus::Complete,
            ),
            Err(e @ aria_ai_core::AiError::TranscriptTooShort { .. }) => {
                (None, Some(llm_id), only(e.to_string()))
            }
            Err(e) => {
                log::warn!("summary failed: {e}");
                (None, Some(llm_id), only(format!("summary failed: {e}")))
            }
        }
    }

    #[cfg(not(feature = "ai-summaries"))]
    fn summarize_transcript(
        _transcript: &aria_ai_core::types::Transcript,
        _remote_label: &str,
        _duration_secs: u32,
    ) -> (
        Option<aria_ai_core::types::Summary>,
        Option<String>,
        aria_ai_core::types::InsightStatus,
    ) {
        (
            None,
            None,
            aria_ai_core::types::InsightStatus::TranscriptOnly {
                reason: "summarisation is not built into this build".to_string(),
            },
        )
    }

    /// Transcribe a voicemail's WAV bytes on this device and store the result
    /// under its voicemail call id, so it is only ever done once.
    ///
    /// The recording reader takes a path, so the bytes go through a file, and
    /// the file is removed whether or not transcription works. The file holds
    /// the caller's audio, so it gets owner-only permissions while it exists.
    pub fn transcribe_voicemail(
        account_id: &str,
        message_id: &str,
        wav: &[u8],
    ) -> Result<AiInsightDto, String> {
        let root = storage_root()?;
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let stem = safe_file_stem(&format!("{account_id}-{message_id}"));
        let path = root.join(format!("voicemail-{stem}.wav"));
        write_private(&path, wav)?;
        let result = transcribe_recording(&voicemail_call_id(account_id, message_id), &path, "");
        if let Err(e) = std::fs::remove_file(&path) {
            log::warn!("could not remove voicemail audio after transcribing: {e}");
        }
        result
    }

    fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())
    }

    pub fn insights(limit: u32, offset: u32) -> Result<Vec<AiInsightSummaryDto>, String> {
        with(|d| {
            let Some(store) = d.store.as_ref() else {
                return Ok(Vec::new());
            };
            // Voicemail transcripts share this store but are not calls. They
            // are filtered after the page is read, so a page can come back
            // short when it holds some; the store has no prefix query to use.
            Ok(store
                .list(limit, offset)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|r| !is_voicemail_call_id(&r.call_id))
                .map(|r| AiInsightSummaryDto {
                    call_id: r.call_id,
                    created_at: r.created_at,
                    duration_secs: r.duration_secs,
                    status: r.status,
                })
                .collect())
        })
    }

    pub fn insight(call_id: &str) -> Result<Option<AiInsightDto>, String> {
        with(|d| {
            let Some(store) = d.store.as_ref() else {
                return Ok(None);
            };
            Ok(store
                .get(call_id)
                .map_err(|e| e.to_string())?
                .as_ref()
                .map(to_dto))
        })
    }

    pub fn delete_insight(call_id: &str) -> Result<bool, String> {
        with(|d| {
            d.store
                .as_ref()
                .map_or(Ok(false), |s| s.delete(call_id).map_err(|e| e.to_string()))
        })
    }

    pub fn clear_insights() -> Result<u64, String> {
        with(|d| {
            d.store
                .as_ref()
                .map_or(Ok(0), |s| s.clear().map_err(|e| e.to_string()))
        })
    }

    fn now_secs() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
    }

    fn to_dto(i: &aria_ai_core::types::CallInsight) -> AiInsightDto {
        use aria_ai_core::types::{InsightStatus, Speaker};

        let (segments, language, narrowband) = i.transcript.as_ref().map_or_else(
            || (Vec::new(), None, false),
            |t| {
                (
                    t.segments
                        .iter()
                        .map(|s| AiSegmentDto {
                            speaker: match s.speaker {
                                Speaker::Local => "local",
                                Speaker::Remote => "remote",
                            }
                            .to_string(),
                            start_ms: s.start_ms,
                            end_ms: s.end_ms,
                            text: s.text.clone(),
                        })
                        .collect(),
                    Some(t.language.clone()),
                    t.narrowband,
                )
            },
        );
        let (summary_headline, summary_points, action_items, degraded) =
            i.summary.as_ref().map_or_else(
                || (None, Vec::new(), Vec::new(), false),
                |s| {
                    let items = s
                        .action_items
                        .iter()
                        .map(|a| AiActionItemDto {
                            owner: match a.owner {
                                ActionOwner::Local => "local",
                                ActionOwner::Remote => "remote",
                                ActionOwner::Unassigned => "unassigned",
                            }
                            .to_string(),
                            text: a.text.clone(),
                        })
                        .collect();
                    (
                        Some(s.headline.clone()),
                        s.key_points.clone(),
                        items,
                        s.degraded,
                    )
                },
            );

        AiInsightDto {
            call_id: i.call_id.clone(),
            created_at: i.created_at,
            duration_secs: i.duration_secs,
            segments,
            language,
            summary_headline,
            summary_points,
            status: match &i.status {
                InsightStatus::Pending => "pending",
                InsightStatus::Transcribing => "transcribing",
                InsightStatus::Summarizing => "summarizing",
                InsightStatus::Complete => "complete",
                InsightStatus::TranscriptOnly { .. } => "transcript_only",
                InsightStatus::Failed { .. } => "failed",
            }
            .to_string(),
            narrowband,
            action_items,
            degraded,
            has_transcript: i.transcript.is_some(),
        }
    }

    #[cfg(test)]
    mod caption_model_tests {
        use super::pick_caption_model;

        fn ids(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| (*s).to_string()).collect()
        }

        #[test]
        fn the_fastest_model_that_is_installed_wins() {
            assert_eq!(
                pick_caption_model(&ids(&["whisper-large-v3-turbo-q5_0", "whisper-base-q5_1"])),
                Some("whisper-base-q5_1".to_string())
            );
            assert_eq!(
                pick_caption_model(&ids(&["whisper-small-q5_1", "whisper-tiny-q5_1"])),
                Some("whisper-tiny-q5_1".to_string())
            );
        }

        #[test]
        fn any_installed_model_beats_none() {
            assert_eq!(
                pick_caption_model(&ids(&["whisper-large-v3-turbo-q5_0"])),
                Some("whisper-large-v3-turbo-q5_0".to_string())
            );
            assert_eq!(pick_caption_model(&[]), None);
        }
    }

    /// Latency and CPU of live captions on real audio and a real model.
    ///
    /// Not part of the suite (it needs a model and a recording): run with
    ///
    /// ```text
    /// ARIA_CAPTION_BENCH_ROOT=<dir with models/> ARIA_CAPTION_BENCH_MODEL=whisper-base-q5_1 \
    /// ARIA_CAPTION_BENCH_WAV=<mono wav> cargo test --features ai --lib \
    ///   caption_bench -- --ignored --nocapture
    /// ```
    ///
    /// It cuts the recording with the same chunker the call uses and times the
    /// recognizer on each chunk, which is the part that costs.
    #[cfg(test)]
    mod caption_bench {
        use super::*;
        use crate::captions::{ChunkTranscriber, VadChunker, VadConfig};
        use std::time::Instant;

        #[test]
        #[ignore = "needs a speech model and a recording; see the doc comment"]
        fn caption_bench() {
            let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
            let root = var("ARIA_CAPTION_BENCH_ROOT");
            let model = var("ARIA_CAPTION_BENCH_MODEL");
            let wav = var("ARIA_CAPTION_BENCH_WAV");

            let engine = AiEngine::new(AiConfig::new(&root, DeviceCapability::desktop_default()))
                .expect("engine");
            let t0 = Instant::now();
            let transcriber = engine.transcriber(&model).expect("model installed under root/models");
            println!("model load: {} ms", t0.elapsed().as_millis());
            if std::env::var("ARIA_CAPTION_BENCH_LOADONLY").is_ok() {
                return;
            }
            let mut recognizer = WhisperChunks(transcriber);

            let (samples, rate) = aria_ai_core::audio::wav::read_mono_i16(Path::new(&wav)).expect("wav");
            let pcm = aria_ai_core::audio::SincResampler::resample_all(
                rate,
                aria_ai_core::audio::TARGET_RATE_HZ,
                &samples,
            )
            .expect("resample");
            // Back to i16, as the pipeline hands it over.
            let pcm: Vec<i16> = pcm.iter().map(|&f| (f * 32_767.0) as i16).collect();

            let mut vad = VadChunker::new(VadConfig::default());
            let mut chunks = vad.push(&pcm);
            chunks.extend(vad.finish());

            let (mut audio_ms, mut took_ms) = (0_u128, 0_u128);
            let mut worst = 0_u128;
            for c in &chunks {
                let t = Instant::now();
                let text = recognizer.transcribe(&c.samples).expect("transcribe");
                let took = t.elapsed().as_millis();
                let len = u128::from(c.end_ms - c.start_ms);
                audio_ms += len;
                took_ms += took;
                worst = worst.max(took);
                println!("chunk {:>6}-{:>6} ms ({len:>5} ms) took {took:>5} ms: {text}", c.start_ms, c.end_ms);
            }
            println!(
                "{} chunks, {audio_ms} ms of speech, {took_ms} ms recognizing: real-time factor {:.3}, slowest chunk {worst} ms",
                chunks.len(),
                took_ms as f64 / audio_ms.max(1) as f64
            );
        }
    }
}

#[cfg(not(feature = "ai"))]
mod disabled {
    use super::{AiDownloadProgressDto, AiInsightDto, AiInsightSummaryDto, AiModelDto};
    use std::path::Path;

    const OFF: &str = "this build was made without transcription support";

    pub const fn ai_available() -> bool {
        false
    }

    pub const fn auto_transcribe() -> bool {
        false
    }

    pub fn set_auto_transcribe(_on: bool) -> Result<(), String> {
        Err(OFF.to_string())
    }

    pub fn maybe_transcribe_in_background(_call_id: &str, _wav_path: &Path) {}

    pub fn caption_transcriber(
    ) -> Result<Box<dyn crate::captions::ChunkTranscriber>, crate::captions::CaptionError> {
        // `captions::gate` refuses a build like this before it gets here.
        Err(crate::captions::CaptionError::ModelMissing)
    }

    pub fn models() -> Result<Vec<AiModelDto>, String> {
        Ok(Vec::new())
    }

    pub fn start_download(_model_id: &str) -> Result<(), String> {
        Err(OFF.to_string())
    }

    pub const fn download_progress(
        _model_id: &str,
    ) -> Result<Option<AiDownloadProgressDto>, String> {
        Ok(None)
    }

    pub fn cancel_download(_model_id: &str) -> Result<(), String> {
        Err(OFF.to_string())
    }

    pub fn delete_model(_model_id: &str) -> Result<u64, String> {
        Err(OFF.to_string())
    }

    pub fn transcribe_recording(
        _call_id: &str,
        _wav_path: &Path,
        _remote_label: &str,
    ) -> Result<AiInsightDto, String> {
        Err(OFF.to_string())
    }

    pub fn transcribe_voicemail(
        _account_id: &str,
        _message_id: &str,
        _wav: &[u8],
    ) -> Result<AiInsightDto, String> {
        Err(OFF.to_string())
    }

    pub fn insights(_limit: u32, _offset: u32) -> Result<Vec<AiInsightSummaryDto>, String> {
        Ok(Vec::new())
    }

    pub const fn insight(_call_id: &str) -> Result<Option<AiInsightDto>, String> {
        Ok(None)
    }

    pub const fn delete_insight(_call_id: &str) -> Result<bool, String> {
        Ok(false)
    }

    pub const fn clear_insights() -> Result<u64, String> {
        Ok(0)
    }
}

/// `YYYY-MM-DD` in UTC for a UNIX time: what the summary prompt calls the
/// call's date. Howard Hinnant's civil-from-days, so no date crate is needed.
#[allow(dead_code)]
pub fn date_label(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::{
        date_label, forget_voicemail_transcript, is_voicemail_call_id,
        is_voicemail_transcript_cached, safe_file_stem, voicemail_call_id, AiInsightDto,
    };

    #[test]
    fn a_voicemail_call_id_is_recognized_and_a_call_id_is_not() {
        let id = voicemail_call_id("acct-a", "m42");
        assert!(is_voicemail_call_id(&id));
        assert!(!is_voicemail_call_id("a1b2c3@192.0.2.10"));
        assert!(!is_voicemail_call_id("call-voicemail:m1"));
    }

    /// Message ids are per mailbox, so the same id on two accounts is two
    /// transcripts. The account is part of the key on both sides.
    #[test]
    fn the_same_message_id_on_two_accounts_is_two_transcripts() {
        assert_ne!(
            voicemail_call_id("acct-a", "m1"),
            voicemail_call_id("acct-b", "m1")
        );
        // A colon in either part must not let two pairs collide.
        assert_ne!(voicemail_call_id("a:b", "c"), voicemail_call_id("a", "b:c"));
    }

    fn dto(has_transcript: bool) -> AiInsightDto {
        AiInsightDto {
            call_id: "voicemail:x".to_string(),
            created_at: 0,
            duration_secs: 3,
            segments: Vec::new(),
            language: None,
            summary_headline: None,
            summary_points: Vec::new(),
            status: "complete".to_string(),
            narrowband: false,
            action_items: Vec::new(),
            degraded: false,
            has_transcript,
        }
    }

    /// A voicemail with no speech is a finished transcription with no
    /// segments. It must count as cached, or every open re-downloads and
    /// re-runs the model for nothing.
    #[test]
    fn a_stored_no_speech_result_counts_as_cached() {
        assert!(is_voicemail_transcript_cached(&dto(true)));
        assert!(!is_voicemail_transcript_cached(&dto(false)));
    }

    /// Deleting a voicemail removes the transcript stored under that
    /// account's key, and no other account's.
    #[test]
    fn deleting_a_voicemail_forgets_its_own_transcript() {
        let mut removed = Vec::new();
        let result = forget_voicemail_transcript("acct-a", "m1", |key| {
            removed.push(key.to_string());
            Ok(true)
        });
        assert_eq!(result, Ok(true));
        assert_eq!(removed, vec![voicemail_call_id("acct-a", "m1")]);
    }

    /// A PBX id is joined into a path, so separators and dots must not survive.
    #[test]
    fn a_message_id_cannot_walk_out_of_the_storage_directory() {
        assert_eq!(safe_file_stem("m42"), "m42");
        assert_eq!(safe_file_stem("../../etc/passwd"), "______etc_passwd");
        assert!(!safe_file_stem("a/b\\c").contains(['/', '\\', '.']));
        assert_eq!(safe_file_stem(""), "voicemail");
        assert_eq!(safe_file_stem(&"x".repeat(200)).len(), 64);
    }

    /// The date the summary prompt is given, from UNIX time, around the
    /// awkward edges: epoch, leap day, year end.
    #[test]
    fn date_label_is_the_utc_civil_date() {
        assert_eq!(date_label(0), "1970-01-01");
        assert_eq!(date_label(1_777_564_800), "2026-04-30");
        assert_eq!(date_label(1_709_164_800), "2024-02-29");
        assert_eq!(date_label(1_767_225_599), "2025-12-31");
        assert_eq!(date_label(1_767_225_600), "2026-01-01");
    }
}
