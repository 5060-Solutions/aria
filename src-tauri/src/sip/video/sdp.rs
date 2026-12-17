//! Video occupies its own SDP section and socket pair. Failure to negotiate a
//! camera never changes the selected audio payload, address, direction or key.
use super::{Capabilities, Codec};
use crate::sip::builder::{
    sections::{AudioSdp, Stream},
    Direction,
};
use std::net::{Ipv4Addr, SocketAddr};
use zeroize::Zeroizing;

const H264_PARAMS: &str = "packetization-mode=1;profile-level-id=42e01f;level-asymmetry-allowed=1";

/// Negotiation is deliberately not Debug or Serialize. It holds SDES secrets.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Remote {
    pub index: usize,
    pub address: SocketAddr,
    pub codec: Codec,
    pub pt: u8,
    pub direction: Direction,
    pub pli: bool,
    pub key: Option<Zeroizing<String>>,
    pub tag: String,
    pub parameter_sets: Vec<u8>,
    pub asymmetric: bool,
}

impl Remote {
    pub(super) fn compatible(&self, other: &Self) -> bool {
        self.address == other.address
            && self.codec == other.codec
            && self.pt == other.pt
            && self.key == other.key
            && self.index == other.index
            && self.pli == other.pli
            && self.parameter_sets == other.parameter_sets
            && self.asymmetric == other.asymmetric
    }
}

impl Codec {
    pub(super) fn default_pt(self) -> u8 {
        match self {
            Self::H264 => 102,
            Self::Vp8 => 96,
        }
    }

    fn rtpmap(self) -> &'static str {
        match self {
            Self::H264 => "H264/90000",
            Self::Vp8 => "VP8/90000",
        }
    }

    fn describe(self, pt: u8, asymmetry: bool, pli: bool) -> String {
        let mut out = format!("a=rtpmap:{pt} {}\r\n", self.rtpmap());
        if self == Self::H264 {
            out.push_str(&format!("a=fmtp:{pt} {H264_PARAMS}\r\n"));
            if !asymmetry {
                out = out.replace("level-asymmetry-allowed=1", "level-asymmetry-allowed=0");
            }
        }
        if pli {
            out.push_str(&format!("a=rtcp-fb:{pt} nack pli\r\n"));
        }
        out
    }
}

pub(super) fn offer(port: u16, caps: Capabilities, key: Option<&str>) -> String {
    let profile = if key.is_some() { "RTP/SAVP" } else { "RTP/AVP" };
    let mut out = format!("m=video {port} {profile}");
    for codec in caps.codecs() {
        out.push_str(&format!(" {}", codec.default_pt()));
    }
    out.push_str("\r\n");
    for codec in caps.codecs() {
        out.push_str(&codec.describe(codec.default_pt(), true, true));
    }
    out.push_str("a=sendrecv\r\n");
    if let Some(key) = key {
        out.push_str(&format!(
            "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{key}\r\n"
        ));
    }
    out
}

pub(super) fn answer(port: u16, peer: &Remote, local_key: Option<&str>) -> String {
    let profile = if local_key.is_some() {
        "RTP/SAVP"
    } else {
        "RTP/AVP"
    };
    let mut out = format!("m=video {port} {profile} {}\r\n", peer.pt);
    out.push_str(&peer.codec.describe(peer.pt, peer.asymmetric, peer.pli));
    out.push_str(&format!("a={}\r\n", peer.direction.mirror().as_str()));
    if let Some(key) = local_key {
        out.push_str(&format!(
            "a=crypto:{} AES_CM_128_HMAC_SHA1_80 inline:{key}\r\n",
            peer.tag
        ));
    }
    out
}

/// 640x360 at 24 fps needs level 3.0. We signal 3.1, never claim support
/// for a decoder profile the application did not test. Parameter sets, if
/// provided, go into the decoder's Annex B keyframe, never into our answer.
fn h264(fmtp: &str) -> Option<(Vec<u8>, bool)> {
    use base64::Engine;
    let mut params = std::collections::HashMap::new();
    for part in fmtp.split(';').filter(|p| !p.trim().is_empty()) {
        let (name, value) = part.trim().split_once('=')?;
        if params
            .insert(name.trim().to_ascii_lowercase(), value.trim())
            .is_some()
        {
            return None;
        }
    }
    if params.get("packetization-mode") != Some(&"1") {
        return None;
    }
    let profile = params.get("profile-level-id").copied().unwrap_or("42e01f");
    let asymmetry = match params
        .get("level-asymmetry-allowed")
        .copied()
        .unwrap_or("0")
    {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    if !profile.is_ascii() || profile.len() != 6 {
        return None;
    }
    let profile_idc = u8::from_str_radix(&profile[..2], 16).ok()?;
    let constraints = u8::from_str_radix(&profile[2..4], 16).ok()?;
    let level = u8::from_str_radix(&profile[4..], 16).ok()?;
    if profile_idc != 66 || constraints & 0x4f != 0x40 || level != 31 {
        return None;
    }
    for (name, limit) in [("max-fs", 920), ("max-mbps", 22_080)] {
        if let Some(value) = params.get(name) {
            if value.parse::<u32>().ok()? < limit {
                return None;
            }
        }
    }
    let mut annex_b = Vec::new();
    if let Some(value) = params.get("sprop-parameter-sets") {
        if value.len() > 4096 {
            return None;
        }
        let mut sps = false;
        let mut pps = false;
        for item in value.split(',') {
            let nal = base64::engine::general_purpose::STANDARD
                .decode(item)
                .ok()?;
            if nal.len() < 2 || nal[0] & 0x80 != 0 || nal.windows(3).any(|v| v == [0, 0, 1]) {
                return None;
            }
            match nal[0] & 31 {
                7 if nal.len() >= 5
                    && nal[1] == profile_idc
                    && nal[2] == constraints
                    && nal[3] <= level =>
                {
                    sps = true
                }
                8 => pps = true,
                _ => return None,
            }
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend(nal);
        }
        if !sps || !pps {
            return None;
        }
    }
    Some((annex_b, asymmetry))
}

fn attribute<'a>(stream: &'a Stream<'_>, name: &str, pt: u8) -> Option<Option<&'a str>> {
    let mut found = stream.text.lines().filter_map(|line| {
        let (id, value) = line
            .trim()
            .strip_prefix(name)?
            .split_once(char::is_whitespace)?;
        (id.parse::<u8>().ok()? == pt).then_some(value.trim())
    });
    let result = found.next();
    found.next().is_none().then_some(result)
}

fn payload(stream: &Stream<'_>, codec: Codec, pt: u8) -> Option<(Vec<u8>, bool)> {
    if !(96..=127).contains(&pt)
        || !attribute(stream, "a=rtpmap:", pt)??.eq_ignore_ascii_case(codec.rtpmap())
    {
        return None;
    }
    let fmtp = attribute(stream, "a=fmtp:", pt)?;
    match codec {
        Codec::H264 => h264(fmtp?),
        Codec::Vp8 => {
            if let Some(fmtp) = fmtp {
                for item in fmtp.split(';').filter(|item| !item.trim().is_empty()) {
                    let (key, value) = item.trim().split_once('=')?;
                    if (key == "max-fs" && value.parse::<u32>().ok()? < 920)
                        || (key == "max-fr" && value.parse::<u32>().ok()? < 24)
                    {
                        return None;
                    }
                }
            }
            Some((Vec::new(), false))
        }
    }
}

/// A fresh outbound call offers audio then video. A re-INVITE keeps the
/// order of the established dialog. Never accept a new or moved m-line
/// in the answer, including an unexpected second active camera.
pub(super) struct Layout(Vec<Slot>);

struct Slot {
    kind: String,
    mid: Option<String>,
    active: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self(
            ["audio", "video"]
                .into_iter()
                .map(|kind| Slot {
                    kind: kind.to_owned(),
                    mid: None,
                    active: true,
                })
                .collect(),
        )
    }
}

impl Layout {
    pub(super) fn offered(sdp: &str) -> Option<Self> {
        let streams = AudioSdp::parse(sdp)?.streams;
        Some(Self(
            streams
                .iter()
                .map(|m| Slot {
                    kind: m.kind.to_owned(),
                    mid: m.mid.map(str::to_owned),
                    active: m.port != 0,
                })
                .collect(),
        ))
    }

    fn matches(&self, answer: &AudioSdp<'_>) -> bool {
        self.0.len() == answer.streams.len()
            && self.0.iter().zip(&answer.streams).all(|(slot, peer)| {
                slot.kind == peer.kind
                    && (slot.active || peer.port == 0)
                    && slot
                        .mid
                        .as_deref()
                        .zip(peer.mid)
                        .is_none_or(|(a, b)| a == b)
            })
    }
}

/// Both tracks use the selected audio security policy. Never accept plain
/// video alongside encrypted audio, share a key between tracks, or silently
/// change a payload number or profile in the answer to our offer.
pub(super) fn select(
    sdp: &str,
    caps: Capabilities,
    secure: bool,
    expected: Option<&Layout>,
) -> Option<Remote> {
    let parsed = AudioSdp::parse(sdp)?;
    let answering_our_offer = expected.is_some();
    if expected.is_some_and(|layout| !layout.matches(&parsed)) {
        return None;
    }
    if parsed
        .session
        .lines()
        .any(|l| l.trim().starts_with("a=group:BUNDLE") || l.trim().starts_with("a=crypto:"))
    {
        return None;
    }
    let (audio_ip, audio_port) = parsed.connection()?;
    let audio_key = parsed.audio().sdes().map(|(_, key)| key);
    if (parsed.audio().profile == "RTP/SAVP") != secure || (secure && audio_key.is_none()) {
        return None;
    }
    let (index, stream) = parsed
        .streams
        .iter()
        .enumerate()
        .find(|(_, m)| m.kind == "video" && m.port > 0)?;
    if stream.profile != if secure { "RTP/SAVP" } else { "RTP/AVP" } {
        return None;
    }
    // Ambiguous addresses or directions could send a camera somewhere
    // unexpected, or start a sender that the far end marked inactive.
    for scope in [stream.text, parsed.session] {
        if scope.lines().filter(|l| l.trim().starts_with("c=")).count() > 1
            || scope
                .lines()
                .map(str::trim)
                .filter(|line| {
                    matches!(
                        *line,
                        "a=sendrecv" | "a=sendonly" | "a=recvonly" | "a=inactive"
                    )
                })
                .count()
                > 1
        {
            return None;
        }
    }
    let (host, port) = parsed.connection_for(stream)?;
    let ip: Ipv4Addr = host.parse().ok()?;
    if ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || port == u16::MAX
        || (host == audio_ip && audio_port.abs_diff(port) < 2)
    {
        return None;
    }
    for line in stream
        .text
        .lines()
        .chain(parsed.session.lines())
        .map(str::trim)
    {
        if line.starts_with("a=rtcp-mux")
            || line == "a=bundle-only"
            || line.starts_with("a=fingerprint:")
        {
            return None;
        }
        if let Some(value) = line.strip_prefix("a=rtcp:") {
            if value != (port + 1).to_string() && value != format!("{} IN IP4 {ip}", port + 1) {
                return None;
            }
        }
    }
    let (tag, key) = if secure {
        let (tag, key) = stream.sdes()?;
        // This track supports one master key with no MKI, custom lifetime
        // or unencrypted-session option. Never ignore a keying constraint.
        let mut crypto = stream
            .text
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("a=crypto:"));
        if crypto.next()? != format!("a=crypto:{tag} AES_CM_128_HMAC_SHA1_80 inline:{key}")
            || crypto.next().is_some()
        {
            return None;
        }
        if (answering_our_offer && tag != "1") || audio_key.as_ref() == Some(&key) {
            return None;
        }
        (tag.to_owned(), Some(Zeroizing::new(key)))
    } else {
        if stream
            .text
            .lines()
            .any(|l| l.trim().starts_with("a=crypto:"))
        {
            return None;
        }
        (String::new(), None)
    };
    for codec in caps.codecs() {
        for pt in stream.payloads() {
            if answering_our_offer && pt != codec.default_pt() {
                continue;
            }
            let Some((parameter_sets, asymmetric)) = payload(stream, codec, pt) else {
                continue;
            };
            let pli = stream
                .text
                .lines()
                .filter_map(|line| line.trim().strip_prefix("a=rtcp-fb:"))
                .any(|fb| fb == format!("{pt} nack pli") || fb == "* nack pli");
            return Some(Remote {
                index,
                address: SocketAddr::new(ip.into(), port),
                codec,
                pt,
                direction: parsed.direction_for(stream),
                pli,
                key,
                tag,
                parameter_sets,
                asymmetric,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const BOTH: Capabilities = Capabilities {
        h264: true,
        vp8: true,
    };
    const VOICE: &str =
        "v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 4100 RTP/AVP 102\r\na=rtpmap:102 opus/48000/2\r\n";
    #[test]
    fn video_formats_and_direction_are_per_section_and_preserve_payloads() {
        let sdp = format!("{VOICE}m=video 4300 RTP/AVP 96 119\r\nc=IN IP4 127.0.0.2\r\na=recvonly\r\na=rtpmap:96 VP8/90000\r\na=rtpmap:119 H264/90000\r\na=fmtp:119 {H264_PARAMS}\r\na=rtcp-fb:119 nack pli\r\n");
        let v = select(&sdp, BOTH, false, None).unwrap();
        assert_eq!(
            (v.pt, v.codec, v.address.to_string()),
            (119, Codec::H264, "127.0.0.2:4300".into())
        );
        let a = answer(5100, &v, None);
        assert!(a.contains("m=video 5100 RTP/AVP 119\r\n"));
        assert!(a.contains("a=sendonly\r\n"));
        assert!(a.contains("a=rtcp-fb:119 nack pli"));
        assert_eq!(
            select(&sdp, BOTH, false, Some(&Layout::default()))
                .unwrap()
                .codec,
            Codec::Vp8
        );
    }

    #[test]
    fn no_unusable_camera_changes_the_audio_selection() {
        let offer = format!(
            "{VOICE}{}",
            offer(
                4300,
                Capabilities {
                    h264: true,
                    vp8: false
                },
                None
            )
        );
        assert_eq!(
            select(&offer, BOTH, false, Some(&Layout::default()))
                .unwrap()
                .pt,
            102
        );
        for wrong in [
            offer.replace("42e01f", "64001f"),
            offer.replace("42e01f", "42e016"),
            offer.replace("mode=1", "mode=0"),
            offer.replace("H264/90000", "H264/48000"),
            offer.replace("4300", "0"),
            offer.replace("4300", "4100"),
            format!("{offer}a=rtcp-mux\r\n"),
            format!("{offer}a=rtcp:5454\r\n"),
            format!("{offer}a=fmtp:102 {H264_PARAMS}\r\n"),
            offer.replace("42e01f", "42e01f;sprop-parameter-sets=bad!"),
            offer.replace("42e01f", "42e01f;max-fs=60"),
            offer.replace("v=0", "v=0\r\na=group:BUNDLE a v"),
        ] {
            assert!(
                select(&wrong, BOTH, false, Some(&Layout::default())).is_none(),
                "{wrong}"
            );
            assert_eq!(
                AudioSdp::parse(&wrong).unwrap().connection().unwrap().1,
                4100
            );
        }
    }

    #[test]
    fn video_sdes_is_independent_and_never_downgraded() {
        let audio = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFB";
        let video = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJC";
        let offer = format!(
            "{}a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{audio}\r\n{}",
            VOICE.replace("RTP/AVP", "RTP/SAVP"),
            offer(4300, BOTH, Some(video))
        );
        let peer = select(&offer, BOTH, true, Some(&Layout::default())).unwrap();
        assert_eq!(peer.key.unwrap().as_str(), video);
        for wrong in [
            offer.replace(video, audio),
            offer.replace(video, "invalid"),
            offer.replace(video, &format!("{video}|2^20|1:32")),
            offer.replace(video, &format!("{video}|2^20 UNENCRYPTED_SRTP")),
            offer.replace("4300 RTP/SAVP", "4300 RTP/AVP"),
        ] {
            assert!(select(&wrong, BOTH, true, Some(&Layout::default())).is_none());
        }
        assert!(select(&offer, BOTH, false, None).is_none());
    }
}
