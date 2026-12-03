//! Serves a recording to the webview's audio element, decrypted a range at a
//! time.
//!
//! Playback used to decrypt the whole call into one buffer and send it over
//! IPC, which for an hour-long call is 100 to 230 MB held several times over.
//! The audio element instead asks a custom URI scheme for byte ranges (it
//! already does this for any seekable media), and each answer decrypts only
//! the chunks it overlaps. Nothing is cached and nothing is written out: the
//! memory in use is one response, never the recording.

use crate::at_rest::{AtRest, AtRestError, Code};
use std::path::Path;

/// The scheme the webview loads recordings from (`convertFileSrc(path, SCHEME)`).
pub const SCHEME: &str = "aria-rec";

/// The most one response carries. An open-ended range (`bytes=0-`, which is
/// how an audio element starts) gets this much and asks again for the rest.
pub const MAX_SLICE: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Span {
    /// Bytes `start..=end`.
    Bytes(u64, u64),
    /// Nothing in the file is in the requested range.
    Unsatisfiable,
}

/// Which bytes a `Range` header asks for, capped at [`MAX_SLICE`]. No header,
/// or one that is not a single `bytes` range, is treated as "from the start":
/// the answer is still a slice, so an unranged request cannot pull the whole
/// recording into memory.
pub fn parse_range(header: Option<&str>, total: u64) -> Span {
    let cap = MAX_SLICE as u64;
    let spec = header
        .and_then(|h| h.trim().strip_prefix("bytes="))
        .filter(|s| !s.contains(','));
    let (start, end) = match spec.and_then(|s| s.split_once('-')) {
        // Suffix range: the last n bytes.
        Some(("", n)) => match n.trim().parse::<u64>() {
            Ok(n) if n > 0 => (total.saturating_sub(n), total.saturating_sub(1)),
            _ => return Span::Unsatisfiable,
        },
        Some((a, b)) => match a.trim().parse::<u64>() {
            Ok(a) => {
                let b = b.trim().parse::<u64>().unwrap_or(u64::MAX);
                (a, b.max(a))
            }
            Err(_) => (0, u64::MAX),
        },
        None => (0, u64::MAX),
    };
    if total == 0 || start >= total {
        return Span::Unsatisfiable;
    }
    let end = end.min(total - 1).min(start.saturating_add(cap - 1));
    Span::Bytes(start, end)
}

pub struct Served {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

fn failure(status: u16, e: &AtRestError) -> Served {
    Served {
        status,
        headers: vec![("Content-Type", "text/plain".to_string())],
        body: e.message.clone().into_bytes(),
    }
}

/// Answer a request for (part of) the recording at `path`, which the caller
/// has already confined to the recordings folder.
pub fn serve(at_rest: Option<&AtRest>, path: &Path, range: Option<&str>) -> Served {
    let opened = match at_rest {
        Some(a) => a.open_recording(path),
        None => crate::at_rest::open_plain(path),
    };
    let mut reader = match opened {
        Ok(r) => r,
        Err(e) => {
            let status = match e.code {
                Code::KeyUnavailable | Code::KeyLost => 503,
                Code::Corrupt => 422,
                Code::Io => 404,
            };
            return failure(status, &e);
        }
    };
    let total = reader.len();
    let mut headers = vec![
        ("Content-Type", "audio/wav".to_string()),
        ("Accept-Ranges", "bytes".to_string()),
    ];
    match parse_range(range, total) {
        Span::Unsatisfiable => {
            headers.push(("Content-Range", format!("bytes */{total}")));
            Served {
                status: 416,
                headers,
                body: Vec::new(),
            }
        }
        Span::Bytes(start, end) => match reader.read_range(start, (end - start + 1) as usize) {
            Ok(body) => {
                headers.push(("Content-Range", format!("bytes {start}-{end}/{total}")));
                Served {
                    status: 206,
                    headers,
                    body,
                }
            }
            Err(e) => failure(if e.code == Code::Corrupt { 422 } else { 500 }, &e),
        },
    }
}

/// Decode `%XX` escapes. `None` when the result is not UTF-8 or an escape is
/// malformed.
pub fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file path a request names. `convertFileSrc` puts the whole path,
/// percent-encoded, after a single `/`.
pub fn requested_path(uri_path: &str) -> Option<String> {
    percent_decode(uri_path.strip_prefix('/')?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::at_rest::tests::{FakeVault, TempDir};

    #[test]
    fn ranges_are_parsed_and_capped() {
        assert_eq!(parse_range(Some("bytes=10-19"), 100), Span::Bytes(10, 19));
        assert_eq!(parse_range(Some("bytes=90-"), 100), Span::Bytes(90, 99));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Span::Bytes(90, 99));
        assert_eq!(parse_range(Some("bytes=0-1000"), 100), Span::Bytes(0, 99));
        // Open-ended on a long file is one slice, not the rest of the file.
        let total = 10 * MAX_SLICE as u64;
        assert_eq!(
            parse_range(Some("bytes=0-"), total),
            Span::Bytes(0, MAX_SLICE as u64 - 1)
        );
        assert_eq!(
            parse_range(None, total),
            Span::Bytes(0, MAX_SLICE as u64 - 1)
        );
        assert_eq!(parse_range(Some("bytes=100-"), 100), Span::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Span::Unsatisfiable);
    }

    #[test]
    fn paths_are_decoded_from_the_uri() {
        assert_eq!(
            requested_path("/%2FUsers%2Fa%20b%2Fc.wav").as_deref(),
            Some("/Users/a b/c.wav")
        );
        assert_eq!(requested_path("/%zz"), None);
        assert_eq!(requested_path("no-slash"), None);
    }

    #[test]
    fn a_sealed_recording_is_served_in_ranges_that_add_up_to_the_audio() {
        let dir = TempDir::new();
        let at_rest = AtRest::new(Box::new(FakeVault::default()), dir.path());
        let path = dir.path().join("call.wav");
        // Several chunks and a ragged tail.
        let audio: Vec<u8> = (0..(3 * 64 * 1024 + 123))
            .map(|i| (i % 253) as u8)
            .collect();
        std::fs::write(&path, &audio).unwrap();
        at_rest.protect_recording(&path).unwrap();

        let mut got = Vec::new();
        let mut at = 0_u64;
        loop {
            let header = format!("bytes={at}-");
            let r = serve(Some(&at_rest), &path, Some(&header));
            if r.status == 416 {
                break;
            }
            assert_eq!(r.status, 206);
            assert!(r.body.len() <= MAX_SLICE);
            at += r.body.len() as u64;
            got.extend_from_slice(&r.body);
        }
        assert_eq!(got, audio);
    }

    #[test]
    fn a_missing_key_is_a_503_not_audio() {
        let dir = TempDir::new();
        let vault = FakeVault::default();
        let at_rest = AtRest::new(Box::new(vault.clone()), dir.path());
        let path = dir.path().join("call.wav");
        std::fs::write(&path, vec![1_u8; 1000]).unwrap();
        at_rest.protect_recording(&path).unwrap();
        vault.lose_key();
        let at_rest = AtRest::new(Box::new(vault), dir.path());
        assert_eq!(serve(Some(&at_rest), &path, Some("bytes=0-")).status, 503);
    }
}
