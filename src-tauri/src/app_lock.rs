//! The optional app lock: the operating system's own user check (Touch ID or
//! the account password on macOS, Windows Hello on Windows) before the
//! recordings, transcripts and message threads are shown again. On Linux the
//! check is polkit's, which has the desktop's authentication agent ask for the
//! account password (`polkit.rs`).
//!
//! The check sits behind [`UserAuthenticator`], so the unlock rules and the
//! mapping of each OS's answers are tested with fakes and plain codes; only
//! the thin `apple`, `hello` and `polkit::system_authority` parts touch the OS.
//! Where there is no prompt the lock reports itself unavailable.

#[cfg(any(target_os = "linux", test))]
mod polkit;

use serde::Serialize;

/// Whether this device can ask the user to authenticate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Availability {
    /// The device can prompt. `method` names what it will ask for (for
    /// example "Touch ID or password").
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows", target_os = "linux", test)),
        allow(dead_code)
    )]
    Available { method: String },
    /// The device cannot prompt. `reason` is shown where the lock would be set.
    Unavailable { reason: String },
}

/// Asks the user to prove they are present.
pub trait UserAuthenticator: Send + Sync {
    fn availability(&self) -> Availability;

    /// Prompts the user with `reason`. `Ok(true)` when they passed, `Ok(false)`
    /// when they canceled or failed, and `Err` when the prompt could not run.
    fn authenticate(&self, reason: &str) -> Result<bool, String>;
}

/// The authenticator for a platform with no system prompt: it reports why,
/// and never prompts.
#[cfg_attr(
    any(target_os = "macos", target_os = "windows", target_os = "linux"),
    allow(dead_code)
)]
pub struct UnavailableAuthenticator {
    reason: &'static str,
}

impl UserAuthenticator for UnavailableAuthenticator {
    fn availability(&self) -> Availability {
        Availability::Unavailable {
            reason: self.reason.to_string(),
        }
    }

    fn authenticate(&self, _reason: &str) -> Result<bool, String> {
        Err(self.reason.to_string())
    }
}

// `LAError` codes (LocalAuthentication) that mean the person did not pass,
// as opposed to the prompt being unable to run.
#[cfg(any(target_os = "macos", test))]
const LA_AUTHENTICATION_FAILED: i64 = -1;
#[cfg(any(target_os = "macos", test))]
const LA_USER_CANCEL: i64 = -2;
#[cfg(any(target_os = "macos", test))]
const LA_SYSTEM_CANCEL: i64 = -4;
#[cfg(any(target_os = "macos", test))]
const LA_APP_CANCEL: i64 = -9;

/// What macOS can offer, from `canEvaluatePolicy` for the device-owner policy
/// (`owner`, `Err` carrying the `LAError` code) and whether the biometrics-only
/// policy can run (`biometrics`). The owner policy falls back to the account
/// password, so a Mac without Touch ID still has a prompt; it is unavailable
/// only when the account has no password at all.
#[cfg(any(target_os = "macos", test))]
pub fn mac_availability(owner: Result<(), i64>, biometrics: bool) -> Availability {
    match owner {
        Ok(()) if biometrics => Availability::Available {
            method: "Touch ID or password".into(),
        },
        Ok(()) => Availability::Available {
            method: "Password".into(),
        },
        Err(code) => Availability::Unavailable {
            reason: format!(
                "macOS cannot ask for the account password here (LocalAuthentication error {code})"
            ),
        },
    }
}

/// The result of an `evaluatePolicy` reply. A cancel or a failed check is
/// "not unlocked" (`Ok(false)`), not an error, so the lock screen just stays.
#[cfg(any(target_os = "macos", test))]
pub fn mac_outcome(success: bool, error_code: Option<i64>) -> Result<bool, String> {
    if success {
        return Ok(true);
    }
    match error_code {
        Some(LA_AUTHENTICATION_FAILED | LA_USER_CANCEL | LA_SYSTEM_CANCEL | LA_APP_CANCEL) => {
            Ok(false)
        }
        Some(code) => Err(format!(
            "The macOS prompt could not run (LocalAuthentication error {code})"
        )),
        None => Err("The macOS prompt ended without an answer".into()),
    }
}

/// What Windows Hello can offer, from `UserConsentVerifierAvailability`.
/// "Busy" is a passing state, so the lock can still be turned on; the prompt
/// itself reports it if it is still busy when asked.
#[cfg(any(target_os = "windows", test))]
pub fn hello_availability(code: i32) -> Availability {
    match code {
        0 | 4 => Availability::Available {
            method: "Windows Hello".into(),
        },
        1 => unavailable("No Windows Hello device (camera, fingerprint reader or PIN) is present"),
        2 => unavailable("Windows Hello is not set up for this account"),
        3 => unavailable("Windows Hello is turned off by policy"),
        _ => unavailable("Windows Hello is not available"),
    }
}

#[cfg(any(target_os = "windows", test))]
fn unavailable(reason: &str) -> Availability {
    Availability::Unavailable {
        reason: reason.to_string(),
    }
}

/// The result of a `UserConsentVerificationResult`. Canceled and used-up
/// retries are "not unlocked"; the rest mean the prompt could not run.
#[cfg(any(target_os = "windows", test))]
pub fn hello_outcome(code: i32) -> Result<bool, String> {
    match code {
        0 => Ok(true),
        5 | 6 => Ok(false),
        4 => Err("Windows Hello is busy. Try again.".into()),
        other => match hello_availability(other) {
            Availability::Unavailable { reason } => Err(reason),
            Availability::Available { .. } => Err("Windows Hello could not run".into()),
        },
    }
}

/// How long to wait for the person to answer a prompt before giving up.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
const PROMPT_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// The longest prompt text passed to the OS, in characters.
const MAX_REASON_CHARS: usize = 200;

/// The prompt text used when the frontend sends none.
const DEFAULT_REASON: &str = "Unlock Aria";

/// The prompt text for the OS, from what the webview supplied: trimmed, with
/// control characters dropped, capped, and never empty. An empty string
/// reaching `evaluatePolicy` raises an NSException, which aborts the process
/// when it crosses the FFI boundary.
pub fn sanitize_reason(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let capped: String = cleaned.trim().chars().take(MAX_REASON_CHARS).collect();
    let capped = capped.trim();
    if capped.is_empty() {
        DEFAULT_REASON.to_string()
    } else {
        capped.to_string()
    }
}

/// Polls `done` every `interval` until it is true or `deadline` passes.
/// `true` when it finished in time. The caller cancels the work on `false`,
/// so a prompt nobody answers can never hold the gate for good.
#[cfg(any(target_os = "windows", test))]
pub fn poll_until(
    deadline: std::time::Duration,
    interval: std::time::Duration,
    mut done: impl FnMut() -> bool,
) -> bool {
    let start = std::time::Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        std::thread::sleep(interval.min(deadline.saturating_sub(start.elapsed())));
    }
}

/// `LAContext` (LocalAuthentication.framework). `evaluatePolicy` is
/// asynchronous and answers on a private queue; the caller is already on a
/// blocking thread (see `app_lock_unlock`), so waiting on a channel here
/// never holds up the Tauri runtime or the main thread.
#[cfg(target_os = "macos")]
mod apple {
    use super::{mac_availability, mac_outcome, Availability, UserAuthenticator, PROMPT_WAIT};
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};
    use std::sync::mpsc;

    pub struct SystemAuth;

    impl UserAuthenticator for SystemAuth {
        fn availability(&self) -> Availability {
            // SAFETY: a fresh context each time, and a plain query on it.
            let owner = unsafe {
                LAContext::new().canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication)
            }
            .map_err(|e| e.code() as i64);
            // SAFETY: as above.
            let biometrics = unsafe {
                LAContext::new()
                    .canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthenticationWithBiometrics)
            }
            .is_ok();
            mac_availability(owner, biometrics)
        }

        fn authenticate(&self, reason: &str) -> Result<bool, String> {
            // SAFETY: plain constructor.
            let context = unsafe { LAContext::new() };
            let (tx, rx) = mpsc::channel();
            let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
                // SAFETY: the framework passes nil or a live NSError for the
                // duration of the call.
                let code = unsafe { error.as_ref() }.map(|e| e.code() as i64);
                let _ = tx.send(mac_outcome(success.as_bool(), code));
            });
            let reason = NSString::from_str(reason);
            // SAFETY: the block is copied by the framework and only sends on
            // a channel, so it is fine to run on any queue.
            unsafe {
                context.evaluatePolicy_localizedReason_reply(
                    LAPolicy::DeviceOwnerAuthentication,
                    &reason,
                    &reply,
                )
            };
            match rx.recv_timeout(PROMPT_WAIT) {
                Ok(outcome) => outcome,
                Err(_) => {
                    // SAFETY: plain call on a live context; dismisses the sheet.
                    unsafe { context.invalidate() };
                    Err("The macOS prompt timed out".into())
                }
            }
        }
    }
}

/// `UserConsentVerifier` (Windows.Security.Credentials.UI). Asking through
/// `IUserConsentVerifierInterop` with the main window's handle makes the
/// Hello dialog a child of Aria's window, which is what puts it in front.
/// The plain `RequestVerificationAsync` has no owner and, in a desktop app,
/// can open behind it; it is only the fallback when no handle is known.
///
/// Not built or run on the development machine (macOS): it has to be
/// checked by CI and tried on Windows (see the PR).
#[cfg(target_os = "windows")]
mod hello {
    use super::{
        hello_availability, hello_outcome, poll_until, Availability, UserAuthenticator, PROMPT_WAIT,
    };
    use std::time::Duration;
    use windows::core::HSTRING;
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    };
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::{
        IUserConsentVerifierInterop, RoInitialize, RO_INIT_MULTITHREADED,
    };
    use windows_future::{AsyncStatus, IAsyncOperation};

    pub struct WindowsHello {
        /// The main window's `HWND` as an integer, or `None` when not known.
        pub window: Option<isize>,
    }

    /// The runtime's blocking threads have no WinRT apartment of their own.
    /// Calling this on a thread that already has one is harmless, and a
    /// thread already in another mode keeps working, so the result is ignored.
    fn ensure_apartment() {
        // SAFETY: takes only the mode.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    }

    impl UserAuthenticator for WindowsHello {
        fn availability(&self) -> Availability {
            ensure_apartment();
            let code = UserConsentVerifier::CheckAvailabilityAsync()
                .and_then(|op| op.join())
                .unwrap_or(UserConsentVerifierAvailability(-1));
            hello_availability(code.0)
        }

        fn authenticate(&self, reason: &str) -> Result<bool, String> {
            ensure_apartment();
            let message = HSTRING::from(reason);
            let operation: IAsyncOperation<UserConsentVerificationResult> = match self.window {
                Some(handle) => {
                    let interop =
                        windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>(
                        )
                        .map_err(|e| e.to_string())?;
                    // SAFETY: the handle came from Tauri's live main window.
                    unsafe {
                        interop.RequestVerificationForWindowAsync(
                            HWND(handle as *mut core::ffi::c_void),
                            &message,
                        )
                    }
                }
                None => UserConsentVerifier::RequestVerificationAsync(&message),
            }
            .map_err(|e| e.to_string())?;
            // Wait up to the deadline, then cancel the dialog: an unanswered
            // or hidden prompt must not hold the one-prompt gate forever.
            let finished = poll_until(PROMPT_WAIT, Duration::from_millis(100), || {
                operation
                    .Status()
                    .map(|status| status != AsyncStatus::Started)
                    .unwrap_or(true)
            });
            if !finished {
                let _ = operation.Cancel();
                return Ok(false);
            }
            let result = operation.GetResults().map_err(|e| e.to_string())?;
            hello_outcome(result.0)
        }
    }
}

/// The authenticator for this platform. `window` is the main window's native
/// handle, which only Windows uses (to parent the Hello dialog).
#[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
pub fn platform_authenticator(window: Option<isize>) -> Box<dyn UserAuthenticator> {
    #[cfg(target_os = "macos")]
    {
        Box::new(apple::SystemAuth)
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(hello::WindowsHello { window })
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(polkit::PolkitAuthenticator::new(
            std::sync::Arc::new(polkit::system_authority()),
            PROMPT_WAIT,
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Box::new(UnavailableAuthenticator {
            reason: "App lock is not available on this platform",
        })
    }
}

/// Lets one prompt be open at a time. The system prompt waits for the person,
/// and a second request while it is open must not stack another on top.
pub struct PromptGate(std::sync::atomic::AtomicBool);

pub struct PromptGuard<'a>(&'a PromptGate);

impl PromptGate {
    pub const fn new() -> Self {
        PromptGate(std::sync::atomic::AtomicBool::new(false))
    }

    /// `Some` for the one caller that may prompt; `None` while a prompt is
    /// open. Dropping the guard frees the gate.
    pub fn try_enter(&self) -> Option<PromptGuard<'_>> {
        use std::sync::atomic::Ordering;
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| PromptGuard(self))
    }
}

impl Drop for PromptGuard<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, std::sync::atomic::Ordering::Release);
    }
}

static UNLOCK_GATE: PromptGate = PromptGate::new();

/// The main window's native handle for the Windows prompt; nothing elsewhere.
#[cfg(target_os = "windows")]
fn window_handle(window: &tauri::Window) -> Option<isize> {
    window.hwnd().ok().map(|h| h.0 as isize)
}

#[cfg(not(target_os = "windows"))]
fn window_handle(_window: &tauri::Window) -> Option<isize> {
    None
}

/// Shows and focuses the main window so the Hello dialog, which is its child,
/// opens in front of the user rather than behind or over a hidden window.
#[cfg(target_os = "windows")]
fn bring_to_front(window: &tauri::Window) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

#[cfg(not(target_os = "windows"))]
fn bring_to_front(_window: &tauri::Window) {}

/// Whether the app lock can be turned on here, for the settings screen. The
/// check can touch the OS (Windows Hello answers asynchronously), so it runs
/// on a blocking thread.
#[tauri::command]
pub async fn app_lock_availability(window: tauri::Window) -> Availability {
    let handle = window_handle(&window);
    tokio::task::spawn_blocking(move || platform_authenticator(handle).availability())
        .await
        .unwrap_or_else(|_| Availability::Unavailable {
            reason: String::new(),
        })
}

/// Asks the platform to unlock, with `reason` as the prompt's text (the
/// frontend passes it localized). `true` when the user passed. The prompt
/// waits for the person, so it runs on a blocking thread and never holds up
/// the Tauri runtime or the main thread.
#[tauri::command]
pub async fn app_lock_unlock(window: tauri::Window, reason: String) -> Result<bool, String> {
    let handle = window_handle(&window);
    bring_to_front(&window);
    tokio::task::spawn_blocking(move || {
        unlock_for_webview(
            &UNLOCK_GATE,
            platform_authenticator(handle).as_ref(),
            &reason,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// [`unlock`], unless a prompt is already open: then nothing new is asked and
/// the answer is "not unlocked", so a double click does not stack prompts.
pub fn unlock_once(
    gate: &PromptGate,
    auth: &dyn UserAuthenticator,
    reason: &str,
) -> Result<bool, String> {
    match gate.try_enter() {
        Some(_open) => unlock(auth, reason),
        None => Ok(false),
    }
}

/// Unlocks through `auth`: `Ok(true)` when the user passed the check.
///
/// Without a prompt available nothing is asked and nothing is unlocked: the
/// lock stays shut, with the reason, rather than opening on a failed check.
pub fn unlock(auth: &dyn UserAuthenticator, reason: &str) -> Result<bool, String> {
    match auth.availability() {
        Availability::Available { .. } => auth.authenticate(&sanitize_reason(reason)),
        Availability::Unavailable { reason } => Err(reason),
    }
}

/// The code the webview gets for a failed unlock, so it shows its own
/// localized text instead of the English detail (which is only logged).
pub const UNLOCK_UNAVAILABLE: &str = "unavailable";
pub const UNLOCK_FAILED: &str = "failed";

/// [`unlock_once`] with the error detail logged and replaced by a code.
pub fn unlock_for_webview(
    gate: &PromptGate,
    auth: &dyn UserAuthenticator,
    reason: &str,
) -> Result<bool, String> {
    let unavailable = matches!(auth.availability(), Availability::Unavailable { .. });
    unlock_once(gate, auth, reason).map_err(|detail| {
        log::warn!("app lock unlock failed: {detail}");
        if unavailable {
            UNLOCK_UNAVAILABLE
        } else {
            UNLOCK_FAILED
        }
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A prompt that answers as told and counts how often it was asked.
    struct FakeAuth {
        available: bool,
        pass: bool,
        prompts: AtomicUsize,
    }

    impl FakeAuth {
        fn new(available: bool, pass: bool) -> Self {
            Self {
                available,
                pass,
                prompts: AtomicUsize::new(0),
            }
        }
        fn prompts(&self) -> usize {
            self.prompts.load(Ordering::SeqCst)
        }
    }

    impl UserAuthenticator for FakeAuth {
        fn availability(&self) -> Availability {
            if self.available {
                Availability::Available {
                    method: "test".into(),
                }
            } else {
                Availability::Unavailable {
                    reason: "no prompt".into(),
                }
            }
        }

        fn authenticate(&self, _reason: &str) -> Result<bool, String> {
            self.prompts.fetch_add(1, Ordering::SeqCst);
            Ok(self.pass)
        }
    }

    #[test]
    fn a_passed_prompt_unlocks() {
        let auth = FakeAuth::new(true, true);
        assert_eq!(unlock(&auth, "Open recordings"), Ok(true));
        assert_eq!(auth.prompts(), 1);
    }

    #[test]
    fn a_canceled_prompt_stays_locked() {
        let auth = FakeAuth::new(true, false);
        assert_eq!(unlock(&auth, "Open recordings"), Ok(false));
        assert_eq!(auth.prompts(), 1);
    }

    #[test]
    fn without_a_prompt_nothing_is_asked_and_the_lock_stays_shut() {
        let auth = FakeAuth::new(false, true);
        assert_eq!(unlock(&auth, "Open recordings"), Err("no prompt".into()));
        assert_eq!(auth.prompts(), 0);
    }

    #[test]
    fn the_unavailable_authenticator_reports_why_and_never_prompts() {
        let auth = UnavailableAuthenticator {
            reason: "not built",
        };
        assert_eq!(
            auth.availability(),
            Availability::Unavailable {
                reason: "not built".into()
            }
        );
        assert_eq!(auth.authenticate("x"), Err("not built".into()));
    }

    #[test]
    fn mac_owner_authentication_available_names_touch_id_when_enrolled() {
        assert_eq!(
            mac_availability(Ok(()), true),
            Availability::Available {
                method: "Touch ID or password".into()
            }
        );
    }

    #[test]
    fn mac_without_touch_id_falls_back_to_the_password() {
        assert_eq!(
            mac_availability(Ok(()), false),
            Availability::Available {
                method: "Password".into()
            }
        );
    }

    #[test]
    fn mac_without_a_login_password_is_unavailable() {
        // LAErrorPasscodeNotSet: nothing to prompt with.
        assert!(matches!(
            mac_availability(Err(-5), false),
            Availability::Unavailable { .. }
        ));
    }

    #[test]
    fn mac_reply_success_passes() {
        assert_eq!(mac_outcome(true, None), Ok(true));
    }

    #[test]
    fn mac_user_cancel_and_failures_stay_locked_without_an_error() {
        // AuthenticationFailed, UserCancel, SystemCancel, AppCancel.
        for code in [-1, -2, -4, -9] {
            assert_eq!(mac_outcome(false, Some(code)), Ok(false), "code {code}");
        }
    }

    #[test]
    fn mac_errors_that_mean_the_prompt_could_not_run_are_errors() {
        // PasscodeNotSet, NotInteractive, and an unknown code.
        for code in [-5, -1004, 12345] {
            assert!(mac_outcome(false, Some(code)).is_err(), "code {code}");
        }
        assert!(mac_outcome(false, None).is_err());
    }

    #[test]
    fn hello_available_or_busy_is_available() {
        for code in [0, 4] {
            assert!(
                matches!(hello_availability(code), Availability::Available { .. }),
                "code {code}"
            );
        }
    }

    #[test]
    fn hello_not_present_not_set_up_or_blocked_is_unavailable() {
        for code in [1, 2, 3, 99] {
            assert!(
                matches!(hello_availability(code), Availability::Unavailable { .. }),
                "code {code}"
            );
        }
    }

    #[test]
    fn hello_verified_passes_and_cancel_or_retries_exhausted_stay_locked() {
        assert_eq!(hello_outcome(0), Ok(true));
        assert_eq!(hello_outcome(6), Ok(false));
        assert_eq!(hello_outcome(5), Ok(false));
    }

    #[test]
    fn hello_results_that_mean_it_could_not_run_are_errors() {
        for code in [1, 2, 3, 4, 99] {
            assert!(hello_outcome(code).is_err(), "code {code}");
        }
    }

    #[test]
    fn only_one_prompt_is_open_at_a_time() {
        let gate = PromptGate::new();
        let first = gate.try_enter();
        assert!(first.is_some());
        assert!(gate.try_enter().is_none());
        drop(first);
        assert!(gate.try_enter().is_some());
    }

    #[test]
    fn a_second_unlock_while_one_is_open_is_ignored_not_queued() {
        let gate = PromptGate::new();
        let auth = FakeAuth::new(true, true);
        let _open = gate.try_enter();
        assert_eq!(unlock_once(&gate, &auth, "x"), Ok(false));
        assert_eq!(auth.prompts(), 0);
    }

    #[test]
    fn unlock_once_frees_the_gate_after_the_prompt() {
        let gate = PromptGate::new();
        let auth = FakeAuth::new(true, true);
        assert_eq!(unlock_once(&gate, &auth, "x"), Ok(true));
        assert_eq!(unlock_once(&gate, &auth, "x"), Ok(true));
        assert_eq!(auth.prompts(), 2);
    }

    #[test]
    fn an_empty_or_blank_reason_gets_the_default() {
        for raw in ["", "   ", "\n\t", "\0"] {
            assert_eq!(sanitize_reason(raw), DEFAULT_REASON, "{raw:?}");
        }
    }

    #[test]
    fn a_reason_is_trimmed_and_capped() {
        assert_eq!(sanitize_reason("  Open recordings \n"), "Open recordings");
        let long = "é".repeat(500);
        assert_eq!(sanitize_reason(&long).chars().count(), MAX_REASON_CHARS);
    }

    #[test]
    fn unlock_never_hands_the_os_an_empty_reason() {
        struct Capture(std::sync::Mutex<Vec<String>>);
        impl UserAuthenticator for Capture {
            fn availability(&self) -> Availability {
                Availability::Available { method: "t".into() }
            }
            fn authenticate(&self, reason: &str) -> Result<bool, String> {
                self.0.lock().unwrap().push(reason.to_string());
                Ok(true)
            }
        }
        let auth = Capture(Default::default());
        assert_eq!(unlock(&auth, ""), Ok(true));
        assert_eq!(unlock(&auth, "  Hi  "), Ok(true));
        assert_eq!(*auth.0.lock().unwrap(), vec![DEFAULT_REASON, "Hi"]);
    }

    #[test]
    fn a_prompt_that_never_answers_is_given_up_on_at_the_deadline() {
        use std::time::Duration;
        let finished = poll_until(Duration::from_millis(60), Duration::from_millis(5), || {
            false
        });
        assert!(!finished);
    }

    #[test]
    fn a_prompt_that_answers_in_time_finishes() {
        use std::time::Duration;
        let mut polls = 0;
        let finished = poll_until(Duration::from_secs(5), Duration::from_millis(1), || {
            polls += 1;
            polls >= 3
        });
        assert!(finished);
    }

    #[test]
    fn the_prompt_deadline_is_five_minutes() {
        assert_eq!(PROMPT_WAIT, std::time::Duration::from_secs(300));
    }

    /// Never answers on its own: like the Hello dialog, it gives up and is
    /// canceled once the deadline passes.
    struct HangingAuth {
        canceled: std::sync::atomic::AtomicBool,
    }

    impl UserAuthenticator for HangingAuth {
        fn availability(&self) -> Availability {
            Availability::Available { method: "t".into() }
        }
        fn authenticate(&self, _reason: &str) -> Result<bool, String> {
            use std::time::Duration;
            if !poll_until(Duration::from_millis(30), Duration::from_millis(5), || {
                false
            }) {
                self.canceled.store(true, Ordering::SeqCst);
                return Ok(false);
            }
            Ok(true)
        }
    }

    #[test]
    fn an_unanswered_prompt_is_canceled_and_frees_the_gate() {
        let gate = PromptGate::new();
        let auth = HangingAuth {
            canceled: Default::default(),
        };
        assert_eq!(unlock_once(&gate, &auth, "x"), Ok(false));
        assert!(auth.canceled.load(Ordering::SeqCst));
        assert!(gate.try_enter().is_some(), "the gate must be free again");
    }

    #[test]
    fn webview_errors_are_codes_not_english_text() {
        let gate = PromptGate::new();
        assert_eq!(
            unlock_for_webview(&gate, &FakeAuth::new(false, true), "x"),
            Err(UNLOCK_UNAVAILABLE.into())
        );
        struct Broken;
        impl UserAuthenticator for Broken {
            fn availability(&self) -> Availability {
                Availability::Available { method: "t".into() }
            }
            fn authenticate(&self, _: &str) -> Result<bool, String> {
                Err("detail".into())
            }
        }
        assert_eq!(
            unlock_for_webview(&gate, &Broken, "x"),
            Err(UNLOCK_FAILED.into())
        );
    }

    #[test]
    fn availability_serializes_with_a_kind_tag() {
        let json = serde_json::to_value(Availability::Available {
            method: "Touch ID".into(),
        })
        .unwrap();
        assert_eq!(json["kind"], "available");
        assert_eq!(json["method"], "Touch ID");
    }
}
