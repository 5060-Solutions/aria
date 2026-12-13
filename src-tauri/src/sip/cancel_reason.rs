//! Why a CANCEL stopped an incoming call, from its `Reason` header
//! (RFC 3326).
//!
//! The PBX forks a call to every device that should ring and CANCELs the
//! others once one answers. Without a reason every one of those devices filed
//! a missed call for a call that was answered. The PBX says why it cancels:
//!
//! - `Reason: SIP;cause=200;text="Call completed elsewhere"`: another device
//!   or leg answered. Not a missed call.
//! - `Reason: SIP;cause=480;text="Returning call round ended"`: one 30 s
//!   round of a call coming back (`X-Aria-Returning`) timed out; the PBX
//!   rings it again. Filed once, not once per round.
//!
//! No reason (the caller hung up, an ordinary timeout) is a missed call as
//! before. Only the cause number is read, never the text. Other PBXs send the
//! same `cause=200` for a call answered elsewhere.

/// The reasons a CANCEL carries that change what the app files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// `SIP;cause=200`: answered on another device or leg.
    AnsweredElsewhere,
    /// `SIP;cause=480`: a round of a returning call timed out.
    RoundEnded,
}

impl CancelReason {
    /// The code the "ended" event carries to the frontend.
    pub fn as_str(self) -> &'static str {
        match self {
            CancelReason::AnsweredElsewhere => "answered_elsewhere",
            CancelReason::RoundEnded => "round_ended",
        }
    }
}

/// The reason a CANCEL gives, if it is one the app acts on.
///
/// Every `Reason` header is read, and every comma-separated value in each.
/// The first value whose protocol is `SIP` (any case) decides; `Q.850` and
/// other protocols are ignored. Its `cause` parameter must be an integer;
/// quoted `text` is skipped over, commas and semicolons inside it included.
pub fn cancel_reason(text: &str) -> Option<CancelReason> {
    let cause = sip_cause(text)?;
    match cause {
        200 => Some(CancelReason::AnsweredElsewhere),
        480 => Some(CancelReason::RoundEnded),
        _ => None,
    }
}

/// The `cause` of the first `SIP` reason value in the message's headers.
fn sip_cause(text: &str) -> Option<u16> {
    reason_values(text).find_map(|value| {
        let mut parts = split_unquoted(value, ';').into_iter();
        let protocol = parts.next()?.trim();
        if !protocol.eq_ignore_ascii_case("SIP") {
            return None;
        }
        parts.find_map(|param| {
            let (name, v) = param.split_once('=')?;
            if !name.trim().eq_ignore_ascii_case("cause") {
                return None;
            }
            v.trim().parse::<u16>().ok()
        })
    })
}

/// Every value of every `Reason` header, in order, split at commas outside
/// quotes. Only the header section is read, never the body.
fn reason_values(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim().eq_ignore_ascii_case("Reason").then_some(value)
        })
        .flat_map(|value| split_unquoted(value, ','))
}

/// Split `s` at `sep`, except inside a quoted string (where `\` escapes the
/// next character).
fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            parts.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    parts.push(&s[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancel(headers: &str) -> String {
        format!(
            "CANCEL sip:100@10.0.0.2 SIP/2.0\r\nCall-ID: c-1@pbx\r\nCSeq: 1 CANCEL\r\n{headers}Content-Length: 0\r\n\r\n"
        )
    }

    #[test]
    fn call_completed_elsewhere_is_answered_elsewhere() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;cause=200;text=\"Call completed elsewhere\"\r\n"
            )),
            Some(CancelReason::AnsweredElsewhere)
        );
    }

    #[test]
    fn a_returning_round_that_ended_is_round_ended() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;cause=480;text=\"Returning call round ended\"\r\n"
            )),
            Some(CancelReason::RoundEnded)
        );
    }

    #[test]
    fn no_reason_is_nothing() {
        assert_eq!(cancel_reason(&cancel("")), None);
    }

    #[test]
    fn protocol_and_names_are_matched_in_any_case() {
        assert_eq!(
            cancel_reason(&cancel("reason: sip ; CAUSE = 200\r\n")),
            Some(CancelReason::AnsweredElsewhere)
        );
        assert_eq!(
            cancel_reason(&cancel("REASON:Sip;Cause=480\r\n")),
            Some(CancelReason::RoundEnded)
        );
    }

    #[test]
    fn only_the_cause_number_counts_never_the_text() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;cause=200;text=\"Busy everywhere\"\r\n"
            )),
            Some(CancelReason::AnsweredElsewhere)
        );
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;cause=487;text=\"Call completed elsewhere\"\r\n"
            )),
            None
        );
        assert_eq!(
            cancel_reason(&cancel("Reason: SIP;text=\"Call completed elsewhere\"\r\n")),
            None
        );
    }

    #[test]
    fn a_cause_that_is_not_an_integer_is_ignored() {
        assert_eq!(
            cancel_reason(&cancel("Reason: SIP;cause=two-hundred\r\n")),
            None
        );
        assert_eq!(cancel_reason(&cancel("Reason: SIP;cause=\r\n")), None);
        assert_eq!(cancel_reason(&cancel("Reason: SIP;cause=200x\r\n")), None);
    }

    #[test]
    fn q850_is_ignored_and_the_sip_value_is_preferred() {
        assert_eq!(cancel_reason(&cancel("Reason: Q.850;cause=16\r\n")), None);
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: Q.850;cause=16;text=\"Normal call clearing\"\r\nReason: SIP;cause=200\r\n"
            )),
            Some(CancelReason::AnsweredElsewhere)
        );
    }

    #[test]
    fn comma_separated_values_are_each_read() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: Q.850;cause=16;text=\"a, b\", SIP;cause=200;text=\"Call completed elsewhere\"\r\n"
            )),
            Some(CancelReason::AnsweredElsewhere)
        );
    }

    #[test]
    fn quoted_text_with_separators_does_not_confuse_the_params() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;text=\"x;cause=480, SIP;cause=480 \\\" more\";cause=200\r\n"
            )),
            Some(CancelReason::AnsweredElsewhere)
        );
    }

    #[test]
    fn the_first_sip_value_decides() {
        assert_eq!(
            cancel_reason(&cancel(
                "Reason: SIP;cause=480\r\nReason: SIP;cause=200\r\n"
            )),
            Some(CancelReason::RoundEnded)
        );
    }

    #[test]
    fn a_reason_in_the_body_is_not_read() {
        let text =
            "CANCEL sip:100@pbx SIP/2.0\r\nCall-ID: c-2@pbx\r\n\r\nReason: SIP;cause=200\r\n";
        assert_eq!(cancel_reason(text), None);
    }

    #[test]
    fn bare_line_feeds_are_read_too() {
        let text = "CANCEL sip:100@pbx SIP/2.0\nCall-ID: c-3@pbx\nReason: SIP;cause=200\n\n";
        assert_eq!(cancel_reason(text), Some(CancelReason::AnsweredElsewhere));
    }

    #[test]
    fn codes_are_the_ones_the_frontend_reads() {
        assert_eq!(
            CancelReason::AnsweredElsewhere.as_str(),
            "answered_elsewhere"
        );
        assert_eq!(CancelReason::RoundEnded.as_str(), "round_ended");
    }
}
