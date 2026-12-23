//! Reading the operating system's Focus / Do Not Disturb state, so the app can
//! mirror it to the account's Do Not Disturb (the policy is in
//! `src/utils/focusDnd.ts`, which sets the PBX flag through `pbx_me`).
//!
//! What each platform offers, as of this writing:
//! - macOS 12+: Focus status is read through `INFocusStatusCenter`, which
//!   needs the Communication Notifications entitlement (carried by the
//!   embedded provisioning profile, see `macos/`) and the person's permission,
//!   asked for only when they turn the sync on. Older macOS, a refused
//!   prompt, or a build without the entitlement reports
//!   [`FocusState::Unknown`].
//! - Windows 11: Focus sessions are read through
//!   `Windows.UI.Shell.FocusSessionManager`, which needs no permission prompt
//!   and has no documented package-identity requirement (unverified on
//!   hardware). Focus assist and the Do Not Disturb switch on their own have
//!   no documented state API, so they are not followed. A Windows without the
//!   class, or a failed call, reports `Unknown`. A Focus session the user set
//!   up not to silence notifications still counts as Focus, so it still turns
//!   the account's DND on.
//! - Linux (GNOME): the notification "show banners" switch is the setting that
//!   Do Not Disturb turns off, and it is public through gsettings. Other
//!   desktops report `Unknown`.
//!
//! `Unknown` means "do not change anything", which is what the sync needs: a
//! platform that cannot tell must not flip the account's DND.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
/// Other platforms only answer `Unknown`, so On and Off are never built there.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code)
)]
pub enum FocusState {
    On,
    Off,
    Unknown,
}

/// Parse `gsettings get org.gnome.desktop.notifications show-banners`, which
/// prints `true` or `false`. Anything else is `Unknown`.
#[cfg(any(target_os = "linux", test))]
pub fn parse_show_banners(output: &str) -> FocusState {
    match output.trim() {
        "false" => FocusState::On,
        "true" => FocusState::Off,
        _ => FocusState::Unknown,
    }
}

/// Where the OS answers "is a Focus on?", so the policy below can be tested
/// with a fake. macOS implements it with `INFocusStatusCenter`.
#[cfg(any(target_os = "macos", test))]
pub trait FocusSource {
    /// Whether the user has answered the Focus Status permission prompt.
    /// Never shows the prompt.
    fn authorization(&self) -> FocusAuth;
    /// Shows the permission prompt if it has not been answered, waits for the
    /// answer and returns the resulting status.
    fn request_authorization(&self) -> FocusAuth;
    /// Whether a Focus is on, or `None` when the OS does not say (no Focus
    /// configured, or the app is not authorized).
    fn is_focused(&self) -> Option<bool>;
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusAuth {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
}

/// The state without asking for anything: only an authorized app can read
/// Focus, and anything else must leave the account's Do Not Disturb alone.
#[cfg(any(target_os = "macos", test))]
pub fn read_focus(source: &dyn FocusSource) -> FocusState {
    if source.authorization() != FocusAuth::Authorized {
        return FocusState::Unknown;
    }
    match source.is_focused() {
        Some(true) => FocusState::On,
        Some(false) => FocusState::Off,
        None => FocusState::Unknown,
    }
}

/// Windows 11's Focus sessions (`Windows.UI.Shell.FocusSessionManager`), so the
/// mapping can be tested with a fake.
#[cfg(any(windows, test))]
pub trait FocusSessions {
    /// Whether this Windows build has the Focus session APIs at all.
    fn is_supported(&self) -> bool;
    /// Whether a Focus session is running, or `None` when the call failed.
    fn is_active(&self) -> Option<bool>;
}

/// A Focus session is Windows' Focus. It usually silences notifications too,
/// but a session the user configured not to still reports `On`, so account DND
/// turns on regardless. Anything the OS cannot say is `Unknown`, which leaves the
/// account's DND alone.
#[cfg(any(windows, test))]
pub fn read_focus_sessions(source: &dyn FocusSessions) -> FocusState {
    if !source.is_supported() {
        return FocusState::Unknown;
    }
    match source.is_active() {
        Some(true) => FocusState::On,
        Some(false) => FocusState::Off,
        None => FocusState::Unknown,
    }
}

/// Lets one permission prompt be open at a time. The prompt can wait minutes
/// for an answer, and a second request while it is open must not queue another
/// blocked thread behind it.
#[cfg(any(target_os = "macos", test))]
pub struct PromptGate(std::sync::atomic::AtomicBool);

#[cfg(any(target_os = "macos", test))]
pub struct PromptGuard<'a>(&'a PromptGate);

#[cfg(any(target_os = "macos", test))]
impl PromptGate {
    pub const fn new() -> Self {
        PromptGate(std::sync::atomic::AtomicBool::new(false))
    }

    /// `Some` for the one caller that may show the prompt; `None` while it is
    /// already open. Dropping the guard frees the gate.
    pub fn try_enter(&self) -> Option<PromptGuard<'_>> {
        use std::sync::atomic::Ordering;
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| PromptGuard(self))
    }
}

#[cfg(any(target_os = "macos", test))]
impl Drop for PromptGuard<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Called when the user turns the Focus sync on: shows the permission prompt
/// if it has not been answered yet and no other request has it open, then
/// reads the state.
#[cfg(any(target_os = "macos", test))]
pub fn request_focus_access(source: &dyn FocusSource, gate: &PromptGate) -> FocusState {
    // Only a never-answered prompt is shown. A refusal is final until the
    // person changes it in System Settings, and a restricted device cannot
    // grant it.
    if source.authorization() == FocusAuth::NotDetermined {
        if let Some(_open) = gate.try_enter() {
            source.request_authorization();
        }
    }
    read_focus(source)
}

/// `INFocusStatusCenter` (Intents.framework), macOS 12 and later. There is no
/// change notification for it, so the frontend polls (`FOCUS_POLL_MS`).
#[cfg(target_os = "macos")]
mod apple {
    use super::{FocusAuth, FocusSource};
    use block2::RcBlock;
    use objc2::runtime::AnyClass;
    use objc2_intents::{INFocusStatusAuthorizationStatus, INFocusStatusCenter};
    use std::sync::mpsc;
    use std::time::Duration;

    /// How long to wait for the person to answer the permission prompt.
    const PROMPT_WAIT: Duration = Duration::from_secs(300);

    pub struct SystemFocus;

    impl SystemFocus {
        /// `None` before macOS 12, where the class does not exist and
        /// messaging it would be undefined.
        fn center() -> Option<objc2::rc::Retained<INFocusStatusCenter>> {
            AnyClass::get(c"INFocusStatusCenter")?;
            // SAFETY: the class exists, and defaultCenter takes no arguments.
            Some(unsafe { INFocusStatusCenter::defaultCenter() })
        }
    }

    fn auth_from(status: INFocusStatusAuthorizationStatus) -> FocusAuth {
        if status == INFocusStatusAuthorizationStatus::Authorized {
            FocusAuth::Authorized
        } else if status == INFocusStatusAuthorizationStatus::Denied {
            FocusAuth::Denied
        } else if status == INFocusStatusAuthorizationStatus::Restricted {
            FocusAuth::Restricted
        } else {
            FocusAuth::NotDetermined
        }
    }

    impl FocusSource for SystemFocus {
        fn authorization(&self) -> FocusAuth {
            match Self::center() {
                // SAFETY: plain getter on a live object.
                Some(c) => auth_from(unsafe { c.authorizationStatus() }),
                // Before macOS 12 nothing can be read: treat as refused.
                None => FocusAuth::Restricted,
            }
        }

        fn request_authorization(&self) -> FocusAuth {
            let Some(center) = Self::center() else {
                return FocusAuth::Restricted;
            };
            let (tx, rx) = mpsc::channel();
            let handler = RcBlock::new(move |status: INFocusStatusAuthorizationStatus| {
                let _ = tx.send(auth_from(status));
            });
            // SAFETY: the block is copied by the framework and only sends on
            // a channel; it may run on any queue.
            unsafe { center.requestAuthorizationWithCompletionHandler(Some(&handler)) };
            rx.recv_timeout(PROMPT_WAIT)
                .unwrap_or_else(|_| self.authorization())
        }

        fn is_focused(&self) -> Option<bool> {
            let center = Self::center()?;
            // SAFETY: plain getters on live objects. isFocused is nil when
            // the OS does not say.
            let status = unsafe { center.focusStatus() };
            let flag = unsafe { status.isFocused() }?;
            Some(flag.boolValue())
        }
    }
}

/// `FocusSessionManager` (Windows 11). It is a plain WinRT class that does not
/// document a package-identity requirement; only its start and stop methods
/// are Limited Access Features, and Aria uses neither. There is no documented
/// API for the Do Not Disturb switch on its own, so only Focus sessions are
/// followed. The frontend polls (`FOCUS_POLL_MS`).
#[cfg(windows)]
mod shell {
    use super::FocusSessions;
    use windows::UI::Shell::FocusSessionManager;

    pub struct SystemSessions;

    impl FocusSessions for SystemSessions {
        fn is_supported(&self) -> bool {
            // An error here is a Windows without the class: not supported.
            FocusSessionManager::IsSupported().unwrap_or(false)
        }

        fn is_active(&self) -> Option<bool> {
            FocusSessionManager::GetDefault()
                .and_then(|m| m.IsFocusActive())
                .ok()
        }
    }
}

#[cfg(target_os = "macos")]
fn platform_state() -> FocusState {
    read_focus(&apple::SystemFocus)
}

#[cfg(windows)]
fn platform_state() -> FocusState {
    read_focus_sessions(&shell::SystemSessions)
}

#[cfg(target_os = "linux")]
#[cfg_attr(
    not(windows),
    expect(
        clippy::disallowed_methods,
        reason = "GNOME exposes banner settings through gsettings."
    )
)]
fn platform_state() -> FocusState {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.notifications", "show-banners"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map_or(FocusState::Unknown, |o| {
            parse_show_banners(&String::from_utf8_lossy(&o.stdout))
        })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn platform_state() -> FocusState {
    FocusState::Unknown
}

#[cfg(target_os = "macos")]
static PROMPT_GATE: PromptGate = PromptGate::new();

/// Called only when the user turns the Focus sync on. On macOS this shows the
/// Focus Status permission prompt the first time (and only then), with at
/// most one prompt open at a time; elsewhere it is the same as
/// [`os_focus_state`]. The caller must not hold anything up while it waits.
#[tauri::command]
pub async fn os_focus_request_access() -> FocusState {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "macos")]
        {
            request_focus_access(&apple::SystemFocus, &PROMPT_GATE)
        }
        #[cfg(not(target_os = "macos"))]
        {
            platform_state()
        }
    })
    .await
    .unwrap_or(FocusState::Unknown)
}

/// The OS Focus state now, read only: it never shows a permission prompt, so
/// the poll uses it. Never blocks on the UI.
#[tauri::command]
pub async fn os_focus_state() -> FocusState {
    tokio::task::spawn_blocking(platform_state)
        .await
        .unwrap_or(FocusState::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A scripted OS: `granted_on_prompt` is what the user answers.
    struct Fake {
        auth: Cell<FocusAuth>,
        granted_on_prompt: bool,
        focused: Cell<Option<bool>>,
        prompts: Cell<u32>,
    }

    impl Fake {
        fn new(auth: FocusAuth, focused: Option<bool>) -> Self {
            Fake {
                auth: Cell::new(auth),
                granted_on_prompt: true,
                focused: Cell::new(focused),
                prompts: Cell::new(0),
            }
        }
    }

    impl FocusSource for Fake {
        fn authorization(&self) -> FocusAuth {
            self.auth.get()
        }
        fn request_authorization(&self) -> FocusAuth {
            if self.auth.get() == FocusAuth::NotDetermined {
                self.prompts.set(self.prompts.get() + 1);
                self.auth.set(if self.granted_on_prompt {
                    FocusAuth::Authorized
                } else {
                    FocusAuth::Denied
                });
            }
            self.auth.get()
        }
        fn is_focused(&self) -> Option<bool> {
            self.focused.get()
        }
    }

    #[test]
    fn an_authorized_app_reports_focus_on_and_off() {
        let fake = Fake::new(FocusAuth::Authorized, Some(true));
        assert_eq!(read_focus(&fake), FocusState::On);
        fake.focused.set(Some(false));
        assert_eq!(read_focus(&fake), FocusState::Off);
    }

    #[test]
    fn an_authorized_app_that_is_told_nothing_reports_unknown() {
        let fake = Fake::new(FocusAuth::Authorized, None);
        assert_eq!(read_focus(&fake), FocusState::Unknown);
    }

    #[test]
    fn without_authorization_the_state_is_unknown_even_if_the_os_answers() {
        for auth in [
            FocusAuth::NotDetermined,
            FocusAuth::Denied,
            FocusAuth::Restricted,
        ] {
            let fake = Fake::new(auth, Some(true));
            assert_eq!(read_focus(&fake), FocusState::Unknown, "{auth:?}");
        }
    }

    #[test]
    fn reading_never_shows_the_prompt() {
        let fake = Fake::new(FocusAuth::NotDetermined, Some(true));
        read_focus(&fake);
        assert_eq!(fake.prompts.get(), 0);
    }

    #[test]
    fn turning_the_sync_on_prompts_once_and_then_reads() {
        let fake = Fake::new(FocusAuth::NotDetermined, Some(true));
        assert_eq!(
            request_focus_access(&fake, &PromptGate::new()),
            FocusState::On
        );
        assert_eq!(
            request_focus_access(&fake, &PromptGate::new()),
            FocusState::On
        );
        assert_eq!(fake.prompts.get(), 1);
    }

    #[test]
    fn a_refused_prompt_leaves_the_state_unknown_and_is_not_repeated() {
        let mut fake = Fake::new(FocusAuth::NotDetermined, Some(true));
        fake.granted_on_prompt = false;
        assert_eq!(
            request_focus_access(&fake, &PromptGate::new()),
            FocusState::Unknown
        );
        assert_eq!(
            request_focus_access(&fake, &PromptGate::new()),
            FocusState::Unknown
        );
        assert_eq!(fake.prompts.get(), 1);
        assert_eq!(fake.auth.get(), FocusAuth::Denied);
    }

    #[test]
    fn a_second_request_while_the_prompt_is_open_does_not_prompt_again() {
        let gate = PromptGate::new();
        let fake = Fake::new(FocusAuth::NotDetermined, Some(true));
        let _open = gate.try_enter().expect("gate is free");
        // The prompt is already up: this call reads the state and returns.
        assert_eq!(request_focus_access(&fake, &gate), FocusState::Unknown);
        assert_eq!(fake.prompts.get(), 0);
    }

    #[test]
    fn the_gate_is_released_when_the_prompt_is_answered() {
        let gate = PromptGate::new();
        let fake = Fake::new(FocusAuth::NotDetermined, Some(true));
        request_focus_access(&fake, &gate);
        assert!(gate.try_enter().is_some());
    }

    #[test]
    fn a_request_made_from_inside_the_prompt_is_skipped() {
        struct Reentrant<'a> {
            inner: Fake,
            gate: &'a PromptGate,
            nested: Cell<Option<FocusState>>,
        }
        impl FocusSource for Reentrant<'_> {
            fn authorization(&self) -> FocusAuth {
                self.inner.authorization()
            }
            fn request_authorization(&self) -> FocusAuth {
                self.nested.set(Some(request_focus_access(self, self.gate)));
                self.inner.request_authorization()
            }
            fn is_focused(&self) -> Option<bool> {
                self.inner.is_focused()
            }
        }
        let gate = PromptGate::new();
        let src = Reentrant {
            inner: Fake::new(FocusAuth::NotDetermined, Some(true)),
            gate: &gate,
            nested: Cell::new(None),
        };
        assert_eq!(request_focus_access(&src, &gate), FocusState::On);
        assert_eq!(src.nested.get(), Some(FocusState::Unknown));
        assert_eq!(src.inner.prompts.get(), 1);
    }

    #[test]
    fn a_restricted_device_is_never_prompted() {
        let fake = Fake::new(FocusAuth::Restricted, Some(true));
        assert_eq!(
            request_focus_access(&fake, &PromptGate::new()),
            FocusState::Unknown
        );
        assert_eq!(fake.prompts.get(), 0);
    }

    #[test]
    fn focus_turning_on_then_off_is_followed() {
        let fake = Fake::new(FocusAuth::Authorized, Some(false));
        assert_eq!(read_focus(&fake), FocusState::Off);
        fake.focused.set(Some(true));
        assert_eq!(read_focus(&fake), FocusState::On);
        fake.focused.set(Some(false));
        assert_eq!(read_focus(&fake), FocusState::Off);
    }

    /// A scripted Windows shell: `supported` is `FocusSessionManager::IsSupported`,
    /// `active` is `IsFocusActive` (`None` when the call failed).
    struct FakeSessions {
        supported: bool,
        active: Option<bool>,
    }

    impl FocusSessions for FakeSessions {
        fn is_supported(&self) -> bool {
            self.supported
        }
        fn is_active(&self) -> Option<bool> {
            self.active
        }
    }

    #[test]
    fn a_running_focus_session_is_focus_on_and_none_is_off() {
        let on = FakeSessions {
            supported: true,
            active: Some(true),
        };
        let off = FakeSessions {
            supported: true,
            active: Some(false),
        };
        assert_eq!(read_focus_sessions(&on), FocusState::On);
        assert_eq!(read_focus_sessions(&off), FocusState::Off);
    }

    #[test]
    fn a_windows_without_focus_session_support_is_unknown_even_if_it_answers() {
        let src = FakeSessions {
            supported: false,
            active: Some(true),
        };
        assert_eq!(read_focus_sessions(&src), FocusState::Unknown);
    }

    #[test]
    fn a_failed_focus_session_read_is_unknown_so_nothing_is_changed() {
        let src = FakeSessions {
            supported: true,
            active: None,
        };
        assert_eq!(read_focus_sessions(&src), FocusState::Unknown);
    }

    #[test]
    fn gsettings_banners_off_means_focus_on() {
        assert_eq!(parse_show_banners("false\n"), FocusState::On);
        assert_eq!(parse_show_banners("true\n"), FocusState::Off);
    }

    #[test]
    fn anything_else_is_unknown_so_nothing_is_changed() {
        assert_eq!(parse_show_banners(""), FocusState::Unknown);
        assert_eq!(parse_show_banners("No such schema"), FocusState::Unknown);
    }
}
