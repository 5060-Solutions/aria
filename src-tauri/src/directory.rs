//! The company directory on an Aria PBX (`GET /api/v1/me/directory`): the
//! tenant's people and groups, which the app shows as a Company list and uses
//! to put a name and a photo on a caller's number.
//!
//! Signs in the way voicemail and messaging do (`voicemail::VoicemailState`,
//! one relogin on a 401). The list is fetched with `If-None-Match`, so an
//! unchanged directory costs a 304, and a copy is kept in memory and, sealed
//! like the rest of the app's PBX data, on disk (`at_rest` cache), so names
//! show on the first call after a restart even before the PBX answers.
//! Photos are fetched per size (96 or 192) with their own `ETag`, and only
//! when the directory says a person's photo changed.
//!
//! A PBX without the route (404 or 405) is not an error: the reply says it is
//! unsupported and the app hides the Company list.

use crate::at_rest::AtRest;
use crate::messaging::{call, MessagingError};
use crate::voicemail::{net_error, route, status_error, Mailbox, VoicemailError, VoicemailState};
use base64::Engine;
use reqwest::header::{CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;

/// The most the app reads of a directory answer and of one photo; more is
/// treated as a reply it cannot use.
const MAX_DIRECTORY_BYTES: usize = 8 * 1024 * 1024;
const MAX_PHOTO_REPLY_BYTES: usize = 2 * 1024 * 1024;

/// The photo sizes the app asks for: list rows and the call screen.
pub const PHOTO_SIZES: [u16; 2] = [96, 192];
/// The largest photo the PBX takes (`PUT /me/photo`); it answers 413 above it.
pub const MAX_PHOTO_BYTES: usize = 5 * 1024 * 1024;
/// What `PUT /me/photo` accepts.
pub const PHOTO_TYPES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoRef {
    pub url: String,
    pub etag: String,
}

/// One entry as the PBX lists it, passed to the webview with the contract's
/// field names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub extension_id: String,
    pub number: String,
    pub display_name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub photo: Option<PhotoRef>,
    /// Company numbers (E.164) that ring this entry directly.
    #[serde(default)]
    pub numbers: Vec<String>,
    /// `person`, `ring_group`, `queue` or `conference`.
    #[serde(default = "person_kind")]
    pub kind: String,
}

fn person_kind() -> String {
    "person".into()
}

/// The directory as kept in memory and on disk: the PBX's answer and the
/// `ETag` it came with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Cached {
    etag: String,
    version: String,
    people: Vec<Person>,
    /// The signed-in extension's id, from the session: how the app finds the
    /// user's own entry.
    #[serde(default)]
    own_extension_id: String,
}

#[derive(Deserialize)]
struct Reply {
    version: String,
    people: Vec<Person>,
}

/// What the webview gets. `supported: false` is a PBX without the route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryReply {
    pub supported: bool,
    pub version: String,
    pub people: Vec<Person>,
    pub own_extension_id: String,
}

impl DirectoryReply {
    fn unsupported() -> Self {
        Self {
            supported: false,
            version: String::new(),
            people: Vec::new(),
            own_extension_id: String::new(),
        }
    }
}

impl From<Cached> for DirectoryReply {
    fn from(c: Cached) -> Self {
        Self {
            supported: true,
            version: c.version,
            people: c.people,
            own_extension_id: c.own_extension_id,
        }
    }
}

/// A photo as kept: the directory's `etag` for it when it was fetched (so an
/// unchanged photo is never asked for), the HTTP `ETag` of this size (for
/// `If-None-Match`), and the bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedPhoto {
    source_etag: String,
    #[serde(default)]
    http_etag: Option<String>,
    /// Base64 on disk.
    bytes: String,
}

impl CachedPhoto {
    fn bytes(&self) -> Option<Vec<u8>> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.bytes)
            .ok()
    }
}

/// Where cached copies go. The app's is the encrypted `at_rest` cache; tests
/// use memory.
pub trait Disk: Send + Sync {
    fn get(&self, name: &str) -> Option<Vec<u8>>;
    fn set(&self, name: &str, value: &[u8]);
    fn remove(&self, name: &str);
    /// The names of the entries that start with `prefix`.
    fn list(&self, prefix: &str) -> Vec<String>;
}

/// The sealed cache, when startup set it up. Without a usable key the copy
/// lives in memory only: nothing is ever written in the clear.
pub struct AtRestDisk;

impl AtRestDisk {
    fn store() -> Option<&'static AtRest> {
        crate::at_rest::global()
    }
}

impl Disk for AtRestDisk {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        match Self::store()?.cache_get(name) {
            Ok(v) => v,
            Err(e) => {
                log::debug!("[directory] cached copy unavailable: {}", e.message);
                None
            }
        }
    }
    fn set(&self, name: &str, value: &[u8]) {
        if let Some(store) = Self::store() {
            if let Err(e) = store.cache_set(name, value) {
                log::debug!("[directory] could not cache: {}", e.message);
            }
        }
    }
    fn remove(&self, name: &str) {
        if let Some(store) = Self::store() {
            let _ = store.cache_remove(name);
        }
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        Self::store()
            .map(|s| s.cache_list(prefix))
            .unwrap_or_default()
    }
}

pub struct DirectoryState {
    disk: Box<dyn Disk>,
    directories: Mutex<HashMap<String, Cached>>,
    photos: Mutex<HashMap<String, CachedPhoto>>,
}

impl Default for DirectoryState {
    fn default() -> Self {
        Self::new(Box::new(AtRestDisk))
    }
}

/// A short, file-name-safe key for the account and the PBX it talks to, so a
/// re-pointed account never reads another PBX's copy.
fn account_key(mailbox: &Mailbox) -> String {
    let mut h = Sha256::new();
    for part in [
        &mailbox.account_id,
        &mailbox.api_url,
        &mailbox.extension,
        &mailbox.domain,
    ] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn photo_prefix(mailbox: &Mailbox) -> String {
    format!("photo-{}-", account_key(mailbox))
}

fn directory_name(mailbox: &Mailbox) -> String {
    format!("directory-{}", account_key(mailbox))
}

/// `None` for an id that is not a UUID: it never reaches a file name or a URL.
fn photo_name(mailbox: &Mailbox, extension_id: &str, size: u16) -> Option<String> {
    let id = uuid::Uuid::parse_str(extension_id).ok()?;
    Some(format!("{}{}-{size}", photo_prefix(mailbox), id.simple()))
}

/// The photo's address: the directory's relative URL resolved against the
/// API, only if it stays on the API's origin and is that person's photo
/// route (the session token goes with it), plus `?size=`.
pub fn photo_url(
    api: &reqwest::Url,
    person: &Person,
    photo: &PhotoRef,
    size: u16,
) -> Option<reqwest::Url> {
    let mut url = api.join(&photo.url).ok()?;
    let expected = route(
        api,
        &[
            "api",
            "v1",
            "me",
            "directory",
            "photos",
            &person.extension_id,
        ],
    );
    if url.origin() != api.origin() || url.path() != expected.path() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut().append_pair("size", &size.to_string());
    Some(url)
}

fn quoted(etag: &str) -> String {
    if etag.starts_with('"') || etag.starts_with("W/") {
        etag.to_string()
    } else {
        format!("\"{etag}\"")
    }
}

fn header(reply: &reqwest::Response, name: reqwest::header::HeaderName) -> Option<String> {
    reply
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

impl DirectoryState {
    pub fn new(disk: Box<dyn Disk>) -> Self {
        Self {
            disk,
            directories: Mutex::new(HashMap::new()),
            photos: Mutex::new(HashMap::new()),
        }
    }

    fn load(&self, mailbox: &Mailbox) -> Option<Cached> {
        let name = directory_name(mailbox);
        if let Some(c) = self
            .directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&name)
        {
            return Some(c.clone());
        }
        let cached: Cached = serde_json::from_slice(&self.disk.get(&name)?).ok()?;
        self.directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name, cached.clone());
        Some(cached)
    }

    fn keep(&self, mailbox: &Mailbox, cached: Cached) {
        let name = directory_name(mailbox);
        if let Ok(json) = serde_json::to_vec(&cached) {
            self.disk.set(&name, &json);
        }
        self.directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name, cached);
    }

    /// Remove the account's cached photos of anyone not in `keep` (everyone,
    /// when empty): a person who left the directory leaves no photo behind.
    fn prune_photos(&self, mailbox: &Mailbox, keep: &[Person]) {
        let prefix = photo_prefix(mailbox);
        let kept: Vec<String> = keep
            .iter()
            .filter_map(|p| uuid::Uuid::parse_str(&p.extension_id).ok())
            .map(|id| format!("{prefix}{}-", id.simple()))
            .collect();
        let gone = |name: &str| !kept.iter().any(|k| name.starts_with(k.as_str()));
        for name in self.disk.list(&prefix) {
            if gone(&name) {
                self.disk.remove(&name);
            }
        }
        self.photos
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|name, _| !name.starts_with(&prefix) || !gone(name));
    }

    fn drop_directory(&self, mailbox: &Mailbox) {
        let name = directory_name(mailbox);
        self.disk.remove(&name);
        self.directories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&name);
    }

    /// The copy from the last fetch (memory, else disk), without the network.
    pub fn cached(&self, mailbox: &Mailbox) -> Option<DirectoryReply> {
        self.load(mailbox).map(DirectoryReply::from)
    }

    /// Ask the PBX for the directory, conditionally on the copy held.
    pub async fn refresh(
        &self,
        vm: &VoicemailState,
        mailbox: &Mailbox,
        password: &str,
    ) -> Result<DirectoryReply, MessagingError> {
        let held = self.load(mailbox);
        let etag = held.as_ref().map(|c| c.etag.clone());
        let own = Mutex::new(String::new());
        let reply = vm
            .send(mailbox, password, &|http, api, s| {
                *own.lock().unwrap_or_else(|p| p.into_inner()) = s.extension_id.clone();
                let req = http
                    .get(route(api, &["api", "v1", "me", "directory"]))
                    .bearer_auth(&s.jwt);
                match &etag {
                    Some(e) => req.header(IF_NONE_MATCH, e.as_str()),
                    None => req,
                }
            })
            .await?;
        let own = own.into_inner().unwrap_or_else(|p| p.into_inner());
        let status = reply.status();
        match status {
            StatusCode::NOT_MODIFIED => match held {
                Some(mut c) => {
                    if c.own_extension_id != own {
                        c.own_extension_id = own;
                        self.keep(mailbox, c.clone());
                    }
                    Ok(c.into())
                }
                None => Err(VoicemailError::Malformed.into()),
            },
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => {
                self.drop_directory(mailbox);
                self.prune_photos(mailbox, &[]);
                Ok(DirectoryReply::unsupported())
            }
            s if s.is_success() => {
                let tag = header(&reply, ETAG);
                if reply
                    .content_length()
                    .is_some_and(|n| n > MAX_DIRECTORY_BYTES as u64)
                {
                    return Err(VoicemailError::Malformed.into());
                }
                let body = reply.bytes().await.map_err(net_error)?;
                if body.len() > MAX_DIRECTORY_BYTES {
                    return Err(VoicemailError::Malformed.into());
                }
                let parsed: Reply =
                    serde_json::from_slice(&body).map_err(|_| VoicemailError::Malformed)?;
                let cached = Cached {
                    etag: tag.unwrap_or_else(|| quoted(&parsed.version)),
                    version: parsed.version,
                    people: parsed.people,
                    own_extension_id: own,
                };
                self.keep(mailbox, cached.clone());
                self.prune_photos(mailbox, &cached.people);
                Ok(cached.into())
            }
            s => Err(status_error(s).into()),
        }
    }

    fn photo_cached(&self, name: &str) -> Option<CachedPhoto> {
        if let Some(p) = self
            .photos
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
        {
            return Some(p.clone());
        }
        let p: CachedPhoto = serde_json::from_slice(&self.disk.get(name)?).ok()?;
        self.photos
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_string(), p.clone());
        Some(p)
    }

    fn keep_photo(&self, name: &str, photo: CachedPhoto) {
        if let Ok(json) = serde_json::to_vec(&photo) {
            self.disk.set(name, &json);
        }
        self.photos
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_string(), photo);
    }

    fn drop_photo(&self, name: &str) {
        self.disk.remove(name);
        self.photos
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name);
    }

    /// A person's photo at `size` (96 or 192), or `None` when they have none.
    /// The address and its version come from the directory held here, never
    /// from the webview.
    pub async fn photo(
        &self,
        vm: &VoicemailState,
        mailbox: &Mailbox,
        password: &str,
        extension_id: &str,
        size: u16,
    ) -> Result<Option<Vec<u8>>, MessagingError> {
        if !PHOTO_SIZES.contains(&size) {
            return Err(VoicemailError::Malformed.into());
        }
        let name = photo_name(mailbox, extension_id, size).ok_or(VoicemailError::Malformed)?;
        let Some(person) = self.load(mailbox).and_then(|c| {
            c.people
                .into_iter()
                .find(|p| p.extension_id.eq_ignore_ascii_case(extension_id))
        }) else {
            return Ok(None);
        };
        let Some(photo) = person.photo.clone() else {
            self.drop_photo(&name);
            return Ok(None);
        };
        let held = self.photo_cached(&name);
        if let Some(h) = &held {
            if h.source_etag == photo.etag {
                if let Some(bytes) = h.bytes() {
                    return Ok(Some(bytes));
                }
            }
        }
        let api = crate::voicemail::validate_api_url(&mailbox.api_url, cfg!(debug_assertions))?;
        let url = photo_url(&api, &person, &photo, size).ok_or(VoicemailError::Malformed)?;
        let if_none_match = held.as_ref().and_then(|h| h.http_etag.clone());
        let reply = vm
            .send(mailbox, password, &|http, _api, s| {
                let req = http.get(url.clone()).bearer_auth(&s.jwt);
                match &if_none_match {
                    Some(e) => req.header(IF_NONE_MATCH, e.as_str()),
                    None => req,
                }
            })
            .await?;
        match reply.status() {
            StatusCode::NOT_MODIFIED => {
                let Some(mut h) = held else {
                    return Err(VoicemailError::Malformed.into());
                };
                let bytes = h.bytes().ok_or(VoicemailError::Malformed)?;
                h.source_etag = photo.etag;
                self.keep_photo(&name, h);
                Ok(Some(bytes))
            }
            StatusCode::NOT_FOUND => {
                self.drop_photo(&name);
                Ok(None)
            }
            s if s.is_success() => {
                let http_etag = header(&reply, ETAG);
                if reply
                    .content_length()
                    .is_some_and(|n| n > MAX_PHOTO_REPLY_BYTES as u64)
                {
                    return Err(VoicemailError::Malformed.into());
                }
                let bytes = reply.bytes().await.map_err(net_error)?.to_vec();
                if bytes.len() > MAX_PHOTO_REPLY_BYTES {
                    return Err(VoicemailError::Malformed.into());
                }
                self.keep_photo(
                    &name,
                    CachedPhoto {
                        source_etag: photo.etag,
                        http_etag,
                        bytes: base64::engine::general_purpose::STANDARD.encode(&bytes),
                    },
                );
                Ok(Some(bytes))
            }
            s => Err(status_error(s).into()),
        }
    }
}

fn refused(message: &str) -> MessagingError {
    MessagingError {
        kind: "rejected",
        message: message.to_string(),
        status: None,
        field: Some("photo".into()),
    }
}

/// Whether a picture may be sent as the user's photo: a type the PBX takes
/// and no more than 5 MB. The PBX checks again (413, 422).
pub fn check_photo(content_type: &str, len: usize) -> Result<(), MessagingError> {
    if !PHOTO_TYPES.contains(&content_type) {
        return Err(refused("The photo must be a JPEG, PNG or WebP picture."));
    }
    if len == 0 {
        return Err(refused("The picture is empty."));
    }
    if len > MAX_PHOTO_BYTES {
        return Err(refused("The photo must be 5 MB or smaller."));
    }
    Ok(())
}

/// Set the signed-in user's photo (`PUT /api/v1/me/photo`, the raw picture).
pub async fn put_my_photo(
    vm: &VoicemailState,
    mailbox: &Mailbox,
    password: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<(), MessagingError> {
    check_photo(content_type, bytes.len())?;
    call(vm, mailbox, password, &|http, api, s| {
        http.put(route(api, &["api", "v1", "me", "photo"]))
            .bearer_auth(&s.jwt)
            .header(CONTENT_TYPE, content_type)
            .body(bytes.clone())
    })
    .await
    .map(|_| ())
}

/// Remove the signed-in user's photo (`DELETE /api/v1/me/photo`).
pub async fn delete_my_photo(
    vm: &VoicemailState,
    mailbox: &Mailbox,
    password: &str,
) -> Result<(), MessagingError> {
    call(vm, mailbox, password, &|http, api, s| {
        http.delete(route(api, &["api", "v1", "me", "photo"]))
            .bearer_auth(&s.jwt)
    })
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const ALICE: &str = "6f1c1d3e-0a4b-4c55-9f0e-2d3b8a7c9e10";

    #[derive(Default)]
    struct MemDisk(Mutex<HashMap<String, Vec<u8>>>);

    impl Disk for Arc<MemDisk> {
        fn get(&self, name: &str) -> Option<Vec<u8>> {
            self.0.lock().unwrap().get(name).cloned()
        }
        fn set(&self, name: &str, value: &[u8]) {
            self.0
                .lock()
                .unwrap()
                .insert(name.to_string(), value.to_vec());
        }
        fn remove(&self, name: &str) {
            self.0.lock().unwrap().remove(name);
        }
        fn list(&self, prefix: &str) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    /// One request as the stub saw it: the request line, the headers in
    /// lower case and the body.
    #[derive(Debug, Clone)]
    struct Seen {
        line: String,
        head: String,
        body: Vec<u8>,
    }

    impl Seen {
        fn header(&self, name: &str) -> Option<String> {
            self.head.lines().find_map(|l| {
                l.strip_prefix(&format!("{name}:"))
                    .map(|v| v.trim().to_string())
            })
        }
    }

    /// The answer: status, extra headers, body.
    type Answer = (u16, Vec<(&'static str, String)>, Vec<u8>);
    type Handler = Arc<dyn Fn(&Seen, usize) -> Answer + Send + Sync>;

    /// A fake PBX on loopback. `handler` gets each request and how many came
    /// before it on the same path.
    async fn stub(handler: Handler) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
        let record = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let record = record.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let (head_end, length) = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            break (i + 4, length);
                        }
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    };
                    while buf.len() < head_end + length {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let line = head.lines().next().unwrap_or_default().to_string();
                    let seen = Seen {
                        line: line.clone(),
                        head: head.to_ascii_lowercase(),
                        body: buf[head_end..head_end + length].to_vec(),
                    };
                    let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                    let before = {
                        let mut r = record.lock().unwrap();
                        let n = r
                            .iter()
                            .filter(|s| s.line.split(' ').nth(1) == Some(path.as_str()))
                            .count();
                        r.push(seen.clone());
                        n
                    };
                    let (status, headers, body) = handler(&seen, before);
                    let mut out = format!("HTTP/1.1 {status} X\r\n");
                    for (k, v) in headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str(&format!(
                        "Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    ));
                    let mut bytes = out.into_bytes();
                    bytes.extend_from_slice(&body);
                    let _ = sock.write_all(&bytes).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (base, seen)
    }

    fn login(seen: &Seen) -> Option<Answer> {
        seen.line
            .starts_with("POST /api/v1/auth/extension-login")
            .then(|| {
                (
                    200,
                    vec![],
                    br#"{"token":"jwt-1","extension_id":"e1","tenant_id":"t1"}"#.to_vec(),
                )
            })
    }

    fn directory_json(version: &str, photo_etag: Option<&str>) -> Vec<u8> {
        let photo = match photo_etag {
            Some(e) => {
                format!(r#"{{"url":"/api/v1/me/directory/photos/{ALICE}","etag":"{e}"}}"#)
            }
            None => "null".into(),
        };
        format!(
            r#"{{"version":"{version}","people":[{{"extension_id":"{ALICE}","number":"1001","display_name":"Alice Smith","title":"Engineer","department":"R&D","photo":{photo},"numbers":["+13035550100"],"kind":"person"}},{{"extension_id":"11111111-2222-4333-8444-555555555555","number":"600","display_name":"Sales","title":null,"department":null,"photo":null,"numbers":[],"kind":"ring_group"}}]}}"#
        )
        .into_bytes()
    }

    fn mailbox(base: &str) -> Mailbox {
        Mailbox {
            account_id: "a".into(),
            api_url: base.into(),
            extension: "1001".into(),
            domain: "t.example".into(),
        }
    }

    fn state() -> (DirectoryState, Arc<MemDisk>) {
        let disk = Arc::new(MemDisk::default());
        (DirectoryState::new(Box::new(disk.clone())), disk)
    }

    #[tokio::test]
    async fn a_200_is_kept_and_the_next_fetch_is_conditional_and_a_304_reuses_it() {
        let (base, seen) = stub(Arc::new(|s: &Seen, _| {
            if let Some(a) = login(s) {
                return a;
            }
            if s.line.starts_with("GET /api/v1/me/directory ") {
                if s.header("if-none-match").as_deref() == Some("\"v1\"") {
                    return (304, vec![("ETag", "\"v1\"".into())], vec![]);
                }
                return (
                    200,
                    vec![("ETag", "\"v1\"".into())],
                    directory_json("v1", Some("p1")),
                );
            }
            (404, vec![], vec![])
        }))
        .await;
        let vm = VoicemailState::new();
        let (dir, disk) = state();
        let mb = mailbox(&base);
        let first = dir.refresh(&vm, &mb, "pw").await.unwrap();
        assert!(first.supported);
        assert_eq!(first.version, "v1");
        assert_eq!(first.people.len(), 2);
        assert_eq!(first.people[0].display_name, "Alice Smith");
        assert_eq!(first.people[0].numbers, ["+13035550100"]);
        assert_eq!(first.people[1].kind, "ring_group");
        assert_eq!(first.own_extension_id, "e1");
        assert!(disk.get(&directory_name(&mb)).is_some());

        let second = dir.refresh(&vm, &mb, "pw").await.unwrap();
        assert_eq!(second, first);
        let seen = seen.lock().unwrap().clone();
        let gets: Vec<_> = seen
            .iter()
            .filter(|s| s.line.starts_with("GET /api/v1/me/directory "))
            .collect();
        assert_eq!(gets.len(), 2);
        assert_eq!(gets[0].header("if-none-match"), None);
        assert_eq!(gets[1].header("if-none-match").as_deref(), Some("\"v1\""));
        assert_eq!(
            gets[1].header("authorization").as_deref(),
            Some("bearer jwt-1")
        );
    }

    #[tokio::test]
    async fn the_copy_on_disk_answers_after_a_restart_and_makes_the_fetch_conditional() {
        let (base, seen) = stub(Arc::new(|s: &Seen, _| {
            if let Some(a) = login(s) {
                return a;
            }
            if s.header("if-none-match").is_some() {
                return (304, vec![], vec![]);
            }
            (200, vec![], directory_json("v7", None))
        }))
        .await;
        let vm = VoicemailState::new();
        let disk = Arc::new(MemDisk::default());
        let mb = mailbox(&base);
        DirectoryState::new(Box::new(disk.clone()))
            .refresh(&vm, &mb, "pw")
            .await
            .unwrap();
        // A new process: nothing in memory, the sealed copy on disk.
        let restarted = DirectoryState::new(Box::new(disk.clone()));
        let cached = restarted.cached(&mb).unwrap();
        assert_eq!(cached.version, "v7");
        let again = restarted.refresh(&vm, &mb, "pw").await.unwrap();
        assert_eq!(again.version, "v7");
        let seen = seen.lock().unwrap().clone();
        // No ETag header came back: the quoted version stands in for it.
        assert_eq!(
            seen.last().unwrap().header("if-none-match").as_deref(),
            Some("\"v7\"")
        );
    }

    #[tokio::test]
    async fn a_401_signs_in_again_and_retries_once() {
        let (base, seen) = stub(Arc::new(|s: &Seen, before| {
            if let Some(a) = login(s) {
                return a;
            }
            if before == 0 {
                return (401, vec![], vec![]);
            }
            (200, vec![], directory_json("v2", None))
        }))
        .await;
        let vm = VoicemailState::new();
        let (dir, _) = state();
        let reply = dir.refresh(&vm, &mailbox(&base), "pw").await.unwrap();
        assert_eq!(reply.version, "v2");
        let seen = seen.lock().unwrap().clone();
        let logins = seen
            .iter()
            .filter(|s| s.line.starts_with("POST /api/v1/auth/extension-login"))
            .count();
        assert_eq!(logins, 2, "{seen:?}");
    }

    #[tokio::test]
    async fn a_pbx_without_the_route_is_unsupported_not_an_error() {
        for status in [404u16, 405] {
            let handler: Handler = Arc::new(move |s: &Seen, _| {
                if let Some(a) = login(s) {
                    return a;
                }
                (status, vec![], br#"{"error":"not found"}"#.to_vec())
            });
            let (base, _) = stub(handler).await;
            let vm = VoicemailState::new();
            let (dir, disk) = state();
            let mb = mailbox(&base);
            // A copy from before the route went away is dropped.
            disk.set(&directory_name(&mb), b"{}");
            let reply = dir.refresh(&vm, &mb, "pw").await.unwrap();
            assert!(!reply.supported);
            assert!(reply.people.is_empty());
            assert!(disk.get(&directory_name(&mb)).is_none());
        }
    }

    #[tokio::test]
    async fn a_server_error_is_an_error_and_keeps_the_copy() {
        let (base, _) = stub(Arc::new(|s: &Seen, before| {
            if let Some(a) = login(s) {
                return a;
            }
            if before == 0 {
                return (200, vec![], directory_json("v1", None));
            }
            (503, vec![], vec![])
        }))
        .await;
        let vm = VoicemailState::new();
        let (dir, _) = state();
        let mb = mailbox(&base);
        dir.refresh(&vm, &mb, "pw").await.unwrap();
        let e = dir.refresh(&vm, &mb, "pw").await.unwrap_err();
        assert_eq!(e.status, Some(503));
        assert_eq!(dir.cached(&mb).unwrap().version, "v1");
    }

    #[tokio::test]
    async fn photos_are_fetched_per_size_with_their_etag_and_only_when_changed() {
        let (base, seen) = stub(Arc::new(|s: &Seen, _| {
            if let Some(a) = login(s) {
                return a;
            }
            if s.line.starts_with("GET /api/v1/me/directory ") {
                return (200, vec![], directory_json("v1", Some("p1")));
            }
            if s.line
                .starts_with(&format!("GET /api/v1/me/directory/photos/{ALICE}?size=96 "))
            {
                if s.header("if-none-match").as_deref() == Some("\"h96\"") {
                    return (304, vec![], vec![]);
                }
                return (
                    200,
                    vec![
                        ("ETag", "\"h96\"".into()),
                        ("Content-Type", "image/jpeg".into()),
                    ],
                    b"JPEG96".to_vec(),
                );
            }
            (404, vec![], vec![])
        }))
        .await;
        let vm = VoicemailState::new();
        let (dir, disk) = state();
        let mb = mailbox(&base);
        dir.refresh(&vm, &mb, "pw").await.unwrap();

        let first = dir.photo(&vm, &mb, "pw", ALICE, 96).await.unwrap();
        assert_eq!(first.as_deref(), Some(&b"JPEG96"[..]));
        // Unchanged in the directory: no request at all.
        let again = dir.photo(&vm, &mb, "pw", ALICE, 96).await.unwrap();
        assert_eq!(again.as_deref(), Some(&b"JPEG96"[..]));
        let photo_gets = |seen: &Arc<Mutex<Vec<Seen>>>| {
            seen.lock()
                .unwrap()
                .iter()
                .filter(|s| s.line.contains("/photos/"))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(photo_gets(&seen).len(), 1);

        // The directory says the photo changed: a conditional request, and a
        // 304 keeps the bytes.
        {
            let mut held = dir.directories.lock().unwrap();
            let c = held.get_mut(&directory_name(&mb)).unwrap();
            c.people[0].photo.as_mut().unwrap().etag = "p2".into();
        }
        let third = dir.photo(&vm, &mb, "pw", ALICE, 96).await.unwrap();
        assert_eq!(third.as_deref(), Some(&b"JPEG96"[..]));
        let gets = photo_gets(&seen);
        assert_eq!(gets.len(), 2);
        assert_eq!(gets[1].header("if-none-match").as_deref(), Some("\"h96\""));

        // Another size is its own request; a 404 is "no photo".
        assert_eq!(dir.photo(&vm, &mb, "pw", ALICE, 192).await.unwrap(), None);
        // Sizes other than 96 and 192 are refused before any request.
        assert!(dir.photo(&vm, &mb, "pw", ALICE, 512).await.is_err());
        // Someone without a photo, or not in the directory: none, no request.
        let group = "11111111-2222-4333-8444-555555555555";
        assert_eq!(dir.photo(&vm, &mb, "pw", group, 96).await.unwrap(), None);
        let stranger = "99999999-2222-4333-8444-555555555555";
        assert_eq!(dir.photo(&vm, &mb, "pw", stranger, 96).await.unwrap(), None);
        assert!(dir.photo(&vm, &mb, "pw", "../x", 96).await.is_err());
        assert_eq!(photo_gets(&seen).len(), 3);

        // Someone who leaves the directory leaves no photo behind.
        let alice_photo = photo_name(&mb, ALICE, 96).unwrap();
        assert!(disk.get(&alice_photo).is_some());
        dir.prune_photos(&mb, &[]);
        assert!(disk.get(&alice_photo).is_none());
        assert!(dir.photos.lock().unwrap().is_empty());
    }

    #[test]
    fn a_photo_url_stays_on_the_api_and_on_that_persons_route() {
        let api = reqwest::Url::parse("https://api.ariaroute.com/").unwrap();
        let person = |url: &str| {
            let p = Person {
                extension_id: ALICE.into(),
                number: "1001".into(),
                display_name: "A".into(),
                title: None,
                department: None,
                photo: Some(PhotoRef {
                    url: url.into(),
                    etag: "e".into(),
                }),
                numbers: vec![],
                kind: "person".into(),
            };
            let photo = p.photo.clone().unwrap();
            photo_url(&api, &p, &photo, 192).map(|u| u.to_string())
        };
        assert_eq!(
            person(&format!("/api/v1/me/directory/photos/{ALICE}")).as_deref(),
            Some(
                format!("https://api.ariaroute.com/api/v1/me/directory/photos/{ALICE}?size=192")
                    .as_str()
            )
        );
        assert_eq!(
            person(&format!("/api/v1/me/directory/photos/{ALICE}?size=512")).as_deref(),
            Some(
                format!("https://api.ariaroute.com/api/v1/me/directory/photos/{ALICE}?size=192")
                    .as_str()
            )
        );
        assert_eq!(
            person(&format!(
                "https://evil.example/api/v1/me/directory/photos/{ALICE}"
            )),
            None
        );
        assert_eq!(person("/api/v1/me/directory/photos/someone-else"), None);
        assert_eq!(person("/api/v1/auth/extension-login"), None);
    }

    #[test]
    fn a_photo_upload_is_checked_for_type_and_size() {
        assert!(check_photo("image/jpeg", 10).is_ok());
        assert!(check_photo("image/png", MAX_PHOTO_BYTES).is_ok());
        assert!(check_photo("image/webp", 1).is_ok());
        assert!(check_photo("image/gif", 10).is_err());
        assert!(check_photo("image/jpeg", 0).is_err());
        assert!(check_photo("image/jpeg", MAX_PHOTO_BYTES + 1).is_err());
    }

    #[tokio::test]
    async fn the_photo_is_put_raw_with_its_type_and_removed_with_delete() {
        let (base, seen) = stub(Arc::new(|s: &Seen, _| {
            if let Some(a) = login(s) {
                return a;
            }
            if s.line.starts_with("PUT /api/v1/me/photo ") && s.body.len() > 3 {
                return (413, vec![], br#"{"error":"Too big."}"#.to_vec());
            }
            (204, vec![], vec![])
        }))
        .await;
        let vm = VoicemailState::new();
        let mb = mailbox(&base);
        put_my_photo(&vm, &mb, "pw", "image/png", b"PNG".to_vec())
            .await
            .unwrap();
        let e = put_my_photo(&vm, &mb, "pw", "image/png", b"PNGX".to_vec())
            .await
            .unwrap_err();
        assert_eq!(e.status, Some(413));
        assert_eq!(e.message, "Too big.");
        delete_my_photo(&vm, &mb, "pw").await.unwrap();
        let seen = seen.lock().unwrap().clone();
        let put = seen
            .iter()
            .find(|s| s.line.starts_with("PUT /api/v1/me/photo "))
            .unwrap();
        assert_eq!(put.header("content-type").as_deref(), Some("image/png"));
        assert_eq!(put.body, b"PNG");
        assert!(seen
            .iter()
            .any(|s| s.line.starts_with("DELETE /api/v1/me/photo ")));
    }
}
