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
}

/// Why a check could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorityError {
    /// There is no system bus, or nothing owns `org.freedesktop.PolicyKit1`.
    NoAuthority(String),
    /// polkit answered that no authentication agent is running in this
    /// session (nothing could show the dialog).
    NoAgent(String),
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
        _ if message.to_lowercase().contains("authentication agent") => {
            AuthorityError::NoAgent(message.to_string())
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
        Err(AuthorityError::NoAgent(_)) => unavailable(
            "No polkit authentication agent is running in this session. Sign in to a desktop session that runs one (GNOME, KDE, XFCE and MATE do).".into(),
        ),
        Err(AuthorityError::NoAction(_)) => unavailable(format!(
            "The Aria polkit policy is not installed. Install Aria from its .deb or .rpm package, or copy com.5060solutions.aria.policy to {POLICY_PATH}."
        )),
        Err(AuthorityError::Other(why)) => unavailable(format!("polkit could not be asked: {why}")),
    }
}

/// What the answer to an interactive check means for the lock. Any answer
/// that is not an authorization (the person closed the dialog, gave up, or
/// failed to authenticate) is "not unlocked", not an error: polkit reports a
/// dismissal as a plain refusal, and `polkit.dismissed` is not always set. A
/// missing authentication agent is different: polkit answers that with an
/// error, because nobody could be asked.
pub fn outcome_of(check: Result<CheckReply, AuthorityError>) -> Result<bool, String> {
    match check {
        Ok(r) => Ok(r.authorized),
        Err(AuthorityError::NoAgent(_)) => Err(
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

/// How long the availability check waits for polkit before giving up.
const AVAILABILITY_WAIT: Duration = Duration::from_secs(10);

/// [`UserAuthenticator`] over any [`Authority`].
pub struct PolkitAuthenticator {
    authority: Arc<dyn Authority>,
    wait: Duration,
    availability_wait: Duration,
}

impl PolkitAuthenticator {
    pub fn new(authority: Arc<dyn Authority>, wait: Duration) -> Self {
        Self {
            authority,
            wait,
            availability_wait: AVAILABILITY_WAIT,
        }
    }

    /// Runs a check on its own thread and waits at most `wait` for it. On
    /// timeout the check is canceled, so a dialog cannot hold the gate.
    fn check_within(
        &self,
        interaction: bool,
        message: &str,
        wait: Duration,
    ) -> Option<Result<CheckReply, AuthorityError>> {
        let id = next_cancellation_id();
        let (tx, rx) = mpsc::channel();
        {
            let authority = Arc::clone(&self.authority);
            let id = id.clone();
            let message = message.to_string();
            std::thread::spawn(move || {
                let _ = tx.send(authority.check(interaction, &message, &id));
            });
        }
        match rx.recv_timeout(wait) {
            Ok(check) => Some(check),
            Err(_) => {
                self.authority.cancel(&id);
                None
            }
        }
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
        match self.check_within(false, "", self.availability_wait) {
            Some(check) => availability_of(check),
            None => Availability::Unavailable {
                reason:
                    "polkit did not answer in time. Check that polkit is running and try again."
                        .into(),
            },
        }
    }

    fn authenticate(&self, reason: &str) -> Result<bool, String> {
        match self.check_within(true, reason, self.wait) {
            Some(check) => outcome_of(check),
            None => Err("The polkit prompt timed out".into()),
        }
    }
}

/// One connection to the system bus. Everything that must be tied together
/// goes through the same wire: polkit identifies the caller by its bus name
/// and ties a cancellation to the caller that started the check, so a cancel
/// sent from another connection would be ignored.
pub trait Wire: Send + Sync {
    fn check(
        &self,
        interaction: bool,
        message: &str,
        cancellation_id: &str,
    ) -> Result<CheckReply, AuthorityError>;
    fn cancel(&self, cancellation_id: &str);
}

type Connect = Box<dyn Fn() -> Result<Arc<dyn Wire>, AuthorityError> + Send + Sync>;

/// An [`Authority`] that opens one [`Wire`] on first use and sends every check
/// and every cancel over it.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub struct BusAuthority {
    connect: Connect,
    wire: std::sync::Mutex<Option<Arc<dyn Wire>>>,
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
impl BusAuthority {
    pub fn new(connect: Connect) -> Self {
        Self {
            connect,
            wire: std::sync::Mutex::new(None),
        }
    }

    fn wire(&self) -> Result<Arc<dyn Wire>, AuthorityError> {
        let mut slot = self.wire.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(w) = slot.as_ref() {
            return Ok(Arc::clone(w));
        }
        let w = (self.connect)()?;
        *slot = Some(Arc::clone(&w));
        Ok(w)
    }
}

impl Authority for BusAuthority {
    fn check(
        &self,
        interaction: bool,
        message: &str,
        cancellation_id: &str,
    ) -> Result<CheckReply, AuthorityError> {
        self.wire()?.check(interaction, message, cancellation_id)
    }

    fn cancel(&self, cancellation_id: &str) {
        if let Ok(w) = self.wire() {
            w.cancel(cancellation_id);
        }
    }
}

#[cfg(target_os = "linux")]
pub fn system_authority() -> BusAuthority {
    BusAuthority::new(Box::new(|| {
        bus::ZbusWire::open().map(|w| Arc::new(w) as Arc<dyn Wire>)
    }))
}

#[cfg(target_os = "linux")]
mod bus {
    use super::{classify_error, AuthorityError, CheckReply, Wire, ACTION_ID};
    use std::collections::HashMap;
    use zbus::{Connection, Proxy, Variant};

    const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
    /// `CheckAuthorizationFlags.AllowUserInteraction`.
    const ALLOW_USER_INTERACTION: u32 = 1;

    /// A connection to the system bus.
    ///
    /// zbus's API is async only since 6.0, and the `Wire` trait is called
    /// from plain threads, so every call runs in `zbus::block_on`. Between
    /// calls zbus's own helper thread keeps the connection going, so a
    /// `cancel` from another thread is delivered while `check` waits.
    pub struct ZbusWire {
        conn: Connection,
        me: String,
    }

    fn error_of(e: zbus::Error) -> AuthorityError {
        match &e {
            zbus::Error::MethodError(name, message, _) => {
                classify_error(name.as_str(), message.as_deref().unwrap_or(""))
            }
            // The bus itself is not there (no socket, refused).
            zbus::Error::InputOutput(_) | zbus::Error::Address(_) | zbus::Error::Connection(..) => {
                AuthorityError::NoAuthority(e.to_string())
            }
            _ => AuthorityError::Other(e.to_string()),
        }
    }

    impl ZbusWire {
        pub fn open() -> Result<Self, AuthorityError> {
            let conn = zbus::block_on(Connection::system()).map_err(error_of)?;
            let me = conn
                .unique_name()
                .map(|n| n.to_string())
                .ok_or_else(|| AuthorityError::Other("the bus gave no connection name".into()))?;
            Ok(Self { conn, me })
        }

        async fn proxy(&self) -> Result<Proxy<'_>, AuthorityError> {
            Proxy::new(
                &self.conn,
                AUTHORITY,
                "/org/freedesktop/PolicyKit1/Authority",
                "org.freedesktop.PolicyKit1.Authority",
            )
            .await
            .map_err(error_of)
        }
    }

    impl Wire for ZbusWire {
        fn check(
            &self,
            interaction: bool,
            message: &str,
            cancellation_id: &str,
        ) -> Result<CheckReply, AuthorityError> {
            // The subject is this connection, so the answer is about this
            // process and cannot be borrowed by another.
            let subject: (&str, HashMap<&str, Variant<'_>>) = (
                "system-bus-name",
                HashMap::from([("name", Variant::from(self.me.clone()))]),
            );
            let mut details: HashMap<&str, &str> = HashMap::new();
            if !message.is_empty() {
                details.insert("polkit.message", message);
            }
            let flags = if interaction {
                ALLOW_USER_INTERACTION
            } else {
                0
            };
            let reply: (bool, bool, HashMap<String, String>) = zbus::block_on(async {
                self.proxy()
                    .await?
                    .call(
                        "CheckAuthorization",
                        &(subject, ACTION_ID, details, flags, cancellation_id),
                    )
                    .await
                    .map_err(error_of)
            })?;
            Ok(CheckReply {
                authorized: reply.0,
                challenge: reply.1,
            })
        }

        fn cancel(&self, cancellation_id: &str) {
            zbus::block_on(async {
                if let Ok(p) = self.proxy().await {
                    let _ = p
                        .call::<_, _, ()>("CancelCheckAuthorization", &(cancellation_id,))
                        .await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn reply(authorized: bool, challenge: bool) -> CheckReply {
        CheckReply {
            authorized,
            challenge,
        }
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
            Arc::new(Self {
                answers: Mutex::new(vec![a]),
                ..Default::default()
            })
        }
    }

    impl Authority for Fake {
        fn check(
            &self,
            interaction: bool,
            message: &str,
            _id: &str,
        ) -> Result<CheckReply, AuthorityError> {
            self.asked
                .lock()
                .unwrap()
                .push((interaction, message.to_string()));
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
        let fake = Fake::answering(Ok(reply(false, true)));
        assert_eq!(
            auth(&fake).availability(),
            Availability::Available {
                method: "Account password".into()
            }
        );
        // Availability never opens a dialog.
        assert!(!fake.asked.lock().unwrap()[0].0);
    }

    #[test]
    fn a_policy_that_lets_anyone_through_is_not_a_lock() {
        let fake = Fake::answering(Ok(reply(true, false)));
        assert!(matches!(
            auth(&fake).availability(),
            Availability::Unavailable { .. }
        ));
    }

    #[test]
    fn a_policy_that_never_asks_is_unavailable() {
        let fake = Fake::answering(Ok(reply(false, false)));
        assert!(matches!(
            auth(&fake).availability(),
            Availability::Unavailable { .. }
        ));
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
        let fake = Fake::answering(Ok(reply(true, false)));
        assert_eq!(auth(&fake).authenticate("Unlock Aria"), Ok(true));
        assert_eq!(
            fake.asked.lock().unwrap()[0],
            (true, "Unlock Aria".to_string())
        );
    }

    #[test]
    fn a_dismissed_dialog_is_not_unlocked_and_not_an_error() {
        let fake = Fake::answering(Ok(reply(false, true)));
        assert_eq!(auth(&fake).authenticate("x"), Ok(false));
    }

    #[test]
    fn a_refusal_is_not_unlocked_whether_or_not_the_details_say_dismissed() {
        // No `polkit.dismissed` detail reaches the lock any more: every
        // non-authorized answer is a plain "not unlocked".
        for challenge in [true, false] {
            let fake = Fake::answering(Ok(reply(false, challenge)));
            assert_eq!(auth(&fake).authenticate("x"), Ok(false));
        }
    }

    #[test]
    fn a_missing_agent_is_an_error_not_a_dismissal() {
        let fake = Fake::answering(Err(classify_error(
            "org.freedesktop.PolicyKit1.Error.Failed",
            "No authentication agent found",
        )));
        let err = auth(&fake).authenticate("x").unwrap_err();
        assert!(err.contains("authentication agent"));
        let Availability::Unavailable { reason } = auth(&fake).availability() else {
            panic!("expected unavailable")
        };
        assert!(reason.contains("authentication agent"));
    }

    #[test]
    fn availability_gives_up_on_a_polkit_that_never_answers() {
        let fake = Arc::new(Fake {
            answers: Mutex::new(vec![Ok(reply(false, true))]),
            hang: true,
            ..Default::default()
        });
        let mut a = PolkitAuthenticator::new(fake.clone(), Duration::from_secs(5));
        a.availability_wait = Duration::from_millis(50);
        let Availability::Unavailable { reason } = a.availability() else {
            panic!("expected unavailable")
        };
        assert!(reason.contains("did not answer"));
        assert_eq!(fake.canceled.lock().unwrap().len(), 1);
    }

    /// A bus where polkit keys a cancellation by the caller's bus name: a
    /// check blocks until a cancel arrives from the same name.
    struct FakeBus {
        connections: Mutex<u32>,
        canceled_by: Mutex<Vec<(String, String)>>,
        started: Mutex<Vec<(String, String)>>,
        gate: Mutex<Vec<String>>,
        changed: std::sync::Condvar,
    }

    struct FakeWire {
        bus: Arc<FakeBus>,
        name: String,
    }

    impl Wire for FakeWire {
        fn check(&self, _i: bool, _m: &str, id: &str) -> Result<CheckReply, AuthorityError> {
            let key = format!("{}/{id}", self.name);
            self.bus
                .started
                .lock()
                .unwrap()
                .push((self.name.clone(), id.to_string()));
            let mut gate = self.bus.gate.lock().unwrap();
            while !gate.contains(&key) {
                gate = self.bus.changed.wait(gate).unwrap();
            }
            Ok(reply(false, true))
        }
        fn cancel(&self, id: &str) {
            self.bus
                .canceled_by
                .lock()
                .unwrap()
                .push((self.name.clone(), id.to_string()));
            self.bus
                .gate
                .lock()
                .unwrap()
                .push(format!("{}/{id}", self.name));
            self.bus.changed.notify_all();
        }
    }

    fn fake_bus() -> (Arc<FakeBus>, BusAuthority) {
        let bus = Arc::new(FakeBus {
            connections: Mutex::new(0),
            canceled_by: Mutex::default(),
            started: Mutex::default(),
            gate: Mutex::default(),
            changed: std::sync::Condvar::new(),
        });
        let b = Arc::clone(&bus);
        let authority = BusAuthority::new(Box::new(move || {
            let mut n = b.connections.lock().unwrap();
            *n += 1;
            Ok(Arc::new(FakeWire {
                bus: Arc::clone(&b),
                name: format!(":1.{n}"),
            }) as Arc<dyn Wire>)
        }));
        (bus, authority)
    }

    #[test]
    fn a_timed_out_prompt_is_canceled_from_the_connection_that_asked() {
        let (bus, authority) = fake_bus();
        let a = PolkitAuthenticator::new(Arc::new(authority), Duration::from_millis(100));
        // The check hangs until the cancel from the same bus name releases
        // it; the authenticator fails with a timeout either way.
        assert!(a.authenticate("x").unwrap_err().contains("timed out"));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            *bus.connections.lock().unwrap(),
            1,
            "one connection for check and cancel"
        );
        let started = bus.started.lock().unwrap().clone();
        let canceled = bus.canceled_by.lock().unwrap().clone();
        assert_eq!(started, canceled, "same caller name and cancellation id");
        // The released check leaves the gate empty of waiters.
        assert_eq!(bus.gate.lock().unwrap().len(), 1);
    }

    #[test]
    fn bus_errors_become_errors_not_unlocks() {
        let fake = Fake::answering(Err(AuthorityError::Other("boom".into())));
        assert!(auth(&fake).authenticate("x").is_err());
        let fake = Fake::answering(Err(AuthorityError::NoAction("x".into())));
        assert!(auth(&fake)
            .authenticate("x")
            .unwrap_err()
            .contains(POLICY_PATH));
    }

    #[test]
    fn an_unanswered_prompt_is_canceled_and_fails() {
        let fake = Arc::new(Fake {
            answers: Mutex::new(vec![Ok(reply(true, false))]),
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
