//! The optional app lock: the operating system's own user check (Touch ID or
//! the account password on macOS, Windows Hello on Windows) before the
//! recordings, transcripts and message threads are shown again.
//!
//! The check sits behind [`UserAuthenticator`], so the unlock rules are tested
//! with a fake. The platform prompts are not built yet: every platform reports
//! the lock as unavailable, and the app then refuses to turn it on. A native
//! implementation needs a signed build to be reached from the app (see the PR).

use serde::Serialize;

/// Whether this device can ask the user to authenticate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Availability {
    /// The device can prompt. `method` names what it will ask for, for the
    /// settings screen (for example "Touch ID or password"). No platform
    /// builds this yet, so outside the tests nothing constructs it.
    #[allow(dead_code)]
    Available { method: String },
    /// The device cannot prompt. `reason` is shown where the lock would be set.
    Unavailable { reason: String },
}

/// Asks the user to prove they are present.
pub trait UserAuthenticator: Send + Sync {
    fn availability(&self) -> Availability;

    /// Prompts the user with `reason`. `Ok(true)` when they passed, `Ok(false)`
    /// when they cancelled or failed, and `Err` when the prompt could not run.
    fn authenticate(&self, reason: &str) -> Result<bool, String>;
}

/// The authenticator for a platform whose prompt is not built: it reports why,
/// and never prompts.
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

/// The authenticator for this platform.
pub fn platform_authenticator() -> Box<dyn UserAuthenticator> {
    #[cfg(target_os = "macos")]
    let reason = "The Touch ID prompt is not available in this build";
    #[cfg(target_os = "windows")]
    let reason = "Windows Hello is not available in this build";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let reason = "App lock is not available on this platform";
    Box::new(UnavailableAuthenticator { reason })
}

/// Whether the app lock can be turned on here, for the settings screen.
#[tauri::command]
pub fn app_lock_availability() -> Availability {
    platform_authenticator().availability()
}

/// Asks the platform to unlock, with `reason` as the prompt's text (the
/// frontend passes it localised). `true` when the user passed.
#[tauri::command]
pub fn app_lock_unlock(reason: String) -> Result<bool, String> {
    unlock(platform_authenticator().as_ref(), &reason)
}

/// Unlocks through `auth`: `Ok(true)` when the user passed the check.
///
/// Without a prompt available nothing is asked and nothing is unlocked: the
/// lock stays shut, with the reason, rather than opening on a failed check.
pub fn unlock(auth: &dyn UserAuthenticator, reason: &str) -> Result<bool, String> {
    match auth.availability() {
        Availability::Available { .. } => auth.authenticate(reason),
        Availability::Unavailable { reason } => Err(reason),
    }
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
    fn a_cancelled_prompt_stays_locked() {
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
    fn the_platform_stub_reports_unavailable_and_never_prompts() {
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
    fn availability_serialises_with_a_kind_tag() {
        let json = serde_json::to_value(Availability::Available {
            method: "Touch ID".into(),
        })
        .unwrap();
        assert_eq!(json["kind"], "available");
        assert_eq!(json["method"], "Touch ID");
    }
}
