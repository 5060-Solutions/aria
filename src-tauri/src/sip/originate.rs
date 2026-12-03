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

/// The digits of a number or of a URI's user part, for comparing spellings:
/// `+1 (303) 555-0100`, `sip:+13035550100@pbx` and `tel:+13035550100` all
/// give `13035550100`. A leading North American `1` is dropped from an
/// eleven-digit number so `3035550100` matches it too.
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
    let d: String = user.chars().filter(char::is_ascii_digit).collect();
    match d.strip_prefix('1') {
        Some(rest) if d.len() == 11 => rest.to_string(),
        _ => d,
    }
}

impl Originate {
    /// Decide a REFER on this call. Only the first one whose target is the
    /// marked destination is followed.
    pub fn judge_refer(&mut self, refer_to: &str) -> ReferVerdict {
        let want = digits(&self.to);
        if self.followed || want.is_empty() || digits(refer_to) != want {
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

    #[test]
    fn the_matching_refer_is_followed_once() {
        let mut m = parse(&format!("{ID};to=13035550100")).unwrap();
        assert_eq!(
            m.judge_refer("sip:+13035550100@pbx.example.com"),
            ReferVerdict::Follow
        );
        assert_eq!(
            m.judge_refer("sip:+13035550100@pbx.example.com"),
            ReferVerdict::Refuse,
            "a second REFER is not part of the originate"
        );
    }

    #[test]
    fn another_target_is_refused_and_does_not_use_up_the_mark() {
        let mut m = parse(&format!("{ID};to=1002")).unwrap();
        assert_eq!(m.judge_refer("sip:900@pbx"), ReferVerdict::Refuse);
        assert_eq!(m.judge_refer("sip:alice@pbx"), ReferVerdict::Refuse);
        assert_eq!(m.judge_refer("sip:1002@pbx"), ReferVerdict::Follow);
    }
}
