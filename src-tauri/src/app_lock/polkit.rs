//! The app lock prompt on Linux: polkit's `CheckAuthorization` on the system
//! bus, with user interaction allowed. The desktop's own authentication agent
//! (GNOME Shell, KDE, the MATE and XFCE agents) shows the dialog and asks for
//! the account password; this process never sees it.
//!
//! The action (`com.5060solutions.aria.unlock`) is declared by a policy file
//! the package installs (`src-tauri/linux/com.5060solutions.aria.policy`) with
//! `auth_self`, which means "the user's own password, every time". Without
//! that file polkit refuses to check the action, and the lock reports itself
//! unavailable with a hint saying so.
//!
//! The check sits behind [`Authority`], so the rules (what counts as a pass, a
//! cancel, a missing agent, a policy that would let anyone through) are tested
//! with a fake; only [`ZbusAuthority`] touches the bus.

use super::{Availability, UserAuthenticator};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

/// The polkit action the policy file declares.
pub const ACTION_ID: &str = "com.5060solutions.aria.unlock";

/// Where the package puts the policy file.
#[cfg_attr(not(test), allow(dead_code))]
pub const POLICY_PATH: &str = "/usr/share/polkit-1/actions/com.5060solutions.aria.policy";

/// What `CheckAuthorization` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReply {
    /// The caller is authorized now.
    pub authorized: bool,
    /// Authorization could be had by authenticating (the policy asks for a
    /// password and the caller is not authorized yet).
    pub challenge: bool,
    /// The person closed the dialog (`polkit.dismissed` in the details).
    pub dismissed: bool,
}

/// Why a check could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorityError {
    /// There is no system bus, or nothing owns `org.freedesktop.PolicyKit1`.
    NoAuthority(String),
    /// polkit does not know [`ACTION_ID`]: the policy file is not installed.
    NoAction(String),
    Other(String),
}

/// What polkit offers, as far as the lock needs it.
pub trait Authority: Send + Sync {
    /// Check the action for this process. With `interaction` the agent may show
    /// its dialog and the call returns once the person answers; without it the
    /// call only says what would be needed.
    fn check(
        &self,
        interaction: bool,
        message: &str,
        cancellation_id: &str,
    ) -> Result<CheckReply, AuthorityError>;

    /// Closes a dialog opened by `check` with this `cancellation_id`.
    fn cancel(&self, cancellation_id: &str);
}

/// Sorts a D-Bus error into what the person can do about it.
pub fn classify_error(name: &str, message: &str) -> AuthorityError {
    match name {
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner"
        | "org.freedesktop.DBus.Error.NoServer"
        | "org.freedesktop.DBus.Error.FileNotFound" => {
            AuthorityError::NoAuthority(message.to_string())
        }
        _ if message.contains("not registered") => AuthorityError::NoAction(message.to_string()),
        _ => AuthorityError::Other(format!("{name}: {message}")),
    }
}

/// What the availability check says for what polkit answered without
/// interaction.
pub fn availability_of(check: Result<CheckReply, AuthorityError>) -> Availability {
    let unavailable = |reason: String| Availability::Unavailable { reason };
    match check {
        // A policy that authorizes without asking would let anyone through
        // and make the lock a no-op, so it is not a lock at all.
        Ok(r) if r.authorized => unavailable(format!(
            "The polkit policy for {ACTION_ID} allows this without a password, so the lock would not ask. Restore the installed policy ({POLICY_PATH})."
        )),
        Ok(r) if r.challenge => Availability::Available {
            method: "Account password".into(),
        },
        Ok(_) => unavailable(format!(
            "The polkit policy for {ACTION_ID} does not allow asking for a password here."
        )),
        Err(AuthorityError::NoAuthority(why)) => unavailable(format!(
            "polkit is not running on this computer ({why}). Install polkit and sign in to a desktop session with an authentication agent."
        )),
        Err(AuthorityError::NoAction(_)) => unavailable(format!(
            "The Aria polkit policy is not installed. Install Aria from its .deb or .rpm package, or copy com.5060solutions.aria.policy to {POLICY_PATH}."
        )),
        Err(AuthorityError::Other(why)) => unavailable(format!("polkit could not be asked: {why}")),
    }
}

/// What the answer to an interactive check means for the lock. A dismissed
/// dialog is "not unlocked"; a refusal nobody was asked about means there was
/// no authentication agent to ask (the agent keeps asking after a wrong
/// password, so a refusal without a dismissal is not a wrong password).
pub fn outcome_of(check: Result<CheckReply, AuthorityError>) -> Result<bool, String> {
    match check {
        Ok(r) if r.authorized => Ok(true),
        Ok(r) if r.dismissed => Ok(false),
        Ok(_) => Err(
            "No polkit authentication agent answered. Sign in to a desktop session that runs one (GNOME, KDE, XFCE and MATE do)."
                .into(),
        ),
        Err(AuthorityError::NoAuthority(why)) => Err(format!("polkit is not running ({why})")),
        Err(AuthorityError::NoAction(_)) => {
            Err(format!("The Aria polkit policy is not installed ({POLICY_PATH})"))
        }
        Err(AuthorityError::Other(why)) => Err(format!("polkit could not be asked: {why}")),
    }
}

/// [`UserAuthenticator`] over any [`Authority`].
pub struct PolkitAuthenticator {
    authority: Arc<dyn Authority>,
    wait: Duration,
}

impl PolkitAuthenticator {
    pub fn new(authority: Arc<dyn Authority>, wait: Duration) -> Self {
        Self { authority, wait }
    }
}

/// Makes each prompt's cancellation id distinct.
fn next_cancellation_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "aria-unlock-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

impl UserAuthenticator for PolkitAuthenticator {
    fn availability(&self) -> Availability {
        availability_of(self.authority.check(false, "", &next_cancellation_id()))
    }

    fn authenticate(&self, reason: &str) -> Result<bool, String> {
        let id = next_cancellation_id();
        let (tx, rx) = mpsc::channel();
        {
            let authority = Arc::clone(&self.authority);
            let id = id.clone();
            let message = reason.to_string();
            std::thread::spawn(move || {
                let _ = tx.send(authority.check(true, &message, &id));
            });
        }
        match rx.recv_timeout(self.wait) {
            Ok(check) => outcome_of(check),
            Err(_) => {
                // Nobody answered: close the dialog so it cannot hold the
                // one-prompt gate forever.
                self.authority.cancel(&id);
                Err("The polkit prompt timed out".into())
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use bus::ZbusAuthority;

#[cfg(target_os = "linux")]
mod bus {
    use super::{classify_error, Authority, AuthorityError, CheckReply, ACTION_ID};
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value;

    const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
    /// `CheckAuthorizationFlags.AllowUserInteraction`.
    const ALLOW_USER_INTERACTION: u32 = 1;

    /// polkit on the system bus.
    pub struct ZbusAuthority;

    fn error_of(e: zbus::Error) -> AuthorityError {
        match &e {
            zbus::Error::MethodError(name, message, _) => {
                classify_error(name.as_str(), message.as_deref().unwrap_or(""))
            }
            // The bus itself is not there (no socket, refused).
            zbus::Error::InputOutput(_) | zbus::Error::Address(_) => {
                AuthorityError::NoAuthority(e.to_string())
            }
            _ => AuthorityError::Other(e.to_string()),
        }
    }

    fn proxy(conn: &Connection) -> Result<Proxy<'_>, AuthorityError> {
        Proxy::new(
            conn,
            AUTHORITY,
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
        )
        .map_err(error_of)
    }

    impl Authority for ZbusAuthority {
        fn check(
            &self,
            interaction: bool,
            message: &str,
            cancellation_id: &str,
        ) -> Result<CheckReply, AuthorityError> {
            let conn = Connection::system().map_err(error_of)?;
            let me = conn
                .unique_name()
                .map(|n| n.to_string())
                .ok_or_else(|| AuthorityError::Other("the bus gave no connection name".into()))?;
            // The subject is this connection, so the answer is about this
            // process and cannot be borrowed by another.
            let subject: (&str, HashMap<&str, Value<'_>>) =
                ("system-bus-name", HashMap::from([("name", Value::from(me))]));
            let mut details: HashMap<&str, &str> = HashMap::new();
            if !message.is_empty() {
                details.insert("polkit.message", message);
            }
            let flags = if interaction { ALLOW_USER_INTERACTION } else { 0 };
            let reply: (bool, bool, HashMap<String, String>) = proxy(&conn)?
                .call("CheckAuthorization", &(subject, ACTION_ID, details, flags, cancellation_id))
                .map_err(error_of)?;
            Ok(CheckReply {
                authorized: reply.0,
                challenge: reply.1,
                dismissed: reply.2.get("polkit.dismissed").is_some_and(|v| v == "true"),
            })
        }

        fn cancel(&self, cancellation_id: &str) {
            if let Ok(conn) = Connection::system() {
                if let Ok(p) = proxy(&conn) {
                    let _ = p.call::<_, _, ()>("CancelCheckAuthorization", &(cancellation_id,));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn reply(authorized: bool, challenge: bool, dismissed: bool) -> CheckReply {
        CheckReply { authorized, challenge, dismissed }
    }

    #[derive(Default)]
    struct Fake {
        answers: Mutex<Vec<Result<CheckReply, AuthorityError>>>,
        asked: Mutex<Vec<(bool, String)>>,
        canceled: Mutex<Vec<String>>,
        hang: bool,
    }

    impl Fake {
        fn answering(a: Result<CheckReply, AuthorityError>) -> Arc<Self> {
            Arc::new(Self { answers: Mutex::new(vec![a]), ..Default::default() })
        }
    }

    impl Authority for Fake {
        fn check(&self, interaction: bool, message: &str, _id: &str) -> Result<CheckReply, AuthorityError> {
            self.asked.lock().unwrap().push((interaction, message.to_string()));
            if self.hang {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.answers.lock().unwrap().first().cloned().unwrap()
        }
        fn cancel(&self, id: &str) {
            self.canceled.lock().unwrap().push(id.to_string());
        }
    }

    fn auth(fake: &Arc<Fake>) -> PolkitAuthenticator {
        PolkitAuthenticator::new(fake.clone(), Duration::from_secs(5))
    }

    #[test]
    fn a_policy_that_asks_for_a_password_is_available() {
        let fake = Fake::answering(Ok(reply(false, true, false)));
        assert_eq!(
            auth(&fake).availability(),
            Availability::Available { method: "Account password".into() }
        );
        // Availability never opens a dialog.
        assert!(!fake.asked.lock().unwrap()[0].0);
    }

    #[test]
    fn a_policy_that_lets_anyone_through_is_not_a_lock() {
        let fake = Fake::answering(Ok(reply(true, false, false)));
        assert!(matches!(auth(&fake).availability(), Availability::Unavailable { .. }));
    }

    #[test]
    fn a_policy_that_never_asks_is_unavailable() {
        let fake = Fake::answering(Ok(reply(false, false, false)));
        assert!(matches!(auth(&fake).availability(), Availability::Unavailable { .. }));
    }

    #[test]
    fn a_missing_polkit_and_a_missing_policy_file_say_so() {
        let Availability::Unavailable { reason } =
            availability_of(Err(AuthorityError::NoAuthority("no name".into())))
        else {
            panic!("expected unavailable")
        };
        assert!(reason.contains("polkit is not running"));
        let Availability::Unavailable { reason } =
            availability_of(Err(AuthorityError::NoAction("x".into())))
        else {
            panic!("expected unavailable")
        };
        assert!(reason.contains("policy is not installed"));
        assert!(reason.contains(POLICY_PATH));
    }

    #[test]
    fn a_pass_unlocks_and_the_reason_reaches_the_dialog() {
        let fake = Fake::answering(Ok(reply(true, false, false)));
        assert_eq!(auth(&fake).authenticate("Unlock Aria"), Ok(true));
        assert_eq!(fake.asked.lock().unwrap()[0], (true, "Unlock Aria".to_string()));
    }

    #[test]
    fn a_dismissed_dialog_is_not_unlocked_and_not_an_error() {
        let fake = Fake::answering(Ok(reply(false, true, true)));
        assert_eq!(auth(&fake).authenticate("x"), Ok(false));
    }

    #[test]
    fn a_refusal_nobody_was_asked_about_means_no_agent() {
        let fake = Fake::answering(Ok(reply(false, true, false)));
        let err = auth(&fake).authenticate("x").unwrap_err();
        assert!(err.contains("authentication agent"));
    }

    #[test]
    fn bus_errors_become_errors_not_unlocks() {
        let fake = Fake::answering(Err(AuthorityError::Other("boom".into())));
        assert!(auth(&fake).authenticate("x").is_err());
        let fake = Fake::answering(Err(AuthorityError::NoAction("x".into())));
        assert!(auth(&fake).authenticate("x").unwrap_err().contains(POLICY_PATH));
    }

    #[test]
    fn an_unanswered_prompt_is_canceled_and_fails() {
        let fake = Arc::new(Fake {
            answers: Mutex::new(vec![Ok(reply(true, false, false))]),
            hang: true,
            ..Default::default()
        });
        let a = PolkitAuthenticator::new(fake.clone(), Duration::from_millis(50));
        assert!(a.authenticate("x").unwrap_err().contains("timed out"));
        assert_eq!(fake.canceled.lock().unwrap().len(), 1);
    }

    #[test]
    fn each_prompt_has_its_own_cancellation_id() {
        assert_ne!(next_cancellation_id(), next_cancellation_id());
    }

    #[test]
    fn dbus_errors_are_sorted_by_what_the_person_can_do() {
        assert!(matches!(
            classify_error("org.freedesktop.DBus.Error.ServiceUnknown", "x"),
            AuthorityError::NoAuthority(_)
        ));
        assert!(matches!(
            classify_error(
                "org.freedesktop.PolicyKit1.Error.Failed",
                "Action com.5060solutions.aria.unlock is not registered"
            ),
            AuthorityError::NoAction(_)
        ));
        assert!(matches!(
            classify_error("org.freedesktop.PolicyKit1.Error.Failed", "boom"),
            AuthorityError::Other(_)
        ));
    }
}
