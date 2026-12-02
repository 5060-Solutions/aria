//! The recording consent tone: a short beep that lets the other party know the
//! call is being recorded, played when a recording starts and, if the user
//! chose that, again at a fixed interval until it stops.
//!
//! rtp-engine does the audio: the tone is mixed into the outgoing stream (also
//! while muted), into local playback, and into the recording. This module
//! decides *when* to play or stop it, as a pure function over the account's
//! setting, so the rules are testable without a call. A call that is not
//! recording never gets a tone.

use std::time::Duration;

use rtp_engine::{MediaSession, ToneSpec};

/// The beep's pitch, in hertz. Well inside the narrowest codec's band
/// (4 kHz at 8 kHz sampling) and clear of speech's loudest region.
const TONE_HZ: f32 = 1400.0;
/// How long each beep lasts.
const TONE_DURATION: Duration = Duration::from_millis(200);
/// The beep's peak level in dBFS: audible over speech, not startling.
const TONE_LEVEL_DBFS: f32 = -15.0;

/// The repeat intervals the settings offer, in seconds.
pub const REPEAT_CHOICES_SECS: [u32; 3] = [15, 30, 60];

/// An account's consent tone choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConsentToneSetting {
    /// Play a tone when recording starts.
    pub enabled: bool,
    /// Repeat the tone at this interval while recording. `None` plays it once.
    pub repeat: Option<Duration>,
}

impl ConsentToneSetting {
    /// The setting an account has chosen.
    pub fn of(account: &super::account::AccountConfig) -> Self {
        Self::from_config(account.recording_tone, account.recording_tone_repeat_secs)
    }

    /// Builds the setting from the account's two fields. A repeat value that
    /// is not one of the offered choices (including 0) means "once".
    pub fn from_config(enabled: bool, repeat_secs: u32) -> Self {
        let repeat = REPEAT_CHOICES_SECS
            .contains(&repeat_secs)
            .then(|| Duration::from_secs(u64::from(repeat_secs)));
        Self { enabled, repeat }
    }

    fn spec(self) -> ToneSpec {
        let spec = ToneSpec::new(TONE_HZ, TONE_DURATION, TONE_LEVEL_DBFS);
        match self.repeat {
            Some(every) => spec.repeating(every),
            None => spec,
        }
    }
}

/// What just happened to a call's recording or media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Recording started on the call's current session.
    RecordingStarted,
    /// Recording stopped, or the call is ending.
    RecordingStopped,
    /// The session was replaced (re-INVITE, move, transfer) and the recording
    /// carries on in the new one.
    MediaReplaced,
}

/// What to do with the tone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToneAction {
    Nothing,
    Play(ToneSpec),
    Stop,
}

/// Decides the tone's action. `recording` is whether the session in question
/// is recording right now.
///
/// A one-shot tone is not repeated when the media is replaced: the other
/// party already heard it when the recording began. A repeating tone starts
/// over on the new session, which has no timer of its own.
pub fn decide(setting: ConsentToneSetting, moment: Moment, recording: bool) -> ToneAction {
    match moment {
        Moment::RecordingStopped => ToneAction::Stop,
        _ if !recording || !setting.enabled => ToneAction::Nothing,
        Moment::RecordingStarted => ToneAction::Play(setting.spec()),
        Moment::MediaReplaced if setting.repeat.is_some() => ToneAction::Play(setting.spec()),
        Moment::MediaReplaced => ToneAction::Nothing,
    }
}

/// Something a tone can be played on: a media session, or a fake in tests.
pub trait ToneSink {
    fn play(&self, spec: ToneSpec) -> Result<(), String>;
    fn stop(&self);
}

impl ToneSink for MediaSession {
    fn play(&self, spec: ToneSpec) -> Result<(), String> {
        self.play_tone(spec).map_err(|e| e.to_string())
    }
    fn stop(&self) {
        self.stop_tone();
    }
}

/// Carries out `action` on `sink`. A tone that cannot play is an error for
/// the caller to show the user. It never stops the recording: the recording
/// matters more than the beep.
pub fn perform(sink: &impl ToneSink, action: ToneAction) -> Result<(), String> {
    match action {
        ToneAction::Nothing => Ok(()),
        ToneAction::Stop => {
            sink.stop();
            Ok(())
        }
        ToneAction::Play(spec) => sink.play(spec).inspect_err(|e| {
            log::warn!("Could not play the recording consent tone: {}", e);
        }),
    }
}

/// Decides and performs in one step, for a sink whose recording state the
/// caller has already read.
pub fn apply_on(
    sink: &impl ToneSink,
    setting: ConsentToneSetting,
    moment: Moment,
    recording: bool,
) -> Result<(), String> {
    perform(sink, decide(setting, moment, recording))
}

/// Decides and performs in one step, reading the session's recording state.
pub fn apply(
    setting: ConsentToneSetting,
    moment: Moment,
    session: &MediaSession,
) -> Result<(), String> {
    apply_on(session, setting, moment, session.is_recording())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeSink {
        played: RefCell<Vec<ToneSpec>>,
        stops: RefCell<u32>,
        fail: bool,
    }

    impl ToneSink for FakeSink {
        fn play(&self, spec: ToneSpec) -> Result<(), String> {
            if self.fail {
                return Err("no audio".into());
            }
            self.played.borrow_mut().push(spec);
            Ok(())
        }
        fn stop(&self) {
            *self.stops.borrow_mut() += 1;
        }
    }

    fn on(repeat_secs: u32) -> ConsentToneSetting {
        ConsentToneSetting::from_config(true, repeat_secs)
    }

    #[test]
    fn off_by_default() {
        assert!(!ConsentToneSetting::default().enabled);
        assert_eq!(
            decide(
                ConsentToneSetting::default(),
                Moment::RecordingStarted,
                true
            ),
            ToneAction::Nothing
        );
    }

    #[test]
    fn repeat_must_be_an_offered_choice() {
        assert_eq!(on(0).repeat, None);
        assert_eq!(on(7).repeat, None);
        for secs in REPEAT_CHOICES_SECS {
            assert_eq!(on(secs).repeat, Some(Duration::from_secs(u64::from(secs))));
        }
    }

    #[test]
    fn plays_once_when_recording_starts() {
        let ToneAction::Play(spec) = decide(on(0), Moment::RecordingStarted, true) else {
            panic!("expected a tone");
        };
        assert_eq!(spec.repeat_every, None);
        assert_eq!(spec.frequency_hz, 1400.0);
        assert_eq!(spec.duration, Duration::from_millis(200));
        assert_eq!(spec.level_dbfs, -15.0);
    }

    #[test]
    fn repeats_at_the_chosen_interval() {
        let ToneAction::Play(spec) = decide(on(30), Moment::RecordingStarted, true) else {
            panic!("expected a tone");
        };
        assert_eq!(spec.repeat_every, Some(Duration::from_secs(30)));
    }

    #[test]
    fn never_plays_when_not_recording() {
        for moment in [Moment::RecordingStarted, Moment::MediaReplaced] {
            assert_eq!(decide(on(15), moment, false), ToneAction::Nothing);
        }
    }

    #[test]
    fn disabled_never_plays() {
        let off = ConsentToneSetting::from_config(false, 30);
        for moment in [Moment::RecordingStarted, Moment::MediaReplaced] {
            assert_eq!(decide(off, moment, true), ToneAction::Nothing);
        }
    }

    #[test]
    fn stopping_always_stops_the_tone() {
        for setting in [ConsentToneSetting::default(), on(0), on(60)] {
            assert_eq!(
                decide(setting, Moment::RecordingStopped, false),
                ToneAction::Stop
            );
        }
    }

    #[test]
    fn replaced_media_restarts_only_a_repeating_tone() {
        assert_eq!(
            decide(on(0), Moment::MediaReplaced, true),
            ToneAction::Nothing
        );
        assert!(matches!(
            decide(on(60), Moment::MediaReplaced, true),
            ToneAction::Play(_)
        ));
    }

    #[test]
    fn perform_drives_the_sink() {
        let sink = FakeSink::default();
        perform(&sink, decide(on(15), Moment::RecordingStarted, true)).unwrap();
        perform(&sink, decide(on(15), Moment::RecordingStopped, false)).unwrap();
        perform(&sink, ToneAction::Nothing).unwrap();
        assert_eq!(sink.played.borrow().len(), 1);
        assert_eq!(*sink.stops.borrow(), 1);
    }

    fn failing() -> FakeSink {
        FakeSink {
            fail: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_tone_that_fails_to_play_is_reported_to_the_caller() {
        let sink = failing();
        let result = apply_on(&sink, on(0), Moment::RecordingStarted, true);
        assert_eq!(result, Err("no audio".to_string()));
        assert!(sink.played.borrow().is_empty());
    }

    #[test]
    fn a_repeating_tone_restarted_on_new_media_is_reported_too() {
        let result = apply_on(&failing(), on(30), Moment::MediaReplaced, true);
        assert_eq!(result, Err("no audio".to_string()));
    }

    #[test]
    fn nothing_is_reported_when_no_tone_was_due() {
        // Each of these would play nothing, so a failing sink is never asked.
        let sink = failing();
        let cases = [
            (on(0), Moment::RecordingStarted, false),
            (
                ConsentToneSetting::default(),
                Moment::RecordingStarted,
                true,
            ),
            (on(0), Moment::MediaReplaced, true),
            (on(15), Moment::RecordingStopped, false),
        ];
        for (setting, moment, recording) in cases {
            assert_eq!(apply_on(&sink, setting, moment, recording), Ok(()));
        }
    }

    #[test]
    fn a_failed_tone_does_not_stop_the_recording_path() {
        // The sink's failure is an error to report, and nothing else: no
        // stop is sent for a tone that never started.
        let sink = failing();
        let _ = apply_on(&sink, on(0), Moment::RecordingStarted, true);
        assert_eq!(*sink.stops.borrow(), 0);
    }
}
