//! The signed-in user's own routes on the Aria PBX (`/api/v1/me/...`): calls
//! active on other devices, moving a call, the device list, proximity and
//! context reports, the call-handoff settings, and placing a call from one of
//! the user's devices (`POST /me/calls`, with its status read from
//! `/tenants/current/calls/{id}`; see `request` for `current`).
//!
//! The session token stays in this process (see `messaging`), so the webview
//! asks for a route by name and path and this module refuses everything that
//! is not one of these.

use crate::messaging::{call, MessagingError};
use crate::voicemail::{route, Mailbox, VoicemailError, VoicemailState};
use serde_json::Value;

/// A request that passed the allowlist: the path as segments below `/api/v1`
/// and the one query pair allowed on it, if any.
#[derive(Debug, PartialEq, Eq)]
pub struct MeRoute {
    pub segments: Vec<String>,
    pub query: Option<(String, String)>,
}

fn is_uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok()
}

impl MeRoute {
    /// The extension id a `/extensions/{id}/features` route names. Only that
    /// route has one; `ensure_own_extension` checks it.
    pub fn owner_of_features(&self) -> Option<&str> {
        match self.segments.as_slice() {
            [a, id, b] if a == "extensions" && b == "features" => Some(id),
            _ => None,
        }
    }
}

/// Refuse a features route that names any extension but the signed-in one.
/// `own` is the session's extension id. Other routes have no owner to check.
pub fn ensure_own_extension(route: &MeRoute, own: &str) -> Result<(), MessagingError> {
    let Some(owner) = route.owner_of_features() else {
        return Ok(());
    };
    match (uuid::Uuid::parse_str(owner), uuid::Uuid::parse_str(own)) {
        (Ok(a), Ok(b)) if a == b => Ok(()),
        _ => Err(MessagingError {
            kind: "rejected",
            message: "Only the signed-in extension's own features can be changed here.".into(),
            status: None,
            field: None,
        }),
    }
}

/// The tenant segment the webview writes for the signed-in user's own tenant.
/// The webview never learns the tenant id (the session stays in this
/// process), so `request` swaps this for it; any other tenant is refused.
const OWN_TENANT: &str = "current";

/// `POST /me/calls` carries a destination to dial and the registration id of
/// the device to dial from, and nothing else.
fn originate_body_ok(body: Option<&Value>) -> bool {
    let Some(Value::Object(f)) = body else {
        return false;
    };
    let text = |k: &str, max: usize, ok: fn(char) -> bool| {
        f.get(k).and_then(Value::as_str).is_some_and(|v| {
            let v = v.trim();
            !v.is_empty() && v.len() <= max && v.chars().all(ok)
        })
    };
    f.len() == 2
        && text("destination", 64, |c| !c.is_control() && !c.is_whitespace())
        && text("device_id", 64, |c| c.is_ascii_alphanumeric() || c == '-')
}

/// A features GET has no body; a features PUT is exactly one boolean flag.
fn features_body_ok(method: &str, body: Option<&Value>) -> bool {
    match (method, body) {
        ("GET", None) => true,
        ("PUT", Some(Value::Object(fields))) => {
            fields.len() == 1 && fields.get("do_not_disturb").is_some_and(Value::is_boolean)
        }
        _ => false,
    }
}

/// Whether `method` on `path` (with an optional `?sip_instance=`) is one of
/// the routes this module carries. `body` is checked for the features routes:
/// the PUT carries only `{"do_not_disturb": <bool>}` and the GET carries none.
/// Whether the features id is the signed-in extension is checked by
/// `ensure_own_extension`, which needs the session.
pub fn check(method: &str, path: &str, body: Option<&Value>) -> Result<MeRoute, MessagingError> {
    let refuse = || MessagingError {
        kind: "rejected",
        message: format!("{method} {path} is not a route the app uses."),
        status: None,
        field: None,
    };
    let (path_only, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };
    let parts: Vec<&str> = path_only.trim_matches('/').split('/').collect();
    let ok = match (method, parts.as_slice()) {
        ("GET", ["me", "calls", "active"]) => true,
        ("GET", ["me", "moves", id]) => is_uuid(id),
        ("GET", ["me", "devices"]) => true,
        ("GET", ["me", "devices", "current"]) => true,
        ("POST", ["me", "devices", "current", "proximity" | "context"]) => true,
        ("GET", ["me", "devices", "current", "ble-token"]) => true,
        ("GET" | "PUT", ["me", "call-handoff"]) => true,
        ("POST", ["me", "calls", id, "move"]) => is_uuid(id),
        // Place a call from another of the user's devices, and read how it is going.
        ("POST", ["me", "calls"]) => originate_body_ok(body),
        ("GET", ["tenants", OWN_TENANT, "calls", id]) => is_uuid(id),
        // The extension's feature flags (Do Not Disturb). The id must be the
        // signed-in extension (`ensure_own_extension`), and the body is only
        // the one flag, checked below.
        ("GET" | "PUT", ["extensions", id, "features"]) => is_uuid(id),
        _ => false,
    };
    if !ok {
        return Err(refuse());
    }
    if let [_, _, "features"] = parts.as_slice() {
        if !features_body_ok(method, body) {
            return Err(refuse());
        }
    }
    let query = match query {
        None => None,
        Some(q) => {
            let (k, v) = q.split_once('=').ok_or_else(refuse)?;
            let names_device =
                parts == ["me", "devices"] || parts.starts_with(&["me", "devices", "current"]);
            if k != "sip_instance" || !names_device {
                return Err(refuse());
            }
            let v = reqwest::Url::parse(&format!("http://x/?{k}={v}"))
                .ok()
                .and_then(|u| u.query_pairs().next().map(|(_, v)| v.into_owned()))
                .ok_or_else(refuse)?;
            Some((k.to_string(), v))
        }
    };
    Ok(MeRoute {
        segments: parts.iter().map(|s| s.to_string()).collect(),
        query,
    })
}

/// Send the request and return the JSON answer (`null` for an empty one).
pub async fn request(
    state: &VoicemailState,
    mailbox: &Mailbox,
    password: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, MessagingError> {
    let route_ = check(method, path, body.as_ref())?;
    if route_.owner_of_features().is_some() {
        let own = extension_id(state, mailbox, password).await?;
        ensure_own_extension(&route_, &own)?;
    }
    let method =
        reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| VoicemailError::Malformed)?;
    let bytes = call(state, mailbox, password, &|http, api, s| {
        let mut segments = vec!["api", "v1"];
        segments.extend(route_.segments.iter().map(|seg| {
            // `tenants/current/...` is the session's own tenant.
            if route_.segments.first().map(String::as_str) == Some("tenants")
                && seg == OWN_TENANT
            {
                s.tenant_id.as_str()
            } else {
                seg.as_str()
            }
        }));
        let mut url = route(api, &segments);
        if let Some((k, v)) = &route_.query {
            url.query_pairs_mut().append_pair(k, v);
        }
        let req = http.request(method.clone(), url).bearer_auth(&s.jwt);
        match &body {
            Some(b) => req.json(b),
            None => req,
        }
    })
    .await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| VoicemailError::Malformed.into())
}

/// The signed-in user's extension id (the salt of `network_hash`), from the
/// session, cached per account.
pub async fn extension_id(
    state: &VoicemailState,
    mailbox: &Mailbox,
    password: &str,
) -> Result<String, MessagingError> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = format!(
        "{}|{}|{}",
        mailbox.account_id, mailbox.extension, mailbox.domain
    );
    if let Some(id) = cache.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(id.clone());
    }
    let seen = std::sync::Mutex::new(String::new());
    call(state, mailbox, password, &|http, api, s| {
        *seen.lock().unwrap_or_else(|p| p.into_inner()) = s.extension_id.clone();
        http.get(route(api, &["api", "v1", "me", "devices"]))
            .bearer_auth(&s.jwt)
    })
    .await?;
    let id = seen.into_inner().unwrap_or_else(|p| p.into_inner());
    if id.is_empty() {
        return Err(VoicemailError::Malformed.into());
    }
    cache
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, id.clone());
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

    #[test]
    fn the_routes_of_the_contract_pass() {
        for (m, p) in [
            ("GET", "/me/calls/active"),
            ("GET", "/me/devices"),
            ("GET", "/me/devices/current"),
            ("POST", "/me/devices/current/proximity"),
            ("POST", "/me/devices/current/context"),
            ("GET", "/me/call-handoff"),
            ("PUT", "/me/call-handoff"),
        ] {
            assert!(check(m, p, None).is_ok(), "{m} {p}");
        }
        assert!(check("POST", &format!("/me/calls/{ID}/move"), None).is_ok());
        assert!(check("GET", &format!("/me/moves/{ID}"), None).is_ok());
    }

    #[test]
    fn the_signed_in_extensions_features_pass_for_do_not_disturb() {
        // Do Not Disturb follows the OS Focus state (src/utils/focusDnd.ts).
        let dnd_on = serde_json::json!({ "do_not_disturb": true });
        let dnd_off = serde_json::json!({ "do_not_disturb": false });
        let get = check("GET", &format!("/extensions/{ID}/features"), None).unwrap();
        assert!(get.owner_of_features().is_some());
        assert!(check("PUT", &format!("/extensions/{ID}/features"), Some(&dnd_on)).is_ok());
        assert!(check("PUT", &format!("/extensions/{ID}/features"), Some(&dnd_off)).is_ok());
        assert!(check("POST", &format!("/extensions/{ID}/features"), None).is_err());
        assert!(check("PUT", "/extensions/not-a-uuid/features", Some(&dnd_on)).is_err());
        assert!(check("GET", &format!("/extensions/{ID}/features/x"), None).is_err());
        assert!(check("GET", &format!("/extensions/{ID}"), None).is_err());
    }

    #[test]
    fn a_features_route_is_only_for_the_signed_in_extension() {
        let own = check("GET", &format!("/extensions/{ID}/features"), None).unwrap();
        assert!(ensure_own_extension(&own, ID).is_ok());
        // The same id in another letter case is the same UUID.
        assert!(ensure_own_extension(&own, &ID.to_uppercase()).is_ok());
        // Any other extension, a tenant's or a stranger's, is refused.
        let other = "11111111-2222-4333-8444-555555555555";
        let route = check("GET", &format!("/extensions/{other}/features"), None).unwrap();
        assert!(ensure_own_extension(&route, ID).is_err());
        assert!(ensure_own_extension(&route, other).is_ok());
        // Routes that are not features have no owner to check.
        let me = check("GET", "/me/devices", None).unwrap();
        assert!(me.owner_of_features().is_none());
    }

    #[test]
    fn a_features_put_carries_only_the_do_not_disturb_flag() {
        let put = |body: serde_json::Value| {
            check("PUT", &format!("/extensions/{ID}/features"), Some(&body))
        };
        assert!(put(serde_json::json!({ "do_not_disturb": true })).is_ok());
        // Any other field is refused, even alongside the flag.
        assert!(put(serde_json::json!({ "do_not_disturb": true, "call_forward": "100" })).is_err());
        assert!(put(serde_json::json!({ "call_forward": "100" })).is_err());
        assert!(put(serde_json::json!({ "do_not_disturb": true, "voicemail": false })).is_err());
        // The value must be a real boolean.
        assert!(put(serde_json::json!({ "do_not_disturb": "yes" })).is_err());
        assert!(put(serde_json::json!({ "do_not_disturb": 1 })).is_err());
        assert!(put(serde_json::json!({ "do_not_disturb": null })).is_err());
        assert!(put(serde_json::json!({})).is_err());
        assert!(put(serde_json::json!(true)).is_err());
        assert!(put(serde_json::json!([{ "do_not_disturb": true }])).is_err());
        // A PUT without a body has nothing to set.
        assert!(check("PUT", &format!("/extensions/{ID}/features"), None).is_err());
    }

    #[test]
    fn a_features_get_takes_no_body() {
        let get = |body: serde_json::Value| {
            check("GET", &format!("/extensions/{ID}/features"), Some(&body))
        };
        assert!(get(serde_json::json!({ "do_not_disturb": true })).is_err());
    }

    #[test]
    fn anything_else_is_refused() {
        assert!(check("GET", "/me/calls/active/../../auth", None).is_err());
        assert!(check("DELETE", "/me/devices", None).is_err());
        assert!(check("POST", "/me/calls/not-a-uuid/move", None).is_err());
        assert!(check("GET", "/me/moves/not-a-uuid", None).is_err());
        assert!(check("POST", &format!("/me/moves/{ID}"), None).is_err());
        assert!(check("GET", &format!("/me/moves/{ID}/x"), None).is_err());
        assert!(check("POST", &format!("/me/calls/{ID}/../x/move"), None).is_err());
        assert!(check("GET", "/tenants/t/extensions", None).is_err());
        assert!(check("GET", "/me/devices?x=1", None).is_err());
    }

    #[test]
    fn only_the_current_device_takes_a_sip_instance() {
        let r = check(
            "GET",
            "/me/devices/current?sip_instance=urn:uuid:6f1c%3Aa",
            None,
        )
        .unwrap();
        assert_eq!(
            r.query,
            Some(("sip_instance".into(), "urn:uuid:6f1c:a".into()))
        );
        assert!(check("GET", "/me/devices?sip_instance=urn:uuid:x", None).is_ok());
        let r = check(
            "POST",
            "/me/devices/current/context?sip_instance=urn:uuid:x",
            None,
        )
        .unwrap();
        assert_eq!(r.query, Some(("sip_instance".into(), "urn:uuid:x".into())));
        assert!(check("GET", "/me/call-handoff?sip_instance=urn:uuid:x", None).is_err());
        assert!(check("GET", "/me/devices/current?other=1", None).is_err());
    }

    #[test]
    fn placing_a_call_from_a_device_passes_with_exactly_its_two_fields() {
        let ok = serde_json::json!({"destination": "+13035550100", "device_id": ID});
        assert!(check("POST", "/me/calls", Some(&ok)).is_ok());
        for bad in [
            serde_json::json!({"destination": "+13035550100"}),
            serde_json::json!({"destination": "", "device_id": ID}),
            serde_json::json!({"destination": "1002", "device_id": "../x"}),
            serde_json::json!({"destination": "1002", "device_id": ID, "extra": 1}),
            serde_json::json!({"destination": "10 02", "device_id": ID}),
            serde_json::json!({"destination": 1002, "device_id": ID}),
        ] {
            assert!(check("POST", "/me/calls", Some(&bad)).is_err(), "{bad}");
        }
        assert!(check("POST", "/me/calls", None).is_err());
        assert!(check("GET", "/me/calls", None).is_err());
    }

    #[test]
    fn a_calls_status_is_readable_only_for_the_own_tenant() {
        assert!(check("GET", &format!("/tenants/current/calls/{ID}"), None).is_ok());
        assert!(check("GET", &format!("/tenants/{ID}/calls/{ID}"), None).is_err());
        assert!(check("GET", "/tenants/current/calls/not-a-uuid", None).is_err());
        assert!(check("DELETE", &format!("/tenants/current/calls/{ID}"), None).is_err());
        assert!(check("GET", "/tenants/current/calls", None).is_err());
        assert!(check("GET", &format!("/tenants/current/calls/{ID}/x"), None).is_err());
    }
}
