//! The Telephony usage page (0x0B) buttons and the LED page (0x08) lamps that
//! Jabra, Poly and Yealink headsets use, and what each one means for a call.
//!
//! Button usages come from the USB HID Usage Tables: Hook Switch, Flash, Hold,
//! Drop and Phone Mute are on 0x0B. The lamps are on the LED page: Mute, Off-Hook,
//! Ring and Hold. The Telephony page's own LED usages vary between vendors, so
//! only the LED page is used for output; the PR lists the headsets that still
//! need a real-device check.

use super::descriptor::{usage, Usage};

pub const HOOK_SWITCH: Usage = usage(0x0B, 0x20);
pub const FLASH: Usage = usage(0x0B, 0x21);
pub const HOLD: Usage = usage(0x0B, 0x23);
pub const DROP: Usage = usage(0x0B, 0x26);
pub const PHONE_MUTE: Usage = usage(0x0B, 0x2F);

pub const LED_MUTE: Usage = usage(0x08, 0x09);
pub const LED_OFF_HOOK: Usage = usage(0x08, 0x17);
pub const LED_RING: Usage = usage(0x08, 0x18);
pub const LED_HOLD: Usage = usage(0x08, 0x20);

/// Whether a device reporting these usages is a telephony headset worth
/// opening. A keyboard or a mouse with a stray Telephony page is not.
pub fn is_telephony_button(u: Usage) -> bool {
    matches!(u, HOOK_SWITCH | FLASH | HOLD | DROP | PHONE_MUTE)
}

/// What the app is doing with the line, as far as a headset lamp cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    Idle,
    /// An incoming call is alerting.
    Ringing,
    /// Outgoing, or established: the handset is off-hook.
    InCall,
}

/// The call state the headset mapping reads. The frontend sends this whenever
/// it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallState {
    pub phase: CallPhase,
    pub muted: bool,
    pub held: bool,
}

impl Default for CallState {
    fn default() -> Self {
        Self {
            phase: CallPhase::Idle,
            muted: false,
            held: false,
        }
    }
}

/// A call-control request a headset button makes. The frontend performs it
/// with the same code path as the on-screen control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HeadsetAction {
    Answer,
    HangUp,
    Reject,
    ToggleMute,
    ToggleHold,
}

/// The action for a button whose value just changed to `value`. For the hook
/// switch, `true` means lifted (off-hook) and `false` means replaced. For the
/// other buttons only the press (`true`) acts.
pub fn action_for_change(button: Usage, value: bool, state: CallState) -> Option<HeadsetAction> {
    match (button, value, state.phase) {
        (HOOK_SWITCH, true, CallPhase::Ringing) => Some(HeadsetAction::Answer),
        (HOOK_SWITCH, false, CallPhase::Ringing) => Some(HeadsetAction::Reject),
        (HOOK_SWITCH, false, CallPhase::InCall) => Some(HeadsetAction::HangUp),
        (DROP, true, CallPhase::Ringing) => Some(HeadsetAction::Reject),
        (DROP, true, CallPhase::InCall) => Some(HeadsetAction::HangUp),
        (PHONE_MUTE, true, CallPhase::InCall) => Some(HeadsetAction::ToggleMute),
        (FLASH | HOLD, true, CallPhase::InCall) => Some(HeadsetAction::ToggleHold),
        _ => None,
    }
}

/// The lamps a headset should show for `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lamps {
    pub off_hook: bool,
    pub ring: bool,
    pub mute: bool,
    pub hold: bool,
}

pub fn lamps_for(state: CallState) -> Lamps {
    let in_call = state.phase == CallPhase::InCall;
    Lamps {
        off_hook: in_call,
        ring: state.phase == CallPhase::Ringing,
        mute: in_call && state.muted,
        hold: in_call && state.held,
    }
}

/// The LED usages and their values for a set of lamps, in a fixed order.
pub fn lamp_values(lamps: Lamps) -> [(Usage, bool); 4] {
    [
        (LED_OFF_HOOK, lamps.off_hook),
        (LED_RING, lamps.ring),
        (LED_MUTE, lamps.mute),
        (LED_HOLD, lamps.hold),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_CALL: CallState = CallState {
        phase: CallPhase::InCall,
        muted: false,
        held: false,
    };
    const RINGING: CallState = CallState {
        phase: CallPhase::Ringing,
        muted: false,
        held: false,
    };

    #[test]
    fn lifting_the_handset_answers_a_ringing_call() {
        assert_eq!(
            action_for_change(HOOK_SWITCH, true, RINGING),
            Some(HeadsetAction::Answer)
        );
    }

    #[test]
    fn replacing_the_handset_hangs_up_or_rejects() {
        assert_eq!(
            action_for_change(HOOK_SWITCH, false, IN_CALL),
            Some(HeadsetAction::HangUp)
        );
        assert_eq!(
            action_for_change(HOOK_SWITCH, false, RINGING),
            Some(HeadsetAction::Reject)
        );
    }

    #[test]
    fn drop_rejects_a_ringing_call_and_ends_one_in_progress() {
        assert_eq!(
            action_for_change(DROP, true, RINGING),
            Some(HeadsetAction::Reject)
        );
        assert_eq!(
            action_for_change(DROP, true, IN_CALL),
            Some(HeadsetAction::HangUp)
        );
    }

    #[test]
    fn mute_and_hold_act_only_in_a_call() {
        assert_eq!(
            action_for_change(PHONE_MUTE, true, IN_CALL),
            Some(HeadsetAction::ToggleMute)
        );
        assert_eq!(action_for_change(PHONE_MUTE, true, RINGING), None);
        assert_eq!(
            action_for_change(FLASH, true, IN_CALL),
            Some(HeadsetAction::ToggleHold)
        );
    }

    #[test]
    fn releasing_a_button_does_nothing() {
        assert_eq!(action_for_change(PHONE_MUTE, false, IN_CALL), None);
        assert_eq!(action_for_change(FLASH, false, IN_CALL), None);
    }

    #[test]
    fn idle_phone_takes_no_action_on_any_button() {
        let idle = CallState::default();
        for b in [HOOK_SWITCH, FLASH, HOLD, DROP, PHONE_MUTE] {
            assert_eq!(action_for_change(b, true, idle), None, "button {b:#x}");
        }
    }

    #[test]
    fn lamps_follow_the_call() {
        assert_eq!(
            lamps_for(RINGING),
            Lamps {
                off_hook: false,
                ring: true,
                mute: false,
                hold: false
            }
        );
        let muted_on_hold = CallState {
            muted: true,
            held: true,
            ..IN_CALL
        };
        assert_eq!(
            lamps_for(muted_on_hold),
            Lamps {
                off_hook: true,
                ring: false,
                mute: true,
                hold: true
            }
        );
        // Mute and hold are not lit for an idle phone, even if the flags are
        // left over from the last call.
        let stale = CallState {
            phase: CallPhase::Idle,
            muted: true,
            held: true,
        };
        assert_eq!(lamps_for(stale), Lamps::default());
    }

    #[test]
    fn telephony_buttons_are_recognised_and_others_are_not() {
        assert!(is_telephony_button(PHONE_MUTE));
        assert!(!is_telephony_button(usage(0x07, 0x01)));
    }
}
