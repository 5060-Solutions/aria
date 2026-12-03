//! Caller verification, as the Aria PBX reports it on an inbound INVITE.
//!
//! For a call that arrived from a carrier the PBX adds exactly one header:
//!
//! ```text
//! X-Aria-Caller-Verification: <passed|failed|none>[; attest=<A|B|C>][; source=<aria|carrier>]
//! ```
//!
//! `attest` goes only with `passed` and may be absent; parameters this app does
//! not know are ignored. No header means an internal call, which shows nothing.
//!
//! Nothing here verifies a signature, and the app reads no `Identity`,
//! `P-Attestation-Indicator` or `verstat`: the PBX strips caller-supplied
//! copies and says what it concluded. That is why the header is only believed
//! from the account's own registrar, over TLS. From any other hop it is read
//! as absent, so a spoofed copy can show nothing at all.

/// The header the PBX sets.
pub const HEADER: &str = "X-Aria-Caller-Verification";

/// What the PBX concluded about the caller's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    Passed,
    Failed,
    /// Checked, nothing to vouch for (and, until the PBX has a STI-PA trust
    /// list, every result). Shown as no badge.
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

/// What to show for an INVITE: the header's content when it came from a
/// trusted source, otherwise nothing.
pub fn assessed(header: Option<&str>, trusted: bool) -> Option<CallerVerification> {
    if !trusted {
        return None;
    }
    header.and_then(parse)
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
        assert_eq!(assessed(Some("passed; attest=A"), false), None);
        assert_eq!(
            assessed(Some("passed; attest=A"), true).map(|v| v.result),
            Some(Verification::Passed)
        );
    }

    #[test]
    fn no_header_gets_no_assessment() {
        // An internal call carries nothing; it must show nothing.
        assert_eq!(assessed(None, true), None);
        assert_eq!(assessed(None, false), None);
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
