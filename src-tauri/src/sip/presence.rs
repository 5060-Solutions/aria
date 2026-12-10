use serde::{Deserialize, Serialize};

/// The type of SIP event package for a subscription
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventType {
    Dialog,
    Presence,
    /// RFC 3842 message-waiting for the account's own mailbox.
    MessageSummary,
}

impl EventType {
    pub fn event_header(&self) -> &str {
        match self {
            EventType::Dialog => "dialog",
            EventType::Presence => "presence",
            EventType::MessageSummary => "message-summary",
        }
    }

    pub fn accept_header(&self) -> &str {
        match self {
            EventType::Dialog => "application/dialog-info+xml",
            EventType::Presence => "application/pidf+xml",
            EventType::MessageSummary => "application/simple-message-summary",
        }
    }
}

/// State of an individual subscription
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SubscriptionState {
    Pending,
    Active,
    Terminated,
}

/// Represents an active SUBSCRIBE dialog
#[derive(Debug, Clone)]
pub struct Subscription {
    pub id: String,
    pub target_uri: String,
    pub event_type: EventType,
    pub state: SubscriptionState,
    pub expires: u32,
    pub cseq: u32,
    pub call_id: String,
    pub from_tag: String,
    pub to_tag: Option<String>,
    /// How many challenges this subscription has answered. Bounded like
    /// REGISTER's: an unbounded loop of wrong digests gets the address banned.
    pub auth_attempts: u32,
    /// `stale=true` challenges answered since the last success; they do not
    /// count as attempts. See `auth::MAX_STALE_AUTH_RETRIES`.
    pub stale_retries: u32,
    /// When the server's grant runs out; the refresh is scheduled from it.
    pub expires_at: Option<std::time::Instant>,
}

impl Subscription {
    /// A fresh dialog for the same target, for re-subscribing after the server
    /// terminated the old one.
    pub fn renewed(&self) -> Self {
        Self {
            id: self.id.clone(),
            target_uri: self.target_uri.clone(),
            event_type: self.event_type.clone(),
            state: SubscriptionState::Pending,
            expires: self.expires,
            cseq: 0,
            call_id: crate::sip::builder::generate_call_id(),
            from_tag: crate::sip::builder::generate_tag(),
            to_tag: None,
            auth_attempts: 0,
            stale_retries: 0,
            expires_at: None,
        }
    }

    /// Whether a refresh is due: half of the granted lifetime has passed, or
    /// the subscription is waiting to be (re)sent.
    pub fn refresh_due(&self) -> bool {
        match (self.state, self.expires_at) {
            (SubscriptionState::Active, Some(at)) => {
                let half = std::time::Duration::from_secs(u64::from(self.expires) / 2);
                at.saturating_duration_since(std::time::Instant::now()) <= half
            }
            // Pending with no dialog yet: a renewal waiting to go out.
            (SubscriptionState::Pending, None) => self.cseq == 0,
            _ => false,
        }
    }
}

/// Presence state derived from NOTIFY bodies
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresenceState {
    Unknown,
    Available,
    Busy,
    Away,
    OnThePhone,
    Ringing,
    DoNotDisturb,
    /// PIDF `basic=closed`: nothing is registered for the extension.
    Offline,
}

/// A single BLF entry, serializable for the frontend
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlfEntry {
    pub extension: String,
    pub state: PresenceState,
    pub display_name: Option<String>,
}

/// Parse dialog-info+xml body (RFC 4235) to extract dialog state.
///
/// Example body:
/// ```xml
/// <?xml version="1.0"?>
/// <dialog-info xmlns="urn:ietf:params:xml:ns:dialog-info" version="1" state="full" entity="sip:100@example.com">
///   <dialog id="1" direction="initiator">
///     <state>confirmed</state>
///   </dialog>
/// </dialog-info>
/// ```
pub fn parse_dialog_info_xml(body: &str) -> PresenceState {
    // Extract the dialog state element value
    // We do simple text parsing to avoid pulling in an XML crate
    let state_str = extract_xml_element(body, "state");

    match state_str.as_deref() {
        Some("trying") | Some("proceeding") => PresenceState::Busy,
        Some("early") => PresenceState::Ringing,
        Some("confirmed") => PresenceState::OnThePhone,
        Some("terminated") => PresenceState::Available,
        _ => {
            // If no <dialog> child elements, the user is available
            // Check for "<dialog " or "<dialog>" but not "<dialog-info"
            let has_dialog_element = body.contains("<dialog ") || body.contains("<dialog>");
            if !has_dialog_element {
                PresenceState::Available
            } else {
                PresenceState::Unknown
            }
        }
    }
}

/// Parse PIDF presence XML (RFC 3863) to extract basic status.
///
/// Example body:
/// ```xml
/// <?xml version="1.0"?>
/// <presence xmlns="urn:ietf:params:xml:ns:pidf" entity="sip:100@example.com">
///   <tuple id="1">
///     <status><basic>open</basic></status>
///     <note>Away</note>
///   </tuple>
/// </presence>
/// ```
pub fn parse_pidf_xml(body: &str) -> PresenceState {
    let basic = extract_xml_element(body, "basic");
    let note = extract_xml_element(body, "note");

    match basic.as_deref() {
        Some("open") => {
            // Check note for more specific state
            match note.as_deref().map(|s| s.to_lowercase()) {
                Some(ref n) if n.contains("away") => PresenceState::Away,
                Some(ref n) if n.contains("dnd") || n.contains("do not disturb") => {
                    PresenceState::DoNotDisturb
                }
                Some(ref n) if n.contains("busy") || n.contains("on the phone") => {
                    PresenceState::Busy
                }
                Some(ref n) if n.contains("ringing") => PresenceState::Ringing,
                _ => PresenceState::Available,
            }
        }
        // The Aria PBX sends closed (note "Offline") when the extension has
        // no registered device; that is not "Away", which is a user choice.
        Some("closed") => PresenceState::Offline,
        _ => PresenceState::Unknown,
    }
}

/// Extract the text content of the first occurrence of an XML element.
/// This is a simple parser that avoids bringing in a full XML crate: the name
/// must be the whole tag name (`<state>` is not `<statement>`), and comments
/// are skipped, so a commented-out element is not read as the real one.
fn extract_xml_element(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);

    let mut rest = xml;
    loop {
        let comment = rest.find("<!--");
        let start_pos = rest.find(&open)?;
        if let Some(c) = comment.filter(|&c| c < start_pos) {
            let end = rest[c..].find("-->")?;
            rest = &rest[c + end + 3..];
            continue;
        }
        let after_open = &rest[start_pos + open.len()..];
        let whole_name = after_open
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c == '/' || c.is_whitespace());
        if !whole_name {
            rest = after_open;
            continue;
        }
        let content_start = after_open.find('>')?;
        if after_open[..content_start].ends_with('/') {
            return None; // <tag/>: empty
        }
        let content = &after_open[content_start + 1..];
        let end_pos = content.find(&close)?;
        let value = content[..end_pos].trim();
        return if value.is_empty() {
            None
        } else {
            Some(value.to_string())
        };
    }
}

/// Extract the extension/user part from a SIP URI like "sip:100@example.com"
pub fn extract_extension_from_uri(uri: &str) -> String {
    let without_scheme = uri
        .strip_prefix("sip:")
        .or_else(|| uri.strip_prefix("sips:"))
        .unwrap_or(uri);
    without_scheme
        .split('@')
        .next()
        .unwrap_or(without_scheme)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_element_is_matched_by_its_whole_name_outside_comments() {
        let xml = "<statement>no</statement><!-- <state>terminated</state> --><state id=\"1\">confirmed</state>";
        assert_eq!(
            extract_xml_element(xml, "state").as_deref(),
            Some("confirmed")
        );
        assert_eq!(
            extract_xml_element("<state/><state>early</state>", "state"),
            None
        );
        assert_eq!(
            extract_xml_element("<state >early</state>", "state").as_deref(),
            Some("early")
        );
        assert_eq!(extract_xml_element("<!-- <state>x</state>", "state"), None);
        assert_eq!(extract_xml_element("<basic>open</basic>", "state"), None);
    }

    #[test]
    fn test_parse_dialog_confirmed() {
        let xml = r#"<?xml version="1.0"?>
<dialog-info xmlns="urn:ietf:params:xml:ns:dialog-info" version="1" state="full" entity="sip:100@example.com">
  <dialog id="1" direction="initiator">
    <state>confirmed</state>
  </dialog>
</dialog-info>"#;
        assert_eq!(parse_dialog_info_xml(xml), PresenceState::OnThePhone);
    }

    #[test]
    fn test_parse_dialog_terminated() {
        let xml = r#"<?xml version="1.0"?>
<dialog-info xmlns="urn:ietf:params:xml:ns:dialog-info" version="1" state="full" entity="sip:100@example.com">
  <dialog id="1">
    <state>terminated</state>
  </dialog>
</dialog-info>"#;
        assert_eq!(parse_dialog_info_xml(xml), PresenceState::Available);
    }

    #[test]
    fn test_parse_dialog_early() {
        let xml = r#"<dialog-info><dialog id="1"><state>early</state></dialog></dialog-info>"#;
        assert_eq!(parse_dialog_info_xml(xml), PresenceState::Ringing);
    }

    #[test]
    fn test_parse_dialog_no_dialogs() {
        let xml = r#"<dialog-info state="full" entity="sip:100@example.com"></dialog-info>"#;
        assert_eq!(parse_dialog_info_xml(xml), PresenceState::Available);
    }

    #[test]
    fn test_parse_pidf_open() {
        let xml =
            r#"<presence><tuple id="1"><status><basic>open</basic></status></tuple></presence>"#;
        assert_eq!(parse_pidf_xml(xml), PresenceState::Available);
    }

    #[test]
    fn test_parse_pidf_closed() {
        let xml =
            r#"<presence><tuple id="1"><status><basic>closed</basic></status></tuple></presence>"#;
        assert_eq!(parse_pidf_xml(xml), PresenceState::Offline);
    }

    /// What the Aria PBX sends for an extension with nothing registered.
    #[test]
    fn test_parse_pidf_aria_offline() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<presence xmlns=\"urn:ietf:params:xml:ns:pidf\" entity=\"sip:1002@t\">\r\n<tuple id=\"t1\">\r\n<status><basic>closed</basic></status>\r\n<note>Offline</note>\r\n</tuple>\r\n</presence>";
        assert_eq!(parse_pidf_xml(xml), PresenceState::Offline);
    }

    #[test]
    fn test_offline_serializes_for_the_frontend() {
        assert_eq!(
            serde_json::to_string(&PresenceState::Offline).unwrap(),
            "\"offline\""
        );
    }

    #[test]
    fn test_parse_pidf_open_with_away_note() {
        let xml = r#"<presence><tuple id="1"><status><basic>open</basic></status><note>Away</note></tuple></presence>"#;
        assert_eq!(parse_pidf_xml(xml), PresenceState::Away);
    }

    #[test]
    fn test_extract_extension() {
        assert_eq!(extract_extension_from_uri("sip:100@example.com"), "100");
        assert_eq!(extract_extension_from_uri("sips:200@example.com"), "200");
        assert_eq!(extract_extension_from_uri("100@example.com"), "100");
    }
}
