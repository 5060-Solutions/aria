//! Moving a call between the user's devices (Aria PBX `X-Aria-Move`).
//!
//! The app asks the PBX to move a call here and is told a `move_id`; the PBX
//! then INVITEs this app with `X-Aria-Move: <move_id>`. Only an INVITE whose
//! id this app is waiting for is answered without ringing; any other carrying
//! the header rings normally, so a stranger cannot make the phone pick up.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

pub const HEADER: &str = "X-Aria-Move";
/// How long a requested move waits for its INVITE. The frontend gives up
/// after 30 s counted from when this was registered, so this is longer: its
/// window always ends first, and it revokes the id (`callmove_forget`).
pub const PENDING_TTL: Duration = Duration::from_secs(35);
/// How long an INVITE carrying `X-Aria-Move` waits for the 202 of a move
/// request still in flight: the PBX may send the INVITE before the API's
/// answer reaches this app.
pub const REQUEST_GRACE: Duration = Duration::from_secs(2);
/// A move request the frontend never reported finished (a reload mid-request)
/// stops counting as in flight after this long, so it cannot hold every later
/// move INVITE for the grace period.
pub const REQUEST_TTL: Duration = Duration::from_secs(20);

/// Moves this app started and is waiting for, per account: an id registered
/// for one account never answers an INVITE arriving on another.
#[derive(Default)]
pub struct PendingMoves {
    waiting: Mutex<HashMap<(String, String), Instant>>,
    /// When each move request still unanswered was posted.
    in_flight: Mutex<Vec<Instant>>,
    changed: Notify,
}

/// What an incoming INVITE's `X-Aria-Move` header means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveInvite {
    /// No (usable) header: an ordinary call.
    None,
    /// A move this app asked for: answer at once, no ring.
    AutoAnswer(String),
    /// A move someone else asked for: ring, labelled as a move.
    Ring(String),
}

/// A move id is a UUID; anything else is not trusted as one.
fn clean(id: &str) -> Option<String> {
    let id = id.trim();
    (!id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| id.to_ascii_lowercase())
}

impl PendingMoves {
    /// Remember a move for `account_id`; false for an id that is not a plausible one.
    pub fn register(&self, account_id: &str, move_id: &str, now: Instant) -> bool {
        let Some(id) = clean(move_id) else {
            return false;
        };
        let mut w = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
        w.retain(|_, at| now.duration_since(*at) < PENDING_TTL);
        w.insert((account_id.to_string(), id), now);
        drop(w);
        self.changed.notify_waiters();
        true
    }

    /// Revoke a registered move (it failed, timed out or was abandoned): a
    /// late INVITE for it then rings instead of being answered. True when it
    /// was still registered.
    pub fn forget(&self, account_id: &str, move_id: &str) -> bool {
        let Some(id) = clean(move_id) else {
            return false;
        };
        self.waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(account_id.to_string(), id))
            .is_some()
    }

    /// A move request is about to be posted.
    pub fn request_started(&self, now: Instant) {
        self.in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(now);
    }

    /// A move request was answered (or failed): release any held INVITE.
    pub fn request_finished(&self) {
        let mut f = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        if !f.is_empty() {
            f.remove(0);
        }
        drop(f);
        self.changed.notify_waiters();
    }

    /// Whether a move request posted less than [`REQUEST_TTL`] ago is unanswered.
    fn requesting(&self, now: Instant) -> bool {
        let mut f = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        f.retain(|at| now.duration_since(*at) < REQUEST_TTL);
        !f.is_empty()
    }

    fn holds(&self, account_id: &str, id: &str) -> bool {
        self.waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(&(account_id.to_string(), id.to_string()))
    }

    /// [`classify`](Self::classify), but an INVITE with a move header whose id
    /// is not known yet is held for up to [`REQUEST_GRACE`] while this app has
    /// a move request in flight, since the 202 that names the id may be behind it.
    pub async fn classify_waiting(
        &self,
        account_id: &str,
        header: Option<&str>,
        grace: Duration,
    ) -> MoveInvite {
        if let Some(id) = header.and_then(clean) {
            let deadline = tokio::time::Instant::now() + grace;
            loop {
                let notified = self.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.holds(account_id, &id) || !self.requesting(Instant::now()) {
                    break;
                }
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    break;
                }
            }
        }
        self.classify(account_id, header, Instant::now())
    }

    /// Classify an INVITE's header for `account_id`. A pending id is used up:
    /// the PBX sends one INVITE per move, and a retried id must ring.
    pub fn classify(&self, account_id: &str, header: Option<&str>, now: Instant) -> MoveInvite {
        let Some(id) = header.and_then(clean) else {
            return MoveInvite::None;
        };
        let mut w = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
        match w.remove(&(account_id.to_string(), id.clone())) {
            Some(at) if now.duration_since(at) < PENDING_TTL => MoveInvite::AutoAnswer(id),
            _ => MoveInvite::Ring(id),
        }
    }
}

/// The app's one set of pending moves.
pub fn pending() -> &'static PendingMoves {
    static P: OnceLock<PendingMoves> = OnceLock::new();
    P.get_or_init(PendingMoves::default)
}

/// The header a pull names its call with: `INVITE sip:*11@<domain>` carrying
/// `X-Aria-Pull: <call id>` asks the PBX to hand that call to this device.
pub const PULL_HEADER: &str = "X-Aria-Pull";
/// The PBX's service code for a pull.
pub const PULL_TARGET: &str = "*11";
/// The header the PBX puts on the BYE that releases a device whose call moved.
pub const ENDED_HEADER: &str = "X-Aria-Ended";
/// The `reason` of the ended event for a call that moved to another device.
pub const MOVED_REASON: &str = "moved";
/// The `reason` of the ended event for a call moved or pulled here that the
/// PBX ended because no audio arrived from this device in time: the call
/// stayed on the device it came from.
pub const NO_MEDIA_REASON: &str = "no_media";

/// A call id to pull, as the PBX's API gives it: 1 to 128 characters of
/// `[A-Za-z0-9_.:-]`. Nothing else goes into the header, so no CR, LF or
/// separator can reach the INVITE.
pub fn checked_pull_id(id: &str) -> Result<&str, String> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'));
    if ok {
        Ok(id)
    } else {
        Err("Not a call id that can be pulled".to_string())
    }
}

/// The value of header `name` in a request's header section (case-insensitive
/// name, trimmed value), stopping at the blank line before the body.
fn header_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.split("\r\n")
        .skip(1)
        .take_while(|l| !l.is_empty())
        .find_map(|line| {
            let (n, v) = line.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim())
        })
}

/// Why a BYE ended the call, when the PBX said: `X-Aria-Ended: moved` means
/// the call went on to another of the person's devices; `no_media` means a
/// call moved or pulled here never got audio from this device, so it stayed
/// on the device it came from. Any other value is ignored.
pub fn bye_reason(text: &str) -> Option<&'static str> {
    let value = header_value(text, ENDED_HEADER)?;
    [MOVED_REASON, NO_MEDIA_REASON]
        .into_iter()
        .find(|r| value.eq_ignore_ascii_case(r))
}

/// The header the PBX puts on the INVITE that rings a call back to the
/// person's devices after a move failed and the device it was on is gone:
/// `X-Aria-Returning: move`. It rings like any incoming call, from the far
/// party; the app only says the call is coming back. An emergency call is
/// rung again every 30 s until answered, so the same caller can arrive more
/// than once, each time as a new call.
pub const RETURNING_HEADER: &str = "X-Aria-Returning";
/// The one value of [`RETURNING_HEADER`] this app knows.
pub const RETURNING_MOVE: &str = "move";

/// Whether an INVITE is a call the PBX is bringing back after a failed move.
/// Believed only from the registrar over TLS (`trusted`), like the PBX's other
/// marks: from anyone else the header is nothing. Header name and value are
/// matched case-insensitively; parameters after `;` are ignored.
pub fn is_returning(text: &str, trusted: bool) -> bool {
    trusted
        && header_value(text, RETURNING_HEADER).is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case(RETURNING_MOVE)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite_with(extra: &str) -> String {
        format!(
            "INVITE sip:100@pbx SIP/2.0\r\nCall-ID: r-1@pbx\r\n{extra}Content-Length: 0\r\n\r\n"
        )
    }

    #[test]
    fn a_returning_invite_is_recognized() {
        assert!(is_returning(
            &invite_with("X-Aria-Returning: move\r\n"),
            true
        ));
    }

    #[test]
    fn an_invite_without_the_returning_header_is_ordinary() {
        assert!(!is_returning(&invite_with(""), true));
    }

    #[test]
    fn the_returning_header_is_matched_case_insensitively() {
        assert!(is_returning(
            &invite_with("x-aria-returning: MOVE\r\n"),
            true
        ));
        assert!(is_returning(
            &invite_with("X-ARIA-RETURNING:Move;x=1\r\n"),
            true
        ));
    }

    #[test]
    fn another_returning_value_is_ignored() {
        assert!(!is_returning(
            &invite_with("X-Aria-Returning: transfer\r\n"),
            true
        ));
        assert!(!is_returning(&invite_with("X-Aria-Returning:\r\n"), true));
    }

    #[test]
    fn the_returning_header_from_an_untrusted_source_is_ignored() {
        assert!(!is_returning(
            &invite_with("X-Aria-Returning: move\r\n"),
            false
        ));
    }

    #[test]
    fn the_returning_header_in_a_body_is_not_read() {
        let text =
            "INVITE sip:100@pbx SIP/2.0\r\nCall-ID: r-2@pbx\r\n\r\nX-Aria-Returning: move\r\n";
        assert!(!is_returning(text, true));
    }

    const ID: &str = "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";
    const A: &str = "acct-a";

    #[test]
    fn a_move_this_app_started_is_auto_answered() {
        let p = PendingMoves::default();
        let t = Instant::now();
        assert!(p.register(A, ID, t));
        assert_eq!(
            p.classify(A, Some(ID), t + Duration::from_secs(2)),
            MoveInvite::AutoAnswer(ID.into())
        );
    }

    #[test]
    fn a_move_someone_else_started_rings() {
        let p = PendingMoves::default();
        assert_eq!(
            p.classify(A, Some(ID), Instant::now()),
            MoveInvite::Ring(ID.into())
        );
    }

    #[test]
    fn a_different_id_does_not_match() {
        let p = PendingMoves::default();
        let t = Instant::now();
        p.register(A, ID, t);
        assert!(matches!(
            p.classify(A, Some("other-id"), t),
            MoveInvite::Ring(_)
        ));
    }

    #[test]
    fn a_move_expires_after_thirty_seconds() {
        let p = PendingMoves::default();
        let t = Instant::now();
        p.register(A, ID, t);
        assert_eq!(
            p.classify(A, Some(ID), t + PENDING_TTL),
            MoveInvite::Ring(ID.into())
        );
    }

    #[test]
    fn an_id_answers_once() {
        let p = PendingMoves::default();
        let t = Instant::now();
        p.register(A, ID, t);
        assert!(matches!(
            p.classify(A, Some(ID), t),
            MoveInvite::AutoAnswer(_)
        ));
        assert!(matches!(p.classify(A, Some(ID), t), MoveInvite::Ring(_)));
    }

    #[test]
    fn no_header_or_junk_is_an_ordinary_call() {
        let p = PendingMoves::default();
        assert_eq!(p.classify(A, None, Instant::now()), MoveInvite::None);
        assert_eq!(p.classify(A, Some("  "), Instant::now()), MoveInvite::None);
        assert_eq!(
            p.classify(A, Some("a b;c"), Instant::now()),
            MoveInvite::None
        );
        assert!(!p.register(A, "a b", Instant::now()));
    }

    #[tokio::test]
    async fn an_invite_ahead_of_the_202_waits_for_it() {
        let p = std::sync::Arc::new(PendingMoves::default());
        p.request_started(Instant::now());
        let q = p.clone();
        let late = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            q.register(A, ID, Instant::now());
            q.request_finished();
        });
        let got = p.classify_waiting(A, Some(ID), REQUEST_GRACE).await;
        late.await.unwrap();
        assert_eq!(got, MoveInvite::AutoAnswer(ID.into()));
    }

    #[tokio::test]
    async fn an_invite_with_no_request_in_flight_is_not_held() {
        let p = PendingMoves::default();
        let t = std::time::Instant::now();
        assert_eq!(
            p.classify_waiting(A, Some(ID), REQUEST_GRACE).await,
            MoveInvite::Ring(ID.into())
        );
        assert!(t.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn an_invite_waits_no_longer_than_the_grace_then_rings() {
        let p = PendingMoves::default();
        p.request_started(Instant::now());
        let t = std::time::Instant::now();
        assert_eq!(
            p.classify_waiting(A, Some(ID), Duration::from_millis(200))
                .await,
            MoveInvite::Ring(ID.into())
        );
        assert!(t.elapsed() >= Duration::from_millis(150));
    }

    #[tokio::test]
    async fn a_failed_request_releases_the_invite_to_ring() {
        let p = std::sync::Arc::new(PendingMoves::default());
        p.request_started(Instant::now());
        let q = p.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            q.request_finished();
        });
        assert_eq!(
            p.classify_waiting(A, Some(ID), REQUEST_GRACE).await,
            MoveInvite::Ring(ID.into())
        );
    }

    #[tokio::test]
    async fn an_ordinary_invite_is_never_held() {
        let p = PendingMoves::default();
        p.request_started(Instant::now());
        assert_eq!(
            p.classify_waiting(A, None, REQUEST_GRACE).await,
            MoveInvite::None
        );
    }

    #[test]
    fn a_move_registered_for_one_account_rings_on_another() {
        let p = PendingMoves::default();
        let t = Instant::now();
        p.register(A, ID, t);
        assert_eq!(
            p.classify("acct-b", Some(ID), t),
            MoveInvite::Ring(ID.into())
        );
        // Still waiting for its own account.
        assert_eq!(
            p.classify(A, Some(ID), t),
            MoveInvite::AutoAnswer(ID.into())
        );
    }

    #[tokio::test]
    async fn a_request_never_reported_finished_stops_holding_invites() {
        let p = PendingMoves::default();
        p.request_started(Instant::now() - REQUEST_TTL);
        let t = std::time::Instant::now();
        assert_eq!(
            p.classify_waiting(A, Some(ID), REQUEST_GRACE).await,
            MoveInvite::Ring(ID.into())
        );
        assert!(t.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn ids_compare_without_case_or_padding() {
        let p = PendingMoves::default();
        let t = Instant::now();
        p.register(A, &ID.to_uppercase(), t);
        assert!(matches!(
            p.classify(A, Some(&format!(" {ID} ")), t),
            MoveInvite::AutoAnswer(_)
        ));
    }

    #[test]
    fn a_forgotten_move_rings_instead_of_being_answered() {
        let p = PendingMoves::default();
        let now = Instant::now();
        assert!(p.register(A, ID, now));
        assert!(p.forget(A, ID));
        assert!(!p.forget(A, ID));
        assert_eq!(
            p.classify(A, Some(ID), now),
            MoveInvite::Ring(ID.to_string())
        );
        // Another account's id is not touched.
        assert!(p.register(A, ID, now));
        assert!(!p.forget("acct-b", ID));
        assert_eq!(
            p.classify(A, Some(ID), now),
            MoveInvite::AutoAnswer(ID.to_string())
        );
    }

    #[test]
    fn a_pull_id_is_checked() {
        assert_eq!(checked_pull_id(ID), Ok(ID));
        assert!(checked_pull_id("a_b.c:d-1").is_ok());
        assert!(checked_pull_id(&"a".repeat(128)).is_ok());
        for bad in [
            "",
            &"a".repeat(129),
            "abc\r\nX-Evil: 1",
            "abc\n",
            "abc def",
            "abc;tag=1",
            "abc<",
            "caf\u{e9}",
        ] {
            assert!(checked_pull_id(bad).is_err(), "{bad:?} was accepted");
        }
    }

    fn bye(extra: &str) -> String {
        format!("BYE sip:1001@10.0.0.2 SIP/2.0\r\nCall-ID: abc\r\n{extra}Content-Length: 0\r\n\r\n")
    }

    #[test]
    fn a_moved_bye_is_read_whatever_the_case_and_spacing() {
        assert_eq!(bye_reason(&bye("X-Aria-Ended: moved\r\n")), Some("moved"));
        assert_eq!(bye_reason(&bye("x-aria-ended:  MOVED \r\n")), Some("moved"));
        assert_eq!(bye_reason(&bye("X-Aria-Ended: hangup\r\n")), None);
        assert_eq!(
            bye_reason(&bye("X-Aria-Ended: no_media\r\n")),
            Some("no_media")
        );
        assert_eq!(
            bye_reason(&bye("x-aria-ended: NO_MEDIA\r\n")),
            Some("no_media")
        );
        assert_eq!(bye_reason(&bye("X-Aria-Ended: no_media_please\r\n")), None);
        assert_eq!(bye_reason(&bye("")), None);
        // Only the header section counts.
        let in_body = "BYE sip:a@b SIP/2.0\r\nContent-Length: 20\r\n\r\nX-Aria-Ended: moved\r\n";
        assert_eq!(bye_reason(in_body), None);
    }
}
