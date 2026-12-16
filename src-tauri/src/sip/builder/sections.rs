//! One audio stream per dialog. RTP payload numbers, SDES keys, directions
//! and connection overrides belong to their own media description. Preserve
//! every other m-line's position in the answer (RFC 3264 section 6).

use super::Direction;

pub(in crate::sip) struct Stream<'a> {
    pub text: &'a str,
    pub kind: &'a str,
    pub port: u16,
    pub profile: &'a str,
    formats: Vec<&'a str>,
    pub mid: Option<&'a str>,
}

impl<'a> Stream<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let mut fields = text
            .lines()
            .next()?
            .trim()
            .strip_prefix("m=")?
            .split_ascii_whitespace();
        let kind = fields.next()?;
        let port = fields.next()?.split('/').next()?.parse().ok()?;
        let profile = fields.next()?;
        let formats: Vec<_> = fields.collect();
        // A declined stream echoes three tokens and an optional stream ID.
        // Refuse malformed fields before any answer or media is created.
        if [kind, profile, *formats.first()?]
            .iter()
            .any(|t| !t.bytes().all(|b| b.is_ascii_graphic()))
        {
            return None;
        }
        let mut mids = text.lines().filter_map(|l| l.trim().strip_prefix("a=mid:"));
        let mid = mids.next();
        if mids.next().is_some()
            || mid.is_some_and(|value| {
                value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic())
            })
        {
            return None;
        }
        Some(Self {
            text,
            kind,
            port,
            profile,
            formats,
            mid,
        })
    }

    pub fn payloads(&self) -> impl Iterator<Item = u8> + '_ {
        self.formats
            .iter()
            .filter_map(|p| p.parse::<u8>().ok())
            .filter(|&p| p < 128)
    }

    /// An SDES tag identifies one proposal within this stream (RFC 4568).
    /// The peer's key is for decryption only. Answers echo the tag and
    /// suite with a fresh local key.
    pub fn sdes(&self) -> Option<(&str, String)> {
        use base64::Engine;
        self.text.lines().map(str::trim).find_map(|line| {
            let tag = line
                .strip_prefix("a=crypto:")?
                .split_ascii_whitespace()
                .next()?;
            if tag.len() > 9
                || !tag.bytes().all(|b| b.is_ascii_digit())
                || (tag.len() > 1 && tag.starts_with('0'))
            {
                return None;
            }
            let key = crate::sip::srtp::parse_sdp_crypto(line)?;
            // AES_CM_128_HMAC_SHA1_80 requires a 16-byte key and 14-byte salt.
            // Fail before any media starts, including early media.
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&key)
                .ok()?;
            (bytes.len() == 30).then_some((tag, key))
        })
    }

    fn decline(&self, out: &mut String) {
        out.push_str(&format!(
            "m={} 0 {} {}\r\n",
            self.kind, self.profile, self.formats[0]
        ));
    }
}

pub(in crate::sip) struct AudioSdp<'a> {
    pub session: &'a str,
    pub streams: Vec<Stream<'a>>,
    selected: usize,
}

impl<'a> AudioSdp<'a> {
    pub fn parse(sdp: &'a str) -> Option<Self> {
        let mut offsets = Vec::new();
        let mut pos = 0;
        for line in sdp.split_inclusive('\n') {
            if line.trim_start().starts_with("m=") {
                offsets.push(pos);
            }
            pos += line.len();
        }
        let session = &sdp[..*offsets.first()?];
        offsets.push(sdp.len());
        let streams = offsets
            .windows(2)
            .map(|range| Stream::parse(&sdp[range[0]..range[1]]))
            .collect::<Option<Vec<_>>>()?;
        let mut mids = std::collections::HashSet::new();
        if streams
            .iter()
            .filter_map(|s| s.mid)
            .any(|mid| !mids.insert(mid))
        {
            return None;
        }
        let selected = streams
            .iter()
            .position(|s| s.kind == "audio" && s.port != 0)?;
        // No DTLS, multiplexing or feedback profile is negotiated here.
        if !matches!(streams[selected].profile, "RTP/AVP" | "RTP/SAVP") {
            return None;
        }
        Some(Self {
            session,
            streams,
            selected,
        })
    }

    pub fn audio(&self) -> &Stream<'a> {
        &self.streams[self.selected]
    }

    pub fn connection(&self) -> Option<(String, u16)> {
        self.connection_for(self.audio())
    }

    pub fn connection_for(&self, stream: &Stream<'_>) -> Option<(String, u16)> {
        let line = stream
            .text
            .lines()
            .chain(self.session.lines())
            .map(str::trim)
            .find(|line| line.starts_with("c="))?;
        // An unsupported media-level override must not fall through to the
        // session address, which may be a different participant altogether.
        let ip = line
            .strip_prefix("c=IN IP4 ")?
            .trim()
            .parse::<std::net::Ipv4Addr>()
            .ok()?;
        Some((ip.to_string(), stream.port))
    }

    pub fn direction(&self) -> Direction {
        self.direction_for(self.audio())
    }

    pub fn direction_for(&self, stream: &Stream<'_>) -> Direction {
        stream
            .text
            .lines()
            .chain(self.session.lines())
            .find_map(|line| match line.trim() {
                "a=sendrecv" => Some(Direction::SendRecv),
                "a=sendonly" => Some(Direction::SendOnly),
                "a=recvonly" => Some(Direction::RecvOnly),
                "a=inactive" => Some(Direction::Inactive),
                _ => None,
            })
            .unwrap_or_else(|| {
                if self
                    .connection_for(stream)
                    .is_some_and(|(ip, _)| ip == "0.0.0.0")
                {
                    Direction::SendOnly
                } else {
                    Direction::SendRecv
                }
            })
    }

    pub fn append_answer(&self, out: &mut String, audio: &str, video: Option<&(usize, String)>) {
        for (idx, section) in self.streams.iter().enumerate() {
            if idx == self.selected {
                out.push_str(audio);
            } else if let Some((_, answer)) =
                video.filter(|(index, _)| *index == idx && section.kind == "video")
            {
                out.push_str(answer);
            } else {
                section.decline(out);
            }
            if let Some(mid) = section.mid {
                out.push_str(&format!("a=mid:{mid}\r\n"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    const KEY: &str = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFB";
    const LOCAL: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJC";

    #[test]
    fn mixed_media_sdes_key_tag_and_mid_belong_to_the_audio_stream() {
        let offer = format!(
            "v=0\r\nc=IN IP4 192.0.2.1\r\na=sendonly\r\n\
             m=video 5100 RTP/SAVP 110\r\na=mid:camera\r\na=rtpmap:110 H264/90000\r\n\
             a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:{LOCAL}\r\na=inactive\r\n\
             m=audio 4200 RTP/SAVP 110 120\r\na=mid:voice\r\nc=IN IP4 192.0.2.2\r\n\
             a=rtpmap:110 opus/48000/2\r\na=rtpmap:120 telephone-event/48000\r\n\
             a=crypto:7 AES_CM_128_HMAC_SHA1_80 inline:{KEY}\r\n\
             m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:data\r\nc=IN IP4 192.0.2.3\r\n"
        );
        assert_eq!(
            parse_sdp_connection(&offer),
            Some(("192.0.2.2".into(), 4200))
        );
        assert_eq!(parse_sdp_crypto(&offer).as_deref(), Some(KEY));
        assert_eq!(parse_telephone_event(&offer, 48000), Some((120, 48000)));
        assert_eq!(offer_direction(&offer), Direction::SendOnly);
        assert!(refuse_incoming_offer(&offer, SrtpMode::Required).is_none());
        let answer = build_sdp_answer_srtp(&offer, "192.0.2.4".into(), 3000, Some(LOCAL)).unwrap();
        assert!(answer.contains(
            "m=video 0 RTP/SAVP 110\r\na=mid:camera\r\nm=audio 3000 RTP/SAVP 110 120\r\n"
        ));
        assert!(answer.contains("a=recvonly\r\n"));
        assert!(answer.contains(&format!(
            "a=crypto:7 AES_CM_128_HMAC_SHA1_80 inline:{LOCAL}\r\n"
        )));
        assert_eq!(answer.matches("a=crypto:").count(), 1);
        assert!(!answer.contains(KEY));
        assert!(answer.ends_with(
            "a=mid:voice\r\nm=application 0 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:data\r\n"
        ));
    }

    #[test]
    fn mixed_media_ignores_disabled_audio_and_rejects_other_streams_in_order() {
        let offer = "v=0\nc=IN IP4 192.0.2.1\nm=audio 0 RTP/SAVP 100\na=inactive\n\
                     m=video 4000 RTP/SAVP 111\na=rtpmap:111 H264/90000\n\
                     m=audio 4100 RTP/AVP 8\na=rtpmap:125 telephone-event/8000\n\
                     m=audio 4200 RTP/SAVP 0 110\na=rtpmap:110 telephone-event/8000\n\
                     c=IN IP4 0.0.0.0\n";
        assert!(!sdp_offers_savp(offer));
        assert_eq!(
            parse_sdp_connection(offer),
            Some(("192.0.2.1".into(), 4100))
        );
        assert_eq!(parse_telephone_event(offer, 8000), None);
        assert_eq!(offer_direction(offer), Direction::SendRecv);
        let answer = build_sdp_answer(offer, "192.0.2.5".into(), 3200).unwrap();
        assert_eq!(
            answer
                .lines()
                .filter(|l| l.starts_with("m="))
                .collect::<Vec<_>>(),
            [
                "m=audio 0 RTP/SAVP 100",
                "m=video 0 RTP/SAVP 111",
                "m=audio 3200 RTP/AVP 8",
                "m=audio 0 RTP/SAVP 0"
            ]
        );
    }

    #[test]
    fn mixed_media_rejects_malformed_or_unsupported_streams_and_invalid_sdes() {
        for offer in [
            "m=audio 0 RTP/AVP 0\nm=video 5200 RTP/AVP 111",
            "m=audio 4500 UDP/TLS/RTP/SAVPF 111",
            "m=video 4100 RTP/AVP\nm=audio 4200 RTP/AVP 0",
            "m=audio 4500 RTP/SAVP 0\na=crypto:4 AES_CM_128_HMAC_SHA1_80 inline:AAAA",
            "m=audio 4500 RTP/SAVP 0\na=crypto:4 AES_CM_128_HMAC_SHA1_80 inline:bad!",
            "m=video 4100 RTP/AVP 110\na=mid:a\nm=audio 4200 RTP/AVP 0\na=mid:a",
            "m=audio 4200 RTP/AVP 0\na=mid:a b",
            "m=video 4100 RTP/AVP 110\na=mid:bad\rX-Test\nm=audio 4200 RTP/AVP 0",
        ] {
            assert!(
                refuse_incoming_offer(offer, SrtpMode::Disabled).is_some(),
                "{offer}"
            );
            assert!(
                build_sdp_answer(offer, "192.0.2.5".into(), 3200).is_none(),
                "{offer}"
            );
        }
        assert!(refuse_incoming_offer("", SrtpMode::Disabled).is_none());
        assert!(
            parse_sdp_connection("c=IN IP4 192.0.2.1\nm=audio 123 RTP/AVP 0\nc=IN IP6 ::1")
                .is_none()
        );
    }
}
