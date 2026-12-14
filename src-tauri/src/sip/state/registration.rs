//! Registration State Machine
//!
//! This module implements a formal finite state machine for SIP registration.
//!
//! NOTE: The RegistrationFSM is actively used. RegistrationEvent and
//! RegistrationTransitionResult are part of the formal FSM interface and
//! kept for completeness, though the current integration uses simpler methods.
//!
//! # State Diagram
//!
//! ```text
//!                         ┌──────────────────┐
//!                         │   Unregistered   │
//!                         └────────┬─────────┘
//!                                  │ register()
//!                                  ▼
//!                         ┌──────────────────┐
//!                    ┌───▶│   Registering    │◀───┐
//!                    │    └────────┬─────────┘    │
//!                    │             │              │
//!           re-register           │              │ 401/407 challenge
//!           (timer)               │              │ (retry with auth)
//!                    │             ▼              │
//!                    │    ┌──────────────────┐    │
//!                    └────│   Registered     │────┘
//!                         └────────┬─────────┘
//!                                  │
//!              unregister() /      │      / timeout / 4xx error
//!              network error       │
//!                                  ▼
//!         ┌──────────────────┐    │    ┌──────────────────┐
//!         │   Unregistered   │◀───┴───▶│      Error       │
//!         └──────────────────┘         └──────────────────┘
//! ```

use std::net::SocketAddr;
use std::time::Instant;

use super::super::account::AccountConfig;

/// Events that can trigger registration state transitions
#[derive(Debug)]
#[allow(dead_code, clippy::large_enum_variant)]
pub enum RegistrationEvent {
    /// Start registration process
    Register { account: AccountConfig },
    /// Received 401/407 challenge
    AuthChallenge { status: u16, challenge: String },
    /// Registration succeeded (200 OK)
    Success { public_addr: Option<SocketAddr> },
    /// Registration failed with error
    Failure { status: u16, reason: String },
    /// Registration timed out
    Timeout,
    /// Network error occurred
    NetworkError { reason: String },
    /// Unregister requested
    Unregister,
    /// Re-registration timer fired
    ReRegister,
}

/// Result of a state transition
#[derive(Debug)]
#[allow(dead_code)]
pub enum RegistrationTransitionResult {
    /// Transition was successful
    Ok,
    /// Transition requires sending a message
    SendRegister { auth_header: Option<String> },
    /// Transition requires sending unregister
    SendUnregister,
    /// Transition was invalid from the current state
    InvalidTransition {
        from: &'static str,
        event: &'static str,
    },
}

/// Simple serializable registration state for UI events
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RegistrationStatus {
    Unregistered,
    Registering,
    Registered,
    Reconnecting,
    Error,
}

/// Registration state with associated data
#[derive(Debug, Clone, PartialEq)]
pub enum RegistrationState {
    /// Not registered
    Unregistered,
    /// Registration in progress
    Registering {
        /// Number of auth attempts (for loop prevention)
        auth_attempts: u32,
    },
    /// Successfully registered
    Registered {
        /// When registration succeeded
        registered_at: Instant,
        /// Public address discovered via Via received/rport
        public_addr: Option<SocketAddr>,
    },
    /// Transport lost, auto-reconnecting
    Reconnecting {
        /// When reconnection started
        since: Instant,
        /// Current attempt number (for backoff)
        attempt: u32,
    },
    /// Registration failed
    Error {
        /// Error message
        reason: String,
    },
}

impl RegistrationState {
    /// Get a string representation of the state
    pub fn name(&self) -> &'static str {
        match self {
            Self::Unregistered => "unregistered",
            Self::Registering { .. } => "registering",
            Self::Registered { .. } => "registered",
            Self::Reconnecting { .. } => "reconnecting",
            Self::Error { .. } => "error",
        }
    }

    /// Check if registered
    #[allow(dead_code)]
    pub fn is_registered(&self) -> bool {
        matches!(self, Self::Registered { .. })
    }

    /// Get the serializable status for UI events
    pub fn status(&self) -> RegistrationStatus {
        match self {
            Self::Unregistered => RegistrationStatus::Unregistered,
            Self::Registering { .. } => RegistrationStatus::Registering,
            Self::Registered { .. } => RegistrationStatus::Registered,
            Self::Reconnecting { .. } => RegistrationStatus::Reconnecting,
            Self::Error { .. } => RegistrationStatus::Error,
        }
    }

    /// Get the error reason if in error state
    pub fn error_reason(&self) -> Option<&str> {
        match self {
            Self::Error { reason } => Some(reason),
            _ => None,
        }
    }
}

/// The Registration Finite State Machine
///
/// Manages the SIP registration lifecycle with well-defined state transitions.
pub struct RegistrationFSM {
    /// Current state
    state: RegistrationState,
    /// Account configuration
    account: Option<AccountConfig>,
    /// Call-ID for registration dialog
    call_id: String,
    /// From tag for registration dialog
    from_tag: String,
    /// Current CSeq
    cseq: u32,
    /// Server address
    server_addr: Option<SocketAddr>,
    /// Local address (for Contact header)
    local_addr: Option<SocketAddr>,
    /// `stale=true` challenges answered in the current registration attempt;
    /// they do not count as auth attempts. See `auth::MAX_STALE_AUTH_RETRIES`.
    stale_retries: u32,
}

impl RegistrationFSM {
    /// Create a new registration FSM
    pub fn new() -> Self {
        Self {
            state: RegistrationState::Unregistered,
            account: None,
            call_id: crate::sip::builder::generate_call_id(),
            from_tag: crate::sip::builder::generate_tag(),
            cseq: 0,
            server_addr: None,
            local_addr: None,
            stale_retries: 0,
        }
    }

    /// Get the current state
    pub fn state(&self) -> &RegistrationState {
        &self.state
    }

    /// Get the state name
    pub fn state_name(&self) -> &'static str {
        self.state.name()
    }

    /// Check if registered
    #[allow(dead_code)]
    pub fn is_registered(&self) -> bool {
        self.state.is_registered()
    }

    /// Get the serializable status for UI events
    pub fn status(&self) -> RegistrationStatus {
        self.state.status()
    }

    /// Get the error reason if in error state
    pub fn error_reason(&self) -> Option<&str> {
        self.state.error_reason()
    }

    /// Get the account configuration
    #[allow(dead_code)]
    pub fn account(&self) -> Option<&AccountConfig> {
        self.account.as_ref()
    }

    /// Get the server address
    #[allow(dead_code)]
    pub fn server_addr(&self) -> Option<SocketAddr> {
        self.server_addr
    }

    /// Get the local address
    #[allow(dead_code)]
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    /// Get the public address (discovered via Via)
    #[allow(dead_code)]
    pub fn public_addr(&self) -> Option<SocketAddr> {
        match &self.state {
            RegistrationState::Registered { public_addr, .. } => *public_addr,
            _ => None,
        }
    }

    /// Get the Call-ID for the registration dialog
    pub fn call_id(&self) -> &str {
        &self.call_id
    }

    /// Get the From tag
    pub fn local_tag(&self) -> &str {
        &self.from_tag
    }

    /// Get and increment CSeq
    pub fn next_cseq(&mut self) -> u32 {
        self.cseq += 1;
        self.cseq
    }

    /// Get current CSeq without incrementing
    pub fn current_cseq(&self) -> u32 {
        self.cseq
    }

    /// Get current auth attempts count
    pub fn auth_attempts(&self) -> u32 {
        match &self.state {
            RegistrationState::Registering { auth_attempts } => *auth_attempts,
            _ => 0,
        }
    }

    /// Check if currently in registering state
    pub fn is_registering(&self) -> bool {
        matches!(&self.state, RegistrationState::Registering { .. })
    }

    /// When the current registration was confirmed, if it is one.
    pub fn registered_at(&self) -> Option<Instant> {
        match &self.state {
            RegistrationState::Registered { registered_at, .. } => Some(*registered_at),
            _ => None,
        }
    }

    /// Increment auth attempts counter
    /// Stop using the account's realm override for this session.
    ///
    /// Called when the server rejects it and accepts its own announced realm
    /// instead, so re-registrations use what worked. Not persisted: the saved
    /// setting is the user's, and a restart tries it again.
    pub fn forget_realm_override(&mut self) {
        if let Some(account) = self.account.as_mut() {
            account.auth_realm = None;
        }
    }

    pub fn increment_auth_attempts(&mut self) {
        if let RegistrationState::Registering { auth_attempts } = &mut self.state {
            *auth_attempts += 1;
            log::info!("Incremented auth_attempts to {}", *auth_attempts);
        } else {
            log::warn!(
                "Cannot increment auth_attempts - not in Registering state: {:?}",
                self.state.name()
            );
        }
    }

    /// Set the server address
    pub fn set_server_addr(&mut self, addr: SocketAddr) {
        self.server_addr = Some(addr);
    }

    /// Set the local address
    pub fn set_local_addr(&mut self, addr: SocketAddr) {
        self.local_addr = Some(addr);
    }

    /// Transition to reconnecting state (transport lost)
    pub fn transport_lost(&mut self) {
        match &self.state {
            RegistrationState::Registered { .. } | RegistrationState::Registering { .. } => {
                self.state = RegistrationState::Reconnecting {
                    since: Instant::now(),
                    attempt: 0,
                };
            }
            _ => {
                log::warn!(
                    "transport_lost called in unexpected state: {}",
                    self.state.name()
                );
            }
        }
    }

    /// Try a failed registration again: Error → Reconnecting, so the
    /// reconnect loop takes the account through the whole path from DNS.
    pub fn retry_after_error(&mut self) {
        match &self.state {
            RegistrationState::Error { .. } => {
                self.state = RegistrationState::Reconnecting {
                    since: Instant::now(),
                    attempt: 0,
                };
            }
            _ => {
                log::warn!(
                    "retry_after_error called in unexpected state: {}",
                    self.state.name()
                );
            }
        }
    }

    /// Increment reconnection attempt counter
    pub fn reconnect_attempt(&mut self) {
        if let RegistrationState::Reconnecting { attempt, .. } = &mut self.state {
            *attempt += 1;
        }
    }

    /// Get the current reconnection attempt number
    #[allow(dead_code)]
    pub fn reconnect_attempt_count(&self) -> u32 {
        match &self.state {
            RegistrationState::Reconnecting { attempt, .. } => *attempt,
            _ => 0,
        }
    }

    /// Start registration
    pub fn start_registration(&mut self, account: AccountConfig) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Unregistered
            | RegistrationState::Error { .. }
            | RegistrationState::Reconnecting { .. } => {
                self.account = Some(account);
                self.cseq += 1;
                self.state = RegistrationState::Registering { auth_attempts: 0 };
                self.stale_retries = 0;
                RegistrationTransitionResult::SendRegister { auth_header: None }
            }
            RegistrationState::Registering { .. } | RegistrationState::Registered { .. } => {
                RegistrationTransitionResult::InvalidTransition {
                    from: self.state.name(),
                    event: "register",
                }
            }
        }
    }

    /// Process an authentication challenge
    #[allow(dead_code)]
    pub fn auth_challenged(
        &mut self,
        _status: u16,
        challenge: &str,
    ) -> RegistrationTransitionResult {
        // A stale nonce is not a failed attempt (RFC 7616 §3.3).
        let stale_retry = self.take_stale_retry(challenge);
        match &self.state {
            RegistrationState::Registering { auth_attempts } => {
                if !stale_retry && *auth_attempts >= 2 {
                    // Too many auth attempts - likely wrong credentials
                    self.state = RegistrationState::Error {
                        reason: "Authentication failed after multiple attempts".to_string(),
                    };
                    return RegistrationTransitionResult::Ok;
                }

                let account = match &self.account {
                    Some(a) => a,
                    None => {
                        self.state = RegistrationState::Error {
                            reason: "No account configured".to_string(),
                        };
                        return RegistrationTransitionResult::Ok;
                    }
                };

                let registrar = account.registrar.as_deref().unwrap_or(&account.domain);
                let uri = format!("sip:{}", registrar);

                let auth = crate::sip::auth::DigestAuth::from_challenge_with_realm(
                    challenge,
                    account.effective_auth_username(),
                    &account.password,
                    &uri,
                    "REGISTER",
                    account.auth_realm.as_deref(),
                );

                match auth {
                    Some(a) => {
                        self.cseq += 1;
                        self.state = RegistrationState::Registering {
                            auth_attempts: if stale_retry {
                                *auth_attempts
                            } else {
                                auth_attempts + 1
                            },
                        };
                        RegistrationTransitionResult::SendRegister {
                            auth_header: Some(a.to_header()),
                        }
                    }
                    None => {
                        self.state = RegistrationState::Error {
                            reason: "Failed to parse auth challenge".to_string(),
                        };
                        RegistrationTransitionResult::Ok
                    }
                }
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "auth_challenge",
            },
        }
    }

    /// Registration succeeded
    pub fn registration_success(
        &mut self,
        public_addr: Option<SocketAddr>,
    ) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Registering { .. } => {
                self.state = RegistrationState::Registered {
                    registered_at: Instant::now(),
                    public_addr,
                };
                RegistrationTransitionResult::Ok
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "success",
            },
        }
    }

    /// Registration failed
    pub fn registration_failed(
        &mut self,
        _status: u16,
        reason: &str,
    ) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Registering { .. } => {
                self.state = RegistrationState::Error {
                    reason: reason.to_string(),
                };
                RegistrationTransitionResult::Ok
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "failure",
            },
        }
    }

    /// Registration timed out
    pub fn registration_timeout(&mut self) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Registering { .. } => {
                self.state = RegistrationState::Error {
                    reason: "Registration timed out".to_string(),
                };
                RegistrationTransitionResult::Ok
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "timeout",
            },
        }
    }

    /// Start unregistration
    #[allow(dead_code)]
    pub fn start_unregistration(&mut self) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Registered { .. } | RegistrationState::Registering { .. } => {
                self.cseq += 1;
                // We'll transition to Unregistered after sending
                RegistrationTransitionResult::SendUnregister
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "unregister",
            },
        }
    }

    /// Complete unregistration
    #[allow(dead_code)]
    pub fn unregistration_complete(&mut self) {
        self.state = RegistrationState::Unregistered;
        self.account = None;
        self.server_addr = None;
        self.local_addr = None;
    }

    /// Re-registration (called by timer)
    #[allow(dead_code)]
    pub fn re_register(&mut self) -> RegistrationTransitionResult {
        match &self.state {
            RegistrationState::Registered { .. } => {
                self.cseq += 1;
                // Stay registered but send a refresh
                RegistrationTransitionResult::SendRegister { auth_header: None }
            }
            _ => RegistrationTransitionResult::InvalidTransition {
                from: self.state.name(),
                event: "re_register",
            },
        }
    }

    /// Whether a challenge answering an authenticated REGISTER may be retried
    /// as a stale nonce rather than counted as a failed attempt; takes one of
    /// the bounded stale retries when it may.
    pub fn take_stale_retry(&mut self, challenge: &str) -> bool {
        if self.auth_attempts() == 0
            || !crate::sip::auth::is_stale(challenge)
            || self.stale_retries >= crate::sip::auth::MAX_STALE_AUTH_RETRIES
        {
            return false;
        }
        self.stale_retries += 1;
        true
    }

    /// Transition from Registered → Registering for re-registration.
    ///
    /// The re-register timer sends a REGISTER without auth; the server replies
    /// with 401.  The 401 handler only processes challenges when in the
    /// `Registering` state, so we must transition *before* sending the refresh
    /// REGISTER so the subsequent 401 is handled correctly.
    pub fn begin_re_registration(&mut self) {
        if matches!(&self.state, RegistrationState::Registered { .. }) {
            self.state = RegistrationState::Registering { auth_attempts: 0 };
            self.stale_retries = 0;
        }
    }

    /// Network error occurred
    #[allow(dead_code)]
    pub fn network_error(&mut self, reason: &str) {
        self.state = RegistrationState::Error {
            reason: reason.to_string(),
        };
    }
}

impl Default for RegistrationFSM {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sip::account::SrtpMode;
    use crate::sip::transport::TransportType;

    fn test_account() -> AccountConfig {
        AccountConfig {
            id: "test-account-id".to_string(),
            username: "testuser".to_string(),
            password: "testpass".to_string(),
            domain: "example.com".to_string(),
            display_name: "Test User".to_string(),
            auth_username: None,
            auth_realm: None,
            tls_server_name: None,
            transport: TransportType::Udp,
            port: 5060,
            registrar: None,
            outbound_proxy: None,
            enabled: true,
            auto_record: false,
            recording_tone: false,
            recording_tone_repeat_secs: 0,
            // The secure default, matching what a real account gets: these
            // tests exercise registration, not certificate handling.
            tls_insecure: false,
            srtp_mode: SrtpMode::Disabled,
            codecs: vec![],
        }
    }

    #[test]
    fn test_registration_happy_path() {
        let mut fsm = RegistrationFSM::new();
        assert_eq!(fsm.state_name(), "unregistered");

        // Start registration
        let result = fsm.start_registration(test_account());
        assert!(matches!(
            result,
            RegistrationTransitionResult::SendRegister { auth_header: None }
        ));
        assert_eq!(fsm.state_name(), "registering");

        // Registration succeeds
        let result = fsm.registration_success(None);
        assert!(matches!(result, RegistrationTransitionResult::Ok));
        assert_eq!(fsm.state_name(), "registered");
        assert!(fsm.is_registered());
    }

    #[test]
    fn test_registration_with_auth() {
        let mut fsm = RegistrationFSM::new();

        fsm.start_registration(test_account());
        assert_eq!(fsm.state_name(), "registering");

        // Receive 401 challenge
        let result = fsm.auth_challenged(
            401,
            "Digest realm=\"example.com\", nonce=\"abc123\", algorithm=MD5",
        );
        assert!(matches!(
            result,
            RegistrationTransitionResult::SendRegister {
                auth_header: Some(_)
            }
        ));
        assert_eq!(fsm.state_name(), "registering");

        // Registration succeeds
        fsm.registration_success(None);
        assert_eq!(fsm.state_name(), "registered");
    }

    #[test]
    fn test_registration_auth_loop_prevention() {
        let mut fsm = RegistrationFSM::new();

        fsm.start_registration(test_account());

        // Multiple auth challenges should eventually fail
        fsm.auth_challenged(401, "Digest realm=\"example.com\", nonce=\"1\"");
        fsm.auth_challenged(401, "Digest realm=\"example.com\", nonce=\"2\"");
        let result = fsm.auth_challenged(401, "Digest realm=\"example.com\", nonce=\"3\"");

        assert!(matches!(result, RegistrationTransitionResult::Ok));
        assert_eq!(fsm.state_name(), "error");
    }

    /// Stale challenges (RFC 7616 §3.3) are retried without using up an auth
    /// attempt, at most `MAX_STALE_AUTH_RETRIES` times; a plain challenge
    /// after them still ends in an error.
    #[test]
    fn test_registration_stale_challenges_are_bounded_retries() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());

        let fresh = "Digest realm=\"example.com\", nonce=\"1\", opaque=\"o\"";
        let stale = |n: u32| {
            format!("Digest realm=\"example.com\", nonce=\"s{n}\", opaque=\"o\", stale=true")
        };
        fsm.auth_challenged(401, fresh);
        assert_eq!(fsm.auth_attempts(), 1);
        for n in 0..crate::sip::auth::MAX_STALE_AUTH_RETRIES {
            let result = fsm.auth_challenged(401, &stale(n));
            assert!(
                matches!(&result, RegistrationTransitionResult::SendRegister { auth_header: Some(h) } if h.contains("opaque=\"o\"")),
                "stale retry {n}: {result:?}"
            );
            assert_eq!(fsm.auth_attempts(), 1, "a stale nonce is not an attempt");
        }
        // Out of stale retries: this one counts as an attempt.
        fsm.auth_challenged(401, &stale(9));
        assert_eq!(fsm.auth_attempts(), 2);
        fsm.auth_challenged(401, &stale(10));
        assert_eq!(fsm.state_name(), "error");
    }

    #[test]
    fn test_registration_timeout() {
        let mut fsm = RegistrationFSM::new();

        fsm.start_registration(test_account());
        assert_eq!(fsm.state_name(), "registering");

        fsm.registration_timeout();
        assert_eq!(fsm.state_name(), "error");
    }

    #[test]
    fn test_unregistration() {
        let mut fsm = RegistrationFSM::new();

        fsm.start_registration(test_account());
        fsm.registration_success(None);
        assert!(fsm.is_registered());

        let result = fsm.start_unregistration();
        assert!(matches!(
            result,
            RegistrationTransitionResult::SendUnregister
        ));

        fsm.unregistration_complete();
        assert_eq!(fsm.state_name(), "unregistered");
        assert!(!fsm.is_registered());
    }

    #[test]
    fn test_re_registration() {
        let mut fsm = RegistrationFSM::new();

        fsm.start_registration(test_account());
        fsm.registration_success(None);

        // Re-register while registered
        let result = fsm.re_register();
        assert!(matches!(
            result,
            RegistrationTransitionResult::SendRegister { auth_header: None }
        ));
        // Should stay registered
        assert_eq!(fsm.state_name(), "registered");
    }

    #[test]
    fn test_invalid_transitions() {
        let mut fsm = RegistrationFSM::new();

        // Can't auth challenge when unregistered
        let result = fsm.auth_challenged(401, "Digest realm=\"example.com\"");
        assert!(matches!(
            result,
            RegistrationTransitionResult::InvalidTransition { .. }
        ));

        // Can't succeed when unregistered
        let result = fsm.registration_success(None);
        assert!(matches!(
            result,
            RegistrationTransitionResult::InvalidTransition { .. }
        ));
    }

    #[test]
    fn test_transport_lost_from_registered() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());
        fsm.registration_success(None);
        assert_eq!(fsm.state_name(), "registered");

        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "reconnecting");
        assert_eq!(fsm.status(), RegistrationStatus::Reconnecting);
        assert_eq!(fsm.reconnect_attempt_count(), 0);
    }

    #[test]
    fn test_transport_lost_from_registering() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());
        assert_eq!(fsm.state_name(), "registering");

        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "reconnecting");
    }

    #[test]
    fn test_reconnect_attempt_counter() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());
        fsm.registration_success(None);
        fsm.transport_lost();

        assert_eq!(fsm.reconnect_attempt_count(), 0);
        fsm.reconnect_attempt();
        assert_eq!(fsm.reconnect_attempt_count(), 1);
        fsm.reconnect_attempt();
        assert_eq!(fsm.reconnect_attempt_count(), 2);
    }

    #[test]
    fn test_start_registration_from_reconnecting() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());
        fsm.registration_success(None);
        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "reconnecting");

        // Should be able to re-register from reconnecting
        let result = fsm.start_registration(test_account());
        assert!(matches!(
            result,
            RegistrationTransitionResult::SendRegister { auth_header: None }
        ));
        assert_eq!(fsm.state_name(), "registering");
    }

    #[test]
    fn test_transport_lost_noop_when_unregistered() {
        let mut fsm = RegistrationFSM::new();
        assert_eq!(fsm.state_name(), "unregistered");

        // Should not change state
        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "unregistered");
    }

    #[test]
    fn test_transport_lost_noop_when_error() {
        let mut fsm = RegistrationFSM::new();
        fsm.start_registration(test_account());
        fsm.registration_timeout();
        assert_eq!(fsm.state_name(), "error");

        // Should not change state
        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "error");
    }

    #[test]
    fn test_reconnecting_to_registered_full_cycle() {
        let mut fsm = RegistrationFSM::new();

        // Initial registration
        fsm.start_registration(test_account());
        fsm.registration_success(None);
        assert_eq!(fsm.state_name(), "registered");

        // Transport dies
        fsm.transport_lost();
        assert_eq!(fsm.state_name(), "reconnecting");

        // Reconnect loop starts registration
        fsm.start_registration(test_account());
        assert_eq!(fsm.state_name(), "registering");

        // Registration succeeds again
        fsm.registration_success(None);
        assert_eq!(fsm.state_name(), "registered");
    }

    #[test]
    fn test_reconnecting_serializes_correctly() {
        assert_eq!(
            serde_json::to_string(&RegistrationStatus::Reconnecting).unwrap(),
            "\"reconnecting\""
        );
    }
}
