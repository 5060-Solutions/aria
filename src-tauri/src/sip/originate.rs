//! Placing a call from this device at the PBX's request (Aria PBX
//! `X-Aria-Originate`), the way click-to-call works.
//!
//! Another of the user's devices asks the PBX (`POST /me/calls`) to call a
//! number from this one. The PBX then rings only this device with
//!
//! ```text
//! X-Aria-Originate: <call_id>;to=<digits>
//! ```
//!
//! and, once it is answered, sends an in-dialog REFER to the destination and
//! then a BYE. This app answers such an INVITE at once and shows it as an
//! outgoing call, but only if the INVITE came from the account's registrar
//! over TLS (see `caller_verification::trusted_source`): the header makes the
//! phone pick up with no ring, so anyone else sending it gets an ordinary
//! incoming call. The REFER that follows is obeyed only when its target is the
//! number the header named, and only once; any other REFER on the call is
//! refused.

/// The header the PBX sets.
pub const HEADER: &str = "X-Aria-Originate";

/// What a marked INVITE asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Originate {
    /// The PBX's id for the call (a UUID).
    pub call_id: String,
    /// The destination as the header spelled it: digits, with `+`, `*` and
    /// `#` allowed. Shown to the person, compared by [`digits`].
    pub to: String,
    /// The one REFER the mark allows has been followed.
    followed: bool,
}

/// Whether a REFER on a marked call is to be followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferVerdict {
    Follow,
    Refuse,
}

/// The mark in a header value, or `None` when it is not a plausible one.
pub fn parse(value: &str) -> Option<Originate> {
    let mut parts = value.split(';').map(str::trim);
    let call_id = parts.next()?;
    if call_id.is_empty()
        || call_id.len() > 64
        || !call_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return None;
    }
    let to = parts.find_map(|p| {
        let (name, v) = p.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("to")
            .then(|| v.trim().trim_matches('"'))
    })?;
    let plausible = !to.is_empty()
        && to.len() <= 32
        && to
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | '#'))
        && to.chars().any(|c| c.is_ascii_digit());
    plausible.then(|| Originate {
        call_id: call_id.to_ascii_lowercase(),
        to: to.to_string(),
        followed: false,
    })
}

/// The mark to act on for an INVITE: its header's, when the INVITE came from
/// the registrar over TLS (`trusted`). From anyone else the header is nothing.
pub fn invite_mark(header: Option<&str>, trusted: bool) -> Option<Originate> {
    if !trusted {
        return None;
    }
    header.and_then(parse)
}

/// The dialable characters of a number or of a URI's user part, for comparing
/// spellings: `+1 (303) 555-0100`, `sip:+13035550100@pbx` and
/// `tel:+13035550100` all give `3035550100`. `*` and `#` are kept, so a feature
/// code is never mistaken for a different number. A leading North American
/// `1` is dropped from an eleven-digit number so `3035550100` matches it too.
pub fn digits(value: &str) -> String {
    let value = value.trim();
    let user = match value.split_once(':') {
        Some((scheme, rest))
            if matches!(scheme.to_ascii_lowercase().as_str(), "sip" | "sips" | "tel") =>
        {
            rest
        }
        _ => value,
    };
    // The user part: before the host, and before any parameters.
    let user = user.split('@').next().unwrap_or_default();
    let user = user.split(';').next().unwrap_or_default();
    let d: String = user
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '*' | '#'))
        .collect();
    match d.strip_prefix('1') {
        Some(rest) if d.len() == 11 && d.chars().all(|c| c.is_ascii_digit()) => rest.to_string(),
        _ => d,
    }
}

/// The host of a `sip:`/`sips:` URI, lower case and without port or
/// parameters; `None` for a `tel:` URI or one with no host.
pub fn uri_host(value: &str) -> Option<String> {
    let value = value.trim().trim_matches(['<', '>']);
    let (scheme, rest) = value.split_once(':')?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "sip" | "sips") {
        return None;
    }
    let (_, host) = rest.split_once('@')?;
    let host = host.split([';', '?']).next().unwrap_or_default();
    host_only(host)
}

/// A configured host (`pbx.example.com`, `pbx.example.com:5061`, `[::1]:5060`)
/// as a bare lower-case name.
pub fn host_only(value: &str) -> Option<String> {
    let value = value.trim();
    let host = match value.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => value.split(':').next().unwrap_or_default(),
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

impl Originate {
    /// Decide a REFER on this call. Only the first one whose target is the
    /// marked destination, at the account's own domain or registrar
    /// (`hosts`), is followed: the PBX dials through itself, so a REFER to
    /// another host is not the PBX's.
    pub fn judge_refer(&mut self, refer_to: &str, hosts: &[String]) -> ReferVerdict {
        let want = digits(&self.to);
        let host_ok = uri_host(refer_to).is_some_and(|h| hosts.contains(&h));
        if self.followed || want.is_empty() || digits(refer_to) != want || !host_ok {
            return ReferVerdict::Refuse;
        }
        self.followed = true;
        ReferVerdict::Follow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

    #[test]
    fn reads_the_call_id_and_destination() {
        let m = parse(&format!("{ID};to=13035550100")).unwrap();
        assert_eq!(m.call_id, ID);
        assert_eq!(m.to, "13035550100");
        assert_eq!(
            parse(&format!("{ID}; To=+13035550100")).unwrap().to,
            "+13035550100"
        );
        assert_eq!(parse(&format!("{ID};to=\"1002\";x=y")).unwrap().to, "1002");
    }

    #[test]
    fn an_implausible_header_is_no_mark() {
        for bad in [
            "",
            ";to=1002",
            ID,
            &format!("{ID};to="),
            &format!("{ID};to=abc"),
            &format!("{ID};to=+++"),
            &format!("{ID};to=1002@evil.test"),
            &format!("{ID};to={}", "1".repeat(40)),
            "not a uuid;to=1002",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_trusted_invite_carries_a_mark() {
        let h = format!("{ID};to=1002");
        assert!(invite_mark(Some(&h), true).is_some());
        assert_eq!(invite_mark(Some(&h), false), None);
        assert_eq!(invite_mark(None, true), None);
    }

    #[test]
    fn spellings_of_one_number_compare_equal() {
        let n = digits("+1 (303) 555-0100");
        assert_eq!(n, "3035550100");
        for s in [
            "sip:+13035550100@pbx.example.com",
            "<sip:3035550100@pbx>",
            "tel:+13035550100",
            "sips:+13035550100@pbx;user=phone",
            "13035550100",
        ] {
            assert_eq!(digits(s.trim_matches(['<', '>'])), n, "{s}");
        }
        assert_ne!(digits("sip:3035550101@pbx"), n);
        assert_eq!(digits("sip:alice@pbx"), "");
    }

    fn hosts() -> Vec<String> {
        vec!["pbx.example.com".into(), "sip.example.net".into()]
    }

    #[test]
    fn feature_codes_keep_their_star_and_hash() {
        assert_ne!(digits("*67"), digits("67"));
        assert_ne!(digits("sip:*72@pbx"), digits("sip:72@pbx"));
        assert_eq!(digits("sip:#21@pbx"), "#21");
        assert_eq!(digits("*98"), "*98");
        let mut m = parse(&format!("{ID};to=*67")).unwrap();
        assert_eq!(
            m.judge_refer("sip:67@pbx.example.com", &hosts()),
            ReferVerdict::Refuse
        );
        assert_eq!(
            m.judge_refer("sip:*67@pbx.example.com", &hosts()),
            ReferVerdict::Follow
        );
    }

    #[test]
    fn the_host_of_a_uri_is_read_without_port_or_parameters() {
        assert_eq!(
            uri_host("sip:1002@PBX.Example.com:5061;user=phone").as_deref(),
            Some("pbx.example.com")
        );
        assert_eq!(
            uri_host("<sips:1002@[2001:db8::1]:5061>").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(uri_host("tel:+13035550100"), None);
        assert_eq!(uri_host("sip:1002"), None);
        assert_eq!(
            host_only("pbx.example.com:5060").as_deref(),
            Some("pbx.example.com")
        );
        assert_eq!(host_only(""), None);
    }

    #[test]
    fn the_matching_refer_is_followed_once() {
        let mut m = parse(&format!("{ID};to=13035550100")).unwrap();
        assert_eq!(
            m.judge_refer("sip:+13035550100@pbx.example.com", &hosts()),
            ReferVerdict::Follow
        );
        assert_eq!(
            m.judge_refer("sip:+13035550100@pbx.example.com", &hosts()),
            ReferVerdict::Refuse,
            "a second REFER is not part of the originate"
        );
    }

    #[test]
    fn another_target_is_refused_and_does_not_use_up_the_mark() {
        let mut m = parse(&format!("{ID};to=1002")).unwrap();
        assert_eq!(
            m.judge_refer("sip:900@pbx.example.com", &hosts()),
            ReferVerdict::Refuse
        );
        assert_eq!(
            m.judge_refer("sip:alice@pbx.example.com", &hosts()),
            ReferVerdict::Refuse
        );
        assert_eq!(
            m.judge_refer("sip:1002@pbx.example.com", &hosts()),
            ReferVerdict::Follow
        );
    }

    #[test]
    fn a_refer_to_another_host_is_refused_and_does_not_use_up_the_mark() {
        let mut m = parse(&format!("{ID};to=1002")).unwrap();
        for target in [
            "sip:1002@evil.test",
            "sip:1002@pbx.example.com.evil.test",
            "tel:1002",
            "sip:1002",
        ] {
            assert_eq!(
                m.judge_refer(target, &hosts()),
                ReferVerdict::Refuse,
                "{target}"
            );
        }
        assert_eq!(
            m.judge_refer("sip:1002@SIP.example.net:5061", &hosts()),
            ReferVerdict::Follow
        );
    }
}
