//! What "require encryption" means at each point where a call's media is set
//! up or changed. The rules are pure so the fail-closed behavior is tested
//! without sockets; the call paths only ask these questions and act on them.
//!
//! `Sdes` is best-effort: an offer carries a key, and a peer that answers in
//! the clear still gets a call. `Required` never lets a call's media go
//! unencrypted, so every answer that would is refused or ended.

use super::account::SrtpMode;

/// Whether this account must never carry unencrypted media.
pub fn requires_encryption(mode: SrtpMode) -> bool {
    mode == SrtpMode::Required
}

/// Why a required account refuses an offer or answer that has no usable
/// SDES key, or `None` when the account does not require encryption or the
/// SDP is acceptable.
///
/// `savp_with_key` is true when the SDP's audio media is `RTP/SAVP` and
/// carries an `a=crypto` line this side can use. Both are needed: a SAVP
/// profile without a key cannot be decrypted, and a key on an `RTP/AVP` line
/// is not media the peer will encrypt.
pub fn refuse_unencrypted(mode: SrtpMode, savp_with_key: bool) -> Option<&'static str> {
    if requires_encryption(mode) && !savp_with_key {
        Some("This account requires encryption, and the far end did not offer or answer with it")
    } else {
        None
    }
}

/// The reason an outbound call is ended when its 2xx answer has no usable
/// key, or `None` when the call may carry media.
pub fn end_outbound_unencrypted(
    mode: SrtpMode,
    local_key_made: bool,
    remote_answer_has_key: bool,
) -> Option<&'static str> {
    if requires_encryption(mode) && !(local_key_made && remote_answer_has_key) {
        Some("Call ended: this account requires encryption, and the far end answered without it")
    } else {
        None
    }
}

/// Whether early media (media from a 180 or 183 that carries SDP) may play on
/// an outbound call. A required account never plays early media in the clear;
/// it rings on local ringback instead.
pub fn early_media_allowed(mode: SrtpMode, local_key_made: bool, remote_has_key: bool) -> bool {
    end_outbound_unencrypted(mode, local_key_made, remote_has_key).is_none()
}

/// Whether a re-INVITE that would change a call's media may go ahead. A
/// required account refuses one that drops encryption, which includes one
/// offering plain RTP on a call that was never encrypted.
pub fn allow_media_change(mode: SrtpMode, offer_savp_with_key: bool) -> bool {
    refuse_unencrypted(mode, offer_savp_with_key).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_required_accounts_refuse_plain_media() {
        assert_eq!(refuse_unencrypted(SrtpMode::Disabled, false), None);
        assert_eq!(refuse_unencrypted(SrtpMode::Sdes, false), None);
        assert!(refuse_unencrypted(SrtpMode::Required, false).is_some());
    }

    #[test]
    fn a_required_account_accepts_savp_with_a_key() {
        assert_eq!(refuse_unencrypted(SrtpMode::Required, true), None);
    }

    #[test]
    fn an_outbound_answer_without_a_key_ends_a_required_call() {
        assert!(end_outbound_unencrypted(SrtpMode::Required, true, false).is_some());
        assert!(end_outbound_unencrypted(SrtpMode::Required, false, true).is_some());
        assert_eq!(
            end_outbound_unencrypted(SrtpMode::Required, true, true),
            None
        );
        assert_eq!(end_outbound_unencrypted(SrtpMode::Sdes, true, false), None);
    }

    #[test]
    fn a_reinvite_dropping_encryption_is_refused_only_when_required() {
        assert!(!allow_media_change(SrtpMode::Required, false));
        assert!(allow_media_change(SrtpMode::Required, true));
        assert!(allow_media_change(SrtpMode::Sdes, false));
    }

    #[test]
    fn a_required_account_plays_early_media_only_when_both_sides_have_keys() {
        assert!(!early_media_allowed(SrtpMode::Required, true, false));
        assert!(!early_media_allowed(SrtpMode::Required, false, true));
        assert!(early_media_allowed(SrtpMode::Required, true, true));
        assert!(early_media_allowed(SrtpMode::Sdes, true, false));
        assert!(early_media_allowed(SrtpMode::Disabled, false, false));
    }

    #[test]
    fn sdes_stays_best_effort() {
        // A stored "sdes" account must keep working with peers that answer in
        // the clear: the policy never refuses for it.
        assert!(!requires_encryption(SrtpMode::Sdes));
    }
}
