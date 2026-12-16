//! An opt-in, single-dialog SIP route. Direct dialogs share the normal call
//! FSM and audio engine but never join the provider account/registration map.
use super::{
    account::{default_codec_preferences, CodecPreference, SrtpMode},
    builder::{extract_header, extract_via_branch},
    dial_target, emergency, finish_call_media, open_transport_for, srv, AccountConfig,
    AccountState, CallEvent, ManagerState, SipEvent, SipManager, TransportType,
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct Identity {
    pub username: String,
    pub domain: String,
    pub display_name: String,
    pub codecs: Vec<CodecPreference>,
    pub srtp_mode: SrtpMode,
}

pub(super) struct Pending {
    pub cancel: oneshot::Sender<()>,
    pub uri: String,
}

struct Destination {
    host: String,
    port: Option<u16>,
    transport: TransportType,
}

impl Destination {
    fn parse(uri: &str) -> Result<Self, String> {
        let parsed = dial_target::parse(uri).ok_or("A full SIP address is required")?;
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
        if emergency::is_emergency(&digits) {
            return Err("Emergency calls require the provider".into());
        }

        let secure = parsed.scheme == Some(rsip::Scheme::Sips);
        let transport = if secure {
            TransportType::Tls
        } else {
            uri.split(';')
                .skip(1)
                .find_map(|p| match p.to_ascii_lowercase().as_str() {
                    "transport=tcp" => Some(TransportType::Tcp),
                    "transport=tls" => Some(TransportType::Tls),
                    "transport=udp" => Some(TransportType::Udp),
                    _ => None,
                })
                .unwrap_or(TransportType::Auto)
        };
        Ok(Self {
            host: parsed.host().to_string(),
            port: parsed.port().copied().map(Into::into),
            transport,
        })
    }
}

impl Identity {
    fn into_config(self, id: String, peer: &srv::Target) -> Result<AccountConfig, String> {
        if self.display_name.chars().any(char::is_control) {
            return Err("Invalid local SIP identity".into());
        }
        let (username, domain) = if self.username.is_empty() && self.domain.is_empty() {
            ("anonymous".into(), "anonymous.invalid".into())
        } else {
            let from = format!("sip:{}@{}", self.username, self.domain);
            if self.username.contains(['@', ':'])
                || self.domain.contains(['@', ';'])
                || dial_target::parse(&from).is_none()
            {
                return Err("Invalid local SIP identity".into());
            }
            (self.username, self.domain)
        };
        // Construct from an allowlist. Never clone a saved account and try
        // to scrub a password, outbound proxy, or trust exception afterwards.
        Ok(AccountConfig {
            id,
            username,
            domain,
            display_name: self.display_name,
            transport: peer.transport.clone(),
            port: peer.addr.port(),
            password: String::new(),
            auth_username: None,
            auth_realm: None,
            registrar: None,
            outbound_proxy: None,
            tls_server_name: None,
            tls_insecure: false,
            enabled: false,
            auto_record: false,
            recording_tone: false,
            recording_tone_repeat_secs: 0,
            srtp_mode: self.srtp_mode,
            codecs: if self.codecs.is_empty() {
                default_codec_preferences()
            } else {
                self.codecs
            },
        })
    }
}

impl SipManager {
    pub(crate) async fn set_direct_enabled(&self, enabled: bool) {
        let mut s = self.state.write().await;
        s.direct_enabled = enabled;
        if !enabled {
            for id in s.pending_direct.keys().cloned().collect::<Vec<_>>() {
                self.cancel_pending_direct(&mut s, &id);
            }
        }
    }

    /// Interrupt DNS, connect or STUN immediately. Once published, a call
    /// needs normal SIP cancellation or in-dialog hangup instead.
    pub(super) fn cancel_pending_direct(&self, s: &mut ManagerState, call_id: &str) -> bool {
        if s.find_call(call_id).is_some() {
            return false;
        }
        let Some(pending) = s.pending_direct.remove(call_id) else {
            return false;
        };
        let _ = pending.cancel.send(());
        self.emit(SipEvent::CallStateChanged(CallEvent::new(
            format!("direct:{call_id}"),
            call_id,
            "ended",
            pending.uri,
            "outbound",
        )));
        true
    }

    pub(crate) async fn make_direct_call(
        &self,
        uri: &str,
        call_id: &str,
        identity: Option<Identity>,
    ) -> Result<String, String> {
        let id = uuid::Uuid::parse_str(call_id)
            .map_err(|_| "Call id must be a UUID")?
            .to_string();
        let destination = Destination::parse(uri)?;
        let key = format!("direct:{id}");
        let (cancel, cancelled) = oneshot::channel();
        let dns = {
            let mut s = self.state.write().await;
            if !s.direct_enabled {
                return Err("Direct SIP calling is disabled".into());
            }
            if s.pending_direct.contains_key(&id)
                || s.find_call(&id).is_some()
                || s.get_account(&key).is_some()
            {
                return Err("Call id already in use".into());
            }
            s.pending_direct.insert(
                id.clone(),
                Pending {
                    cancel,
                    uri: uri.to_owned(),
                },
            );
            s.dns.clone()
        };

        let setup = async {
            let resolved = srv::resolve(
                dns.as_ref(),
                &destination.host,
                destination.port,
                &destination.transport,
                &mut srv::random_draw,
            )
            .await?;
            // The RTP engine and SDP offers are IPv4. Never silently switch
            // to the provider or a weaker transport after a failure.
            let peer = resolved
                .targets
                .iter()
                .find(|t| t.addr.is_ipv4())
                .ok_or("Direct audio requires an IPv4 endpoint")?;
            let config = identity
                .unwrap_or_default()
                .into_config(key.clone(), peer)?;
            let (transport, rx, local) = open_transport_for(
                &self.state,
                &self.event_tx,
                &config,
                peer.addr,
                &destination.host,
            )
            .await?;
            if local.ip().is_unspecified() {
                return Err("Could not determine the local SIP address".into());
            }
            let mut route = AccountState::new(config.clone());
            route.local_addr = Some(local);
            route.server_addr = Some(peer.addr);
            route.transport = Some(transport.clone());
            self.state
                .write()
                .await
                .direct_calls
                .insert(key.clone(), route);
            let result = self
                .place_call(
                    uri,
                    key.clone(),
                    config,
                    local,
                    peer.addr,
                    transport,
                    None,
                    Some(id.clone()),
                    None,
                )
                .await?;
            let state = self.state.clone();
            let tx = self.event_tx.clone();
            let aid = key.clone();
            tokio::spawn(async move {
                let died =
                    Self::run_receive_loop(state.clone(), tx.clone(), aid.clone(), rx, 0).await;
                let route = state.write().await.direct_calls.remove(&aid);
                if died {
                    if let Some(mut call) = route
                        .and_then(|mut a| a.calls.pop())
                        .filter(|c| !c.is_ended())
                    {
                        let media = call.take_media();
                        let path = finish_call_media(&call.id, media).await;
                        let mut event = CallEvent::new(
                            aid,
                            call.id.clone(),
                            "ended",
                            &call.remote_uri,
                            "outbound",
                        )
                        .with_reason("direct-disconnected");
                        if let Some(path) = path {
                            event = event.with_recording_path(path);
                        }
                        let _ = tx.send(SipEvent::CallStateChanged(event));
                    }
                }
            });
            Ok(result)
        };
        let result = tokio::select! {
            biased;
            _ = cancelled => Err("Direct call cancelled".into()),
            result = setup => result,
        };
        let mut s = self.state.write().await;
        s.pending_direct.remove(&id);
        if result.is_err() {
            s.direct_calls.remove(&key);
        }
        result
    }
}

/// Apply after the exact source address/port check and before transaction
/// matching, diagnostics, or request dispatch. A direct peer is not a PBX:
/// it cannot register, initiate a transfer or originate a different call.
pub(super) fn accepts(state: &ManagerState, account: &str, text: &str) -> bool {
    if state.direct_calls.is_empty() {
        return true;
    }
    let call_id = extract_header(text, "Call-ID").unwrap_or_default();
    let Some(route) = state.direct_calls.get(account) else {
        return !state
            .direct_calls
            .values()
            .any(|a| a.calls.iter().any(|c| c.call_id_header == call_id));
    };
    let Some(call) = route.calls.iter().find(|c| c.call_id_header == call_id) else {
        return false;
    };
    if text.starts_with("SIP/2.0 ") {
        let cseq = extract_header(text, "CSeq").unwrap_or_default();
        let mut fields = cseq.split_whitespace();
        let Some(sequence) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            return false;
        };
        return match (fields.next(), fields.next()) {
            (Some("INVITE" | "CANCEL"), None) => {
                sequence == call.invite_cseq && extract_via_branch(text) == call.last_invite_branch
            }
            (Some("BYE"), None) => call.bye_sent && sequence == call.cseq,
            _ => false,
        };
    }
    let (ours, theirs) = call.dialog_tags();
    if ours.is_empty()
        || theirs.is_empty()
        || super::builder::extract_to_tag(text).as_deref() != Some(&ours)
        || super::builder::extract_from_tag(text).as_deref() != Some(&theirs)
    {
        return false;
    }
    match text.split_whitespace().next() {
        Some("ACK" | "BYE") => true,
        Some("INVITE") => {
            (call.is_connected() || call.is_held()) && extract_header(text, "Replaces").is_none()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sips_always_uses_verified_tls_and_explicit_ports_skip_srv() {
        for uri in [
            "sips:a@peer:5071",
            "sips:a@peer:5071;transport=tcp",
            "sip:a@peer:5071;transport=tls",
        ] {
            let destination = Destination::parse(uri).unwrap();
            assert_eq!(destination.transport, TransportType::Tls);
            assert_eq!(destination.port, Some(5071));
            assert_eq!(destination.host, "peer");
        }
        assert_eq!(
            Destination::parse("sip:a@peer;transport=tcp")
                .unwrap()
                .transport,
            TransportType::Tcp
        );
        assert_eq!(
            Destination::parse("sip:a@peer;transport=udp")
                .unwrap()
                .transport,
            TransportType::Udp
        );
        assert!(Destination::parse("sips:a@peer;transport=udp").is_err());
    }
}
