//! Caller trust from STIR/SHAKEN evidence on an inbound INVITE: the `attest`
//! claim of the `Identity` PASSporT, a `P-Attestation-Indicator` letter, and
//! the `verstat` a carrier put on the asserted or From identity.
//!
//! Nothing here verifies a signature. The softphone holds no carrier
//! certificates, so the PBX (or the carrier that reaches it) is the party
//! that did. That is why the evidence is only believed from the account's
//! own registrar, over TLS. Anything else is read as no evidence at all:
//! a spoofed copy can then do no more than downgrade the badge.

use base64::Engine;

/// What the evidence says about the caller, for the badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Attestation A, or a carrier verification that passed on top of it.
    Verified,
    /// Attestation B or C, or a passed verification without an attestation.
    Partial,
    /// No usable evidence, a failed verification, or evidence we do not trust.
    Unverified,
}

impl Trust {
    /// The value carried to the frontend on the call event.
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::Verified => "verified",
            Trust::Partial => "partial",
            Trust::Unverified => "unverified",
        }
    }
}

/// The assessed trust of one INVITE, and the attestation letter behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallerTrust {
    pub trust: Trust,
    pub attestation: Option<char>,
}

/// The raw header values an assessment reads. Each is the header's value as
/// received, `None` when the INVITE does not carry it.
#[derive(Debug, Default, Clone, Copy)]
pub struct Evidence<'a> {
    pub identity: Option<&'a str>,
    pub p_attestation_indicator: Option<&'a str>,
    pub asserted_identity: Option<&'a str>,
    pub from: Option<&'a str>,
}

/// Whether an INVITE's evidence may be believed: the signalling is TLS, and
/// it came from one of the addresses the account currently resolves for its
/// registrar and SRV targets (`registrar_addrs`). Behind an SRV cluster that
/// is every node the account can reach, not one server address. Any other hop
/// can be spoofed by whoever sits on it, so its headers are not evidence.
pub fn trusted_source(
    tls: bool,
    remote: std::net::SocketAddr,
    registrar_addrs: &[std::net::SocketAddr],
) -> bool {
    tls && registrar_addrs.iter().any(|r| r.ip() == remote.ip())
}

/// The attestation letter from a SHAKEN `Identity` header: the `attest` claim
/// of its PASSporT (the JWT before any `;` parameters). `None` when the
/// header is not a JWT with that claim.
pub fn identity_attestation(identity: &str) -> Option<char> {
    let jwt = identity.split(';').next()?.trim();
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    letter(claims.get("attest")?.as_str()?)
}

/// The letter from a `P-Attestation-Indicator` value (`A`, `B` or `C`).
pub fn indicator_attestation(value: &str) -> Option<char> {
    letter(value.trim())
}

fn letter(value: &str) -> Option<char> {
    let c = value.chars().next()?.to_ascii_uppercase();
    (value.len() == 1 && matches!(c, 'A' | 'B' | 'C')).then_some(c)
}

/// The `verstat` parameter of a `From` or `P-Asserted-Identity` value
/// (`;verstat=TN-Validation-Passed`), without its quotes.
pub fn verstat(value: &str) -> Option<&str> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find(";verstat=")? + ";verstat=".len();
    let rest = value[start..].trim_start_matches('"');
    let end = rest
        .find(|c: char| matches!(c, ';' | '>' | ',' | '"') || c.is_whitespace())
        .unwrap_or(rest.len());
    let token = &rest[..end];
    (!token.is_empty()).then_some(token)
}

/// Whether an INVITE carries any evidence at all: a SHAKEN `Identity`, a
/// `P-Attestation-Indicator`, or a `verstat` on either identity header.
pub fn has_evidence(evidence: &Evidence<'_>) -> bool {
    evidence.identity.is_some()
        || evidence.p_attestation_indicator.is_some()
        || evidence.asserted_identity.and_then(verstat).is_some()
        || evidence.from.and_then(verstat).is_some()
}

/// The trust to show for an INVITE, or `None` when there is nothing to show:
/// no evidence at all, or evidence from a source that is not trusted. A call
/// with no attestation is not "unverified"; it simply has no badge.
pub fn assessed(evidence: &Evidence<'_>, trusted: bool) -> Option<CallerTrust> {
    (trusted && has_evidence(evidence)).then(|| assess(evidence, true))
}

/// Assess an INVITE's evidence. `trusted` is [`trusted_source`]: when false,
/// nothing in the evidence counts.
pub fn assess(evidence: &Evidence<'_>, trusted: bool) -> CallerTrust {
    if !trusted {
        return CallerTrust {
            trust: Trust::Unverified,
            attestation: None,
        };
    }
    let attestation = evidence
        .identity
        .and_then(identity_attestation)
        .or_else(|| {
            evidence
                .p_attestation_indicator
                .and_then(indicator_attestation)
        });
    let verification = evidence
        .asserted_identity
        .and_then(verstat)
        .or_else(|| evidence.from.and_then(verstat));
    let failed = verification.is_some_and(|v| v.eq_ignore_ascii_case("TN-Validation-Failed"));
    let passed = verification.is_some_and(|v| v.eq_ignore_ascii_case("TN-Validation-Passed"));

    let trust = match attestation {
        _ if failed => Trust::Unverified,
        Some('A') => Trust::Verified,
        Some(_) => Trust::Partial,
        None if passed => Trust::Partial,
        None => Trust::Unverified,
    };
    CallerTrust { trust, attestation }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    /// A PASSporT-shaped JWT with the given attestation. The signature is not
    /// checked by this module, so it is a placeholder.
    fn passport(attest: &str) -> String {
        let enc = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
        format!(
            "{}.{}.c2ln;info=<https://cert.example.test/cert.pem>;alg=ES256;ppt=\"shaken\"",
            enc(r#"{"alg":"ES256","typ":"passport","ppt":"shaken"}"#),
            enc(&format!(
                r#"{{"attest":"{attest}","dest":{{"tn":["+15550100"]}},"iat":1,"orig":{{"tn":"+15550199"}}}}"#
            )),
        )
    }

    fn addr(ip: &str) -> SocketAddr {
        format!("{ip}:5061").parse().unwrap()
    }

    #[test]
    fn reads_the_attest_claim_from_a_passport() {
        assert_eq!(identity_attestation(&passport("A")), Some('A'));
        assert_eq!(identity_attestation(&passport("c")), Some('C'));
        assert_eq!(identity_attestation(&passport("Z")), None);
    }

    #[test]
    fn a_header_that_is_not_a_passport_gives_no_attestation() {
        assert_eq!(identity_attestation("not-a-jwt"), None);
        assert_eq!(identity_attestation("a.b.c"), None);
        assert_eq!(identity_attestation(""), None);
    }

    #[test]
    fn reads_the_indicator_letter() {
        assert_eq!(indicator_attestation("B"), Some('B'));
        assert_eq!(indicator_attestation(" a "), Some('A'));
        assert_eq!(indicator_attestation("gateway"), None);
    }

    #[test]
    fn reads_verstat_from_an_asserted_identity_or_from() {
        let pai = "\"Ann\" <sip:+15550199@carrier.test>;party=calling;verstat=TN-Validation-Passed";
        assert_eq!(verstat(pai), Some("TN-Validation-Passed"));
        assert_eq!(
            verstat("<sip:+1@x>;verstat=\"TN-Validation-Failed\";tag=3"),
            Some("TN-Validation-Failed")
        );
        assert_eq!(verstat("<sip:+1@x>;tag=3"), None);
    }

    #[test]
    fn attestation_a_is_verified() {
        let id = passport("A");
        let ev = Evidence {
            identity: Some(&id),
            ..Default::default()
        };
        let got = assess(&ev, true);
        assert_eq!(got.trust, Trust::Verified);
        assert_eq!(got.attestation, Some('A'));
    }

    #[test]
    fn attestation_b_or_c_is_partial() {
        for attest in ["B", "C"] {
            let id = passport(attest);
            let ev = Evidence {
                identity: Some(&id),
                ..Default::default()
            };
            assert_eq!(assess(&ev, true).trust, Trust::Partial, "{attest}");
        }
    }

    #[test]
    fn a_failed_verification_overrides_attestation_a() {
        let id = passport("A");
        let pai = "<sip:+15550199@carrier.test>;verstat=TN-Validation-Failed";
        let ev = Evidence {
            identity: Some(&id),
            asserted_identity: Some(pai),
            ..Default::default()
        };
        assert_eq!(assess(&ev, true).trust, Trust::Unverified);
    }

    #[test]
    fn a_passed_verification_without_attestation_is_partial() {
        let from = "<sip:+15550199@carrier.test>;verstat=TN-Validation-Passed";
        let ev = Evidence {
            from: Some(from),
            ..Default::default()
        };
        assert_eq!(assess(&ev, true).trust, Trust::Partial);
    }

    #[test]
    fn no_evidence_is_unverified() {
        let got = assess(&Evidence::default(), true);
        assert_eq!(got.trust, Trust::Unverified);
        assert_eq!(got.attestation, None);
    }

    #[test]
    fn evidence_from_an_untrusted_source_is_ignored() {
        let id = passport("A");
        let ev = Evidence {
            identity: Some(&id),
            ..Default::default()
        };
        assert_eq!(assess(&ev, false).trust, Trust::Unverified);
        assert_eq!(assess(&ev, false).attestation, None);
    }

    #[test]
    fn only_tls_from_the_registrar_is_trusted() {
        let registrar = [addr("203.0.113.10")];
        assert!(trusted_source(true, addr("203.0.113.10"), &registrar));
        assert!(!trusted_source(false, addr("203.0.113.10"), &registrar));
        assert!(!trusted_source(true, addr("198.51.100.7"), &registrar));
        assert!(!trusted_source(true, addr("203.0.113.10"), &[]));
    }

    #[test]
    fn any_node_the_account_resolved_is_trusted_behind_an_srv_cluster() {
        // A cluster's SRV targets are each a node that can send the INVITE,
        // not only the one the account happened to pick as its server address.
        let resolved = [addr("203.0.113.10"), addr("203.0.113.11")];
        assert!(trusted_source(true, addr("203.0.113.11"), &resolved));
        assert!(!trusted_source(true, addr("198.51.100.7"), &resolved));
    }

    #[test]
    fn the_wire_strings_are_stable() {
        assert_eq!(Trust::Verified.as_str(), "verified");
        assert_eq!(Trust::Partial.as_str(), "partial");
        assert_eq!(Trust::Unverified.as_str(), "unverified");
    }

    #[test]
    fn an_invite_with_no_evidence_gets_no_assessment() {
        // Internal calls and UDP accounts carry no attestation at all. They
        // must show nothing, not an "unverified" badge.
        assert_eq!(assessed(&Evidence::default(), true), None);
        assert_eq!(assessed(&Evidence::default(), false), None);
    }

    #[test]
    fn evidence_from_an_untrusted_source_gets_no_assessment() {
        let id = passport("A");
        let ev = Evidence {
            identity: Some(&id),
            ..Default::default()
        };
        assert_eq!(assessed(&ev, false), None);
    }

    #[test]
    fn evidence_from_the_registrar_is_assessed() {
        let id = passport("A");
        let ev = Evidence {
            identity: Some(&id),
            ..Default::default()
        };
        assert_eq!(assessed(&ev, true).map(|t| t.trust), Some(Trust::Verified));
    }

    #[test]
    fn a_verstat_alone_counts_as_evidence() {
        let ev = Evidence {
            from: Some("<sip:+1@x>;verstat=TN-Validation-Failed"),
            ..Default::default()
        };
        assert_eq!(
            assessed(&ev, true).map(|t| t.trust),
            Some(Trust::Unverified)
        );
    }
}
