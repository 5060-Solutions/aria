//! An incoming `REFER` (RFC 3515): the checks made before this app places the
//! call it asks for, kept pure so each can be tested.
//!
//! The Aria PBX sends REFER for click-to-call: the phone answers, then is
//! referred to the number to dial. The PBX handles transfers itself and does
//! not pass a far end's REFER through, so a REFER is acted on without asking,
//! but only one that belongs to the call it names and carries a plain target.

/// Why a `Refer-To` was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadTarget {
    Empty,
    /// Control characters, whitespace or angle brackets inside the URI.
    InvalidCharacters,
    /// Not `sip:`, `sips:` or `tel:`.
    Scheme,
    /// A scheme with nothing to call after it.
    NoAddress,
}

/// The URI to call from a `Refer-To` header value.
///
/// Accepts `<uri>`, `"Name" <uri>` and a bare `uri`. URI headers (`?...`) are
/// dropped: they would otherwise end up inside the new INVITE's request line,
/// and this app does not act on them (a `Replaces` there would need a header,
/// not a request-URI). Header parameters after the closing `>` are ignored.
pub fn target(value: &str) -> Result<String, BadTarget> {
    let value = value.trim();
    let uri = match (value.find('<'), value.rfind('>')) {
        (Some(open), Some(close)) if open < close => &value[open + 1..close],
        (None, None) => value.split(';').next().unwrap_or_default(),
        _ => return Err(BadTarget::InvalidCharacters),
    };
    let uri = uri.trim();
    if uri.is_empty() {
        return Err(BadTarget::Empty);
    }
    if uri
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"'))
    {
        return Err(BadTarget::InvalidCharacters);
    }
    let uri = uri.split('?').next().unwrap_or_default();
    let (scheme, rest) = uri.split_once(':').ok_or(BadTarget::Scheme)?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "sip" | "sips" | "tel") {
        return Err(BadTarget::Scheme);
    }
    let address = rest.split(';').next().unwrap_or_default();
    let address = address.rsplit('@').next().unwrap_or_default();
    if address.is_empty() || rest.starts_with('@') {
        return Err(BadTarget::NoAddress);
    }
    Ok(format!("{scheme}:{rest}"))
}

/// Whether a REFER whose From and To carry `from_tag` and `to_tag` was sent
/// in the dialog whose tags are `local` (this app's) and `remote` (the other
/// side's). The sender is the other side, so its From carries their tag and
/// its To ours.
pub fn in_dialog(from_tag: Option<&str>, to_tag: Option<&str>, local: &str, remote: &str) -> bool {
    !local.is_empty() && !remote.is_empty() && from_tag == Some(remote) && to_tag == Some(local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_to_call_target_is_accepted_as_sent() {
        assert_eq!(
            target("<sip:+15551234567@test.ariaroute.com>"),
            Ok("sip:+15551234567@test.ariaroute.com".to_string())
        );
        assert_eq!(
            target("sip:1002@pbx.example.com"),
            Ok("sip:1002@pbx.example.com".into())
        );
        assert_eq!(
            target("\"Desk\" <sips:1002@pbx.example.com>"),
            Ok("sips:1002@pbx.example.com".into())
        );
        assert_eq!(target("<tel:+15551234567>"), Ok("tel:+15551234567".into()));
        assert_eq!(
            target("<SIP:1002@pbx>;method=INVITE"),
            Ok("sip:1002@pbx".into())
        );
    }

    #[test]
    fn uri_headers_are_dropped_not_dialed() {
        assert_eq!(
            target("<sip:1002@pbx.example.com?Replaces=abc%3Bto-tag%3D1&Route=%3Csip:evil%3E>"),
            Ok("sip:1002@pbx.example.com".into())
        );
    }

    #[test]
    fn odd_characters_and_schemes_are_refused() {
        assert_eq!(
            target("<sip:1002@pbx\r\nX-Evil: 1>"),
            Err(BadTarget::InvalidCharacters)
        );
        assert_eq!(target("<sip:10 02@pbx>"), Err(BadTarget::InvalidCharacters));
        assert_eq!(target("<sip:a@b\u{0}>"), Err(BadTarget::InvalidCharacters));
        assert_eq!(target("<sip:<a>@b>"), Err(BadTarget::InvalidCharacters));
        assert_eq!(target("sip:1002@pbx>"), Err(BadTarget::InvalidCharacters));
        assert_eq!(target("<http://example.com/>"), Err(BadTarget::Scheme));
        assert_eq!(target("<1002>"), Err(BadTarget::Scheme));
        assert_eq!(target("<sip:>"), Err(BadTarget::NoAddress));
        assert_eq!(target("<sip:@pbx>"), Err(BadTarget::NoAddress));
        assert_eq!(target("<>"), Err(BadTarget::Empty));
        assert_eq!(target("   "), Err(BadTarget::Empty));
    }

    #[test]
    fn a_refer_must_carry_both_tags_of_its_dialog() {
        assert!(in_dialog(Some("theirs"), Some("mine"), "mine", "theirs"));
        assert!(
            !in_dialog(Some("mine"), Some("theirs"), "mine", "theirs"),
            "tags swapped"
        );
        assert!(
            !in_dialog(Some("theirs"), None, "mine", "theirs"),
            "no To tag"
        );
        assert!(!in_dialog(Some("other"), Some("mine"), "mine", "theirs"));
        assert!(!in_dialog(None, None, "", ""), "no dialog yet");
    }
}
