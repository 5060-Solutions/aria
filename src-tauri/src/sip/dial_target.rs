//! The subset of SIP addresses accepted in the dialer (src/utils/dialTarget.ts).
//! Build the request URI from the validated pieces. The general SIP parser
//! can stop early on dotted users or bracketed IPv6 addresses, which changes
//! the request line and can invalidate the proxy's digest challenge.

use std::net::{Ipv4Addr, Ipv6Addr};

fn valid_user(user: &str) -> bool {
    if user.is_empty() || !user.is_ascii() {
        return false;
    }
    let mut chars = user.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let Some(hi) = chars.next().and_then(|c| c.to_digit(16)) else {
                return false;
            };
            let Some(lo) = chars.next().and_then(|c| c.to_digit(16)) else {
                return false;
            };
            if matches!(hi * 16 + lo, 0..=31 | 127) {
                return false;
            }
        } else if !c.is_ascii_alphanumeric() && !"!$&'()*+,._~=-".contains(c) {
            return false;
        }
    }
    true
}

fn valid_host(host: &str) -> bool {
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return ip.parse::<Ipv6Addr>().is_ok();
    }
    if host.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return host.parse::<Ipv4Addr>().is_ok();
    }
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

pub(crate) fn parse(target: &str) -> Option<rsip::Uri> {
    if target.len() > 2048 {
        return None;
    }
    let (user, rest) = target.split_once('@')?;
    let (scheme, user) = match user.split_once(':') {
        Some((s, u)) if s.eq_ignore_ascii_case("sip") => (rsip::Scheme::Sip, u),
        Some((s, u)) if s.eq_ignore_ascii_case("sips") => (rsip::Scheme::Sips, u),
        None => (rsip::Scheme::Sip, user),
        _ => return None,
    };
    if !valid_user(user) {
        return None;
    }

    let mut parts = rest.split(';');
    let authority = parts.next()?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => {
            if port.starts_with('0') || port.len() > 5 || !port.bytes().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
            (host, Some(port.into()))
        }
        _ => (authority, None),
    };
    if !valid_host(host) {
        return None;
    }

    let mut params = Vec::new();
    let (mut transport, mut user_param) = (false, false);
    for param in parts {
        match param.to_ascii_lowercase().as_str() {
            "transport=udp" if scheme == rsip::Scheme::Sips => return None,
            "transport=udp" | "transport=tcp" | "transport=tls" if !transport => transport = true,
            "user=phone" | "user=ip" if !user_param => user_param = true,
            _ => return None,
        }
        // Keep the exact parameter spelling in both the request and digest.
        let (key, value) = param.split_once('=')?;
        params.push(rsip::Param::Other(key.into(), Some(value.into())));
    }
    Some(rsip::Uri {
        scheme: Some(scheme),
        auth: Some(rsip::Auth {
            user: user.to_owned(),
            password: None,
        }),
        host_with_port: rsip::HostWithPort {
            host: rsip::Domain::from(host).into(),
            port,
        },
        params,
        ..Default::default()
    })
}

/// Camera calls and the direct route are never emergency routes or
/// feature-code handlers. Only operate on a previously parsed destination.
pub(super) fn validate_peer(parsed: &rsip::Uri) -> Result<(), String> {
    let user = parsed.user().ok_or("Missing SIP user")?;
    // An escaped digit must not get an emergency or feature code past
    // this check. The parser already verified each percent escape.
    let mut digits = String::new();
    let mut chars = user.bytes();
    while let Some(byte) = chars.next() {
        let ch = if byte == b'%' {
            let hi = (chars.next().unwrap() as char).to_digit(16).unwrap();
            let lo = (chars.next().unwrap() as char).to_digit(16).unwrap();
            (hi * 16 + lo) as u8 as char
        } else {
            byte as char
        };
        if matches!(ch, '*' | '#') {
            return Err("Feature codes require the provider".into());
        }
        if !"+().- ".contains(ch) {
            digits.push(ch);
        }
    }
    if super::emergency::is_emergency(&digits) {
        return Err("Emergency calls require the provider".into());
    }

    Ok(())
}

pub(crate) fn video_target(uri: &str) -> bool {
    parse(uri).is_some_and(|peer| validate_peer(&peer).is_ok())
}
