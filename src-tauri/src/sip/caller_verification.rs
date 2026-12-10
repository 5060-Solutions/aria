//! Caller verification on an inbound INVITE, from the Aria PBX or a carrier.
//!
//! For a call that arrived from a carrier the Aria PBX adds exactly one header:
//!
//! ```text
//! X-Aria-Caller-Verification: <passed|failed|none>[; attest=<A|B|C>][; source=<aria|carrier>]
//! ```
//!
//! `attest` goes only with `passed` and may be absent; parameters this app does
//! not know are ignored.
//!
//! Other servers pass on the carrier's STIR/SHAKEN result the standard way, as
//! a `verstat` parameter (3GPP TS 24.229) on P-Asserted-Identity or From:
//! `TN-Validation-Passed`, `TN-Validation-Failed` or `No-TN-Validation`. That
//! is read when the Aria header is not there; when both are, the Aria header
//! wins. A `verstat` pass carries no attestation letter.
//!
//! Neither header nor `verstat` means an internal call, which shows nothing.
//!
//! Nothing here verifies a signature, and the app reads no `Identity` or
//! `P-Attestation-Indicator`: a PASSPorT cannot be checked here, so the server
//! is left to verify it and say what it concluded. That is why both results
//! are only believed from the account's own registrar, over TLS. From any
//! other hop they are read as absent, so a spoofed copy can show nothing.

/// The header the PBX sets.
pub const HEADER: &str = "X-Aria-Caller-Verification";

/// What the PBX or carrier concluded about the caller's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    Passed,
    Failed,
    /// An outside call with nothing to vouch for its number: not signed, or
    /// not checked. Shown as "Unverified caller".
    None,
}

impl Verification {
    /// The value carried to the frontend on the call event.
    pub fn as_str(self) -> &'static str {
        match self {
            Verification::Passed => "passed",
            Verification::Failed => "failed",
            Verification::None => "none",
        }
    }
}

/// A parsed header: the result, and the attestation letter that goes with a
/// pass when the PBX gave one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallerVerification {
    pub result: Verification,
    pub attest: Option<char>,
}

/// Whether an INVITE's header may be believed: the signalling is TLS, and it
/// came from one of the addresses the account currently resolves for its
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

/// Parse a header value. `None` for a value that is not one of the three
/// results; a result nobody defined is no evidence, never a badge.
pub fn parse(value: &str) -> Option<CallerVerification> {
    let mut parts = value.split(';').map(str::trim);
    let result = match parts.next()?.to_ascii_lowercase().as_str() {
        "passed" => Verification::Passed,
        "failed" => Verification::Failed,
        "none" => Verification::None,
        _ => return None,
    };
    let mut attest = None;
    for param in parts {
        let Some((name, v)) = param.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("attest") {
            attest = letter(v.trim().trim_matches('"'));
        }
    }
    // An attestation only means something with a pass.
    let attest = if result == Verification::Passed {
        attest
    } else {
        None
    };
    Some(CallerVerification { result, attest })
}

fn letter(value: &str) -> Option<char> {
    let c = value.chars().next()?.to_ascii_uppercase();
    (value.chars().count() == 1 && matches!(c, 'A' | 'B' | 'C')).then_some(c)
}

/// The carrier's result in a `verstat` parameter of one header value, as a
/// URI parameter or (as some carriers send it) a header parameter. `None` when
/// there is none, or its value is not one of the three 3GPP results.
pub fn verstat(value: &str) -> Option<Verification> {
    // Parameters only: each `;`-separated piece after the first, so a user
    // part such as `sip:verstat=x@host` is never one.
    value.split(';').skip(1).find_map(|param| {
        let (name, v) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("verstat") {
            return None;
        }
        let v = v
            .split(|c: char| matches!(c, '>' | ',' | '?') || c.is_whitespace())
            .next()
            .unwrap_or("")
            .trim_matches('"');
        if v.eq_ignore_ascii_case("TN-Validation-Passed") {
            Some(Verification::Passed)
        } else if v.eq_ignore_ascii_case("TN-Validation-Failed") {
            Some(Verification::Failed)
        } else if v.eq_ignore_ascii_case("No-TN-Validation") {
            Some(Verification::None)
        } else {
            None
        }
    })
}

/// The carrier's result for an INVITE: `verstat` on a P-Asserted-Identity
/// (any of them; a tel and a sip identity may both be asserted), else on From.
pub fn carrier_result(pai: &[String], from: Option<&str>) -> Option<CallerVerification> {
    pai.iter()
        .flat_map(|v| v.split(','))
        .find_map(verstat)
        .or_else(|| from.and_then(verstat))
        .map(|result| CallerVerification {
            result,
            attest: None,
        })
}

/// What to show for an INVITE from a trusted source: the Aria header's
/// content, else the carrier's `verstat`. From any other source, nothing.
pub fn assessed(
    header: Option<&str>,
    pai: &[String],
    from: Option<&str>,
    trusted: bool,
) -> Option<CallerVerification> {
    if !trusted {
        return None;
    }
    header.and_then(parse).or_else(|| carrier_result(pai, from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn addr(ip: &str) -> SocketAddr {
        format!("{ip}:5061").parse().unwrap()
    }

    #[test]
    fn reads_each_result() {
        assert_eq!(parse("passed").unwrap().result, Verification::Passed);
        assert_eq!(parse("failed").unwrap().result, Verification::Failed);
        assert_eq!(parse("none").unwrap().result, Verification::None);
        assert_eq!(parse(" Passed ").unwrap().result, Verification::Passed);
    }

    #[test]
    fn reads_the_attestation_of_a_pass() {
        let got = parse("passed; attest=A; source=carrier").unwrap();
        assert_eq!(got.result, Verification::Passed);
        assert_eq!(got.attest, Some('A'));
        assert_eq!(parse("passed;attest=c").unwrap().attest, Some('C'));
    }

    #[test]
    fn a_pass_may_have_no_attestation() {
        assert_eq!(parse("passed; source=aria").unwrap().attest, None);
        assert_eq!(parse("passed").unwrap().attest, None);
    }

    #[test]
    fn an_attestation_without_a_pass_is_dropped() {
        assert_eq!(parse("failed; attest=A").unwrap().attest, None);
        assert_eq!(parse("none; attest=B").unwrap().attest, None);
    }

    #[test]
    fn unknown_parameters_and_bad_letters_are_ignored() {
        let got = parse("passed; attest=A; future=yes; flag").unwrap();
        assert_eq!(got.attest, Some('A'));
        assert_eq!(parse("passed; attest=Z").unwrap().attest, None);
        assert_eq!(parse("passed; attest=AB").unwrap().attest, None);
    }

    #[test]
    fn an_unknown_result_is_no_evidence() {
        assert_eq!(parse("maybe"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("; attest=A"), None);
    }

    #[test]
    fn the_header_is_believed_only_from_a_trusted_source() {
        assert_eq!(assessed(Some("passed; attest=A"), &[], None, false), None);
        assert_eq!(
            assessed(Some("passed; attest=A"), &[], None, true).map(|v| v.result),
            Some(Verification::Passed)
        );
    }

    #[test]
    fn no_header_gets_no_assessment() {
        // An internal call carries nothing; it must show nothing.
        let from = Some("<sip:200@pbx.example>;tag=a");
        assert_eq!(assessed(None, &[], from, true), None);
        assert_eq!(assessed(None, &[], None, false), None);
    }

    fn pai(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn reads_each_verstat_value_case_insensitively() {
        assert_eq!(
            verstat("<sip:+13035550100@carrier.example;user=phone;verstat=TN-Validation-Passed>"),
            Some(Verification::Passed)
        );
        assert_eq!(
            verstat("<tel:+13035550100;verstat=TN-Validation-Failed>"),
            Some(Verification::Failed)
        );
        assert_eq!(
            verstat("<tel:+13035550100;verstat=No-TN-Validation>"),
            Some(Verification::None)
        );
        assert_eq!(
            verstat("<tel:+13035550100;VERSTAT=tn-validation-passed>"),
            Some(Verification::Passed)
        );
        assert_eq!(
            verstat("\"Ann\" <sip:+13035550100@c.example>;tag=x;verstat=TN-Validation-Passed"),
            Some(Verification::Passed),
            "a carrier that puts it after the URI is read too"
        );
    }

    #[test]
    fn no_or_an_unknown_verstat_is_no_evidence() {
        assert_eq!(verstat("<sip:+13035550100@c.example>;tag=x"), None);
        assert_eq!(verstat("<tel:+13035550100;verstat=Maybe>"), None);
        assert_eq!(verstat("<tel:+13035550100;verstat=>"), None);
        // Only a parameter named verstat, not a user part or a longer name.
        assert_eq!(
            verstat("<sip:verstat=TN-Validation-Passed@c.example>"),
            None
        );
        assert_eq!(verstat("<tel:+1303;xverstat=TN-Validation-Passed>"), None);
    }

    #[test]
    fn verstat_is_read_from_the_asserted_identity_first() {
        let got = carrier_result(
            &pai(&["<tel:+13035550100;verstat=TN-Validation-Failed>"]),
            Some("<sip:+13035550100@c.example;verstat=TN-Validation-Passed>;tag=a"),
        )
        .unwrap();
        assert_eq!(got.result, Verification::Failed);
    }

    #[test]
    fn verstat_falls_back_to_from() {
        let from = Some("<sip:+13035550100@c.example;verstat=TN-Validation-Passed>;tag=a");
        assert_eq!(
            carrier_result(&[], from).map(|v| v.result),
            Some(Verification::Passed)
        );
        // A PAI without verstat does not hide the one on From.
        assert_eq!(
            carrier_result(&pai(&["<sip:+13035550100@c.example>"]), from).map(|v| v.result),
            Some(Verification::Passed)
        );
    }

    #[test]
    fn verstat_on_any_asserted_identity_counts() {
        let got = carrier_result(
            &pai(&[
                "<sip:+13035550100@c.example;user=phone>",
                "<tel:+13035550100;verstat=No-TN-Validation>",
            ]),
            None,
        );
        assert_eq!(got.map(|v| v.result), Some(Verification::None));
    }

    #[test]
    fn a_carrier_pass_has_no_attestation() {
        let got =
            carrier_result(&pai(&["<tel:+1303;verstat=TN-Validation-Passed>"]), None).unwrap();
        assert_eq!(got.attest, None);
    }

    #[test]
    fn no_verstat_anywhere_is_no_result() {
        assert_eq!(
            carrier_result(&[], Some("<sip:200@pbx.example>;tag=a")),
            None
        );
        assert_eq!(carrier_result(&[], None), None);
    }

    #[test]
    fn verstat_is_believed_only_from_a_trusted_source() {
        let p = pai(&["<tel:+1303;verstat=TN-Validation-Passed>"]);
        assert_eq!(assessed(None, &p, None, false), None);
        assert_eq!(
            assessed(None, &p, None, true).map(|v| v.result),
            Some(Verification::Passed)
        );
        let from = Some("<sip:+1303@c.example;verstat=TN-Validation-Failed>;tag=a");
        assert_eq!(assessed(None, &[], from, false), None);
        assert_eq!(
            assessed(None, &[], from, true).map(|v| v.result),
            Some(Verification::Failed)
        );
    }

    #[test]
    fn the_aria_header_wins_over_verstat() {
        let p = pai(&["<tel:+1303;verstat=TN-Validation-Failed>"]);
        let got = assessed(Some("passed; attest=A"), &p, None, true).unwrap();
        assert_eq!(got.result, Verification::Passed);
        assert_eq!(got.attest, Some('A'));
        let got = assessed(
            Some("none"),
            &pai(&["<tel:+1303;verstat=TN-Validation-Passed>"]),
            None,
            true,
        )
        .unwrap();
        assert_eq!(got.result, Verification::None);
    }

    #[test]
    fn an_unreadable_aria_header_leaves_verstat_to_decide() {
        let p = pai(&["<tel:+1303;verstat=TN-Validation-Passed>"]);
        assert_eq!(
            assessed(Some("maybe"), &p, None, true).map(|v| v.result),
            Some(Verification::Passed)
        );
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
        assert_eq!(Verification::Passed.as_str(), "passed");
        assert_eq!(Verification::Failed.as_str(), "failed");
        assert_eq!(Verification::None.as_str(), "none");
    }
}
