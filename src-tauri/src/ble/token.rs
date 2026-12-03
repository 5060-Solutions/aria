//! The Bluetooth proximity wire format (docs/ble-proximity.md in the PBX repo):
//! the service UUID, the 13-byte payload, the token as a UUID, and how a
//! scanner finds a token in what it heard. No platform code lives here.

use uuid::Uuid;

/// Every advertisement carries this service UUID so a scanner can filter on it.
pub const SERVICE_UUID: Uuid = Uuid::from_u128(0xa642376b_8d80_4796_94ab_c41817c6e2b7);

/// The payload's first byte.
pub const PAYLOAD_VERSION: u8 = 1;

/// Bytes in one token.
pub const TOKEN_LEN: usize = 12;

/// Bytes in the service-data payload: the version and the token.
pub const PAYLOAD_LEN: usize = 1 + TOKEN_LEN;

/// The token a device advertises, issued by the PBX. It means nothing here.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token([u8; TOKEN_LEN]);

// A token is never written to a log (the contract: memory only, never in
// logs), so Debug shows nothing of it.
impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Token(..)")
    }
}

impl Token {
    #[cfg(test)]
    pub fn from_bytes(bytes: [u8; TOKEN_LEN]) -> Self {
        Self(bytes)
    }

    /// 24 hex digits, any case.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != TOKEN_LEN * 2 || !s.is_ascii() {
            return None;
        }
        let mut bytes = [0u8; TOKEN_LEN];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(bytes))
    }

    /// 24 lowercase hex digits, as `ble_seen` carries it.
    pub fn to_hex(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The 13-byte service data: the version byte and the token.
    pub fn payload(self) -> [u8; PAYLOAD_LEN] {
        let mut p = [0u8; PAYLOAD_LEN];
        p[0] = PAYLOAD_VERSION;
        p[1..].copy_from_slice(&self.0);
        p
    }

    /// The token as a UUID, for a platform that cannot send service data:
    /// the version byte, the token and three zero bytes.
    pub fn to_uuid(self) -> Uuid {
        let mut b = [0u8; 16];
        b[0] = PAYLOAD_VERSION;
        b[1..=TOKEN_LEN].copy_from_slice(&self.0);
        Uuid::from_bytes(b)
    }

    /// The token in service data under [`SERVICE_UUID`]: exactly 13 bytes of
    /// a version this code knows.
    pub fn from_payload(data: &[u8]) -> Option<Self> {
        if data.len() != PAYLOAD_LEN || data[0] != PAYLOAD_VERSION {
            return None;
        }
        Some(Self(data[1..].try_into().ok()?))
    }

    /// The token in a UUID of the form [`Token::to_uuid`] makes.
    pub fn from_uuid(uuid: &Uuid) -> Option<Self> {
        let b = uuid.as_bytes();
        if b[0] != PAYLOAD_VERSION || b[13..] != [0, 0, 0] {
            return None;
        }
        Some(Self(b[1..=TOKEN_LEN].try_into().ok()?))
    }
}

/// The AD type of "Service Data - 128-bit UUID".
#[cfg(any(windows, test))]
pub const SERVICE_DATA_AD_TYPE: u8 = 0x21;

/// What a service-data filter matches: the AD type and the first bytes of the
/// section's data, which are the service UUID as it goes on the air. A
/// scanner that can filter by byte pattern (Windows) uses this to be woken
/// only for advertisements that carry our service data.
#[cfg(any(windows, test))]
pub fn service_data_pattern() -> (u8, [u8; 16]) {
    (SERVICE_DATA_AD_TYPE, uuid_to_le(&SERVICE_UUID))
}

/// What a scanner heard in one advertisement, platform-neutral.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Advertisement {
    /// Every service UUID in the packet, overflow ones included.
    pub service_uuids: Vec<Uuid>,
    pub service_data: Vec<(Uuid, Vec<u8>)>,
    pub rssi: Option<i16>,
}

impl Advertisement {
    /// The token this advertisement carries, if it is one of ours.
    ///
    /// It must name [`SERVICE_UUID`], in the UUID list or as the key of service
    /// data. Service data under it wins; one of an unknown version, or of the
    /// wrong length, is ignored and the UUID form is not tried after it. With
    /// none, a service UUID of the token form is the token.
    pub fn token(&self) -> Option<Token> {
        let ours = self.service_uuids.contains(&SERVICE_UUID)
            || self.service_data.iter().any(|(u, _)| *u == SERVICE_UUID);
        if !ours {
            return None;
        }
        if let Some((_, data)) = self.service_data.iter().find(|(u, _)| *u == SERVICE_UUID) {
            return Token::from_payload(data);
        }
        self.service_uuids
            .iter()
            .filter(|u| **u != SERVICE_UUID)
            .find_map(Token::from_uuid)
    }

    /// Build from raw advertising data structures `(type, data)`, as a stack
    /// that hands them over unparsed has them (Windows). UUIDs are
    /// little-endian on the air. Types not read are skipped.
    #[cfg(any(windows, test))]
    pub fn from_sections<'a>(
        sections: impl IntoIterator<Item = (u8, &'a [u8])>,
        rssi: Option<i16>,
    ) -> Self {
        const INCOMPLETE_128: u8 = 0x06;
        const COMPLETE_128: u8 = 0x07;
        const SERVICE_DATA_128: u8 = 0x21;
        let mut ad = Advertisement {
            rssi,
            ..Default::default()
        };
        for (kind, data) in sections {
            match kind {
                INCOMPLETE_128 | COMPLETE_128 => {
                    ad.service_uuids
                        .extend(data.as_chunks::<16>().0.iter().map(uuid_from_le));
                }
                SERVICE_DATA_128 if data.len() >= 16 => {
                    if let Ok(u) = <&[u8; 16]>::try_from(&data[..16]) {
                        ad.service_data.push((uuid_from_le(u), data[16..].to_vec()));
                    }
                }
                _ => {}
            }
        }
        ad
    }
}

/// A UUID from its 16 bytes as they go on the air (little-endian).
#[cfg(any(windows, test))]
fn uuid_from_le(b: &[u8; 16]) -> Uuid {
    let mut a = *b;
    a.reverse();
    Uuid::from_bytes(a)
}

/// A UUID's 16 bytes as they go on the air.
#[cfg(any(windows, test))]
pub fn uuid_to_le(u: &Uuid) -> [u8; 16] {
    let mut a = *u.as_bytes();
    a.reverse();
    a
}

/// The service data section of the scan response: the service UUID and the
/// 13-byte payload (without its length and type bytes).
#[cfg(any(windows, test))]
pub fn service_data_section(token: Token) -> Vec<u8> {
    let mut v = uuid_to_le(&SERVICE_UUID).to_vec();
    v.extend_from_slice(&token.payload());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "00112233445566778899aabb";

    fn token() -> Token {
        Token::from_hex(HEX).unwrap()
    }

    #[test]
    fn the_service_data_filter_matches_what_the_advertiser_sends() {
        let (kind, prefix) = service_data_pattern();
        assert_eq!(kind, 0x21);
        let section = service_data_section(Token::from_bytes([7; 12]));
        assert_eq!(
            &section[..16],
            &prefix[..],
            "the filter is the front of the section the publisher builds"
        );
        assert_eq!(
            &prefix[..4],
            &[0xb7, 0xe2, 0xc6, 0x17],
            "little-endian on the air, as the contract's example"
        );
    }

    #[test]
    fn the_service_uuid_is_the_contracts() {
        assert_eq!(
            SERVICE_UUID.to_string(),
            "a642376b-8d80-4796-94ab-c41817c6e2b7"
        );
        assert_eq!(
            uuid_to_le(&SERVICE_UUID),
            [
                0xb7, 0xe2, 0xc6, 0x17, 0x18, 0xc4, 0xab, 0x94, 0x96, 0x47, 0x80, 0x8d, 0x6b, 0x37,
                0x42, 0xa6
            ]
        );
    }

    #[test]
    fn the_payload_is_the_version_and_the_token() {
        let p = token().payload();
        assert_eq!(p.len(), 13);
        assert_eq!(
            p.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            format!("01{HEX}")
        );
    }

    #[test]
    fn the_scan_response_is_the_contracts_worked_example() {
        let mut packet = vec![0x1e, 0x21];
        packet.extend(service_data_section(token()));
        let hex: String = packet.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "1e21b7e2c61718c4ab949647808d6b3742a60100112233445566778899aabb"
        );
    }

    #[test]
    fn the_token_uuid_is_the_contracts_worked_example() {
        assert_eq!(
            token().to_uuid().to_string(),
            "01001122-3344-5566-7788-99aabb000000"
        );
        assert_eq!(Token::from_uuid(&token().to_uuid()), Some(token()));
    }

    #[test]
    fn a_uuid_that_is_not_a_token_uuid_is_not_one() {
        let u = |s: &str| Uuid::parse_str(s).unwrap();
        assert_eq!(
            Token::from_uuid(&u("02001122-3344-5566-7788-99aabb000000")),
            None,
            "version"
        );
        assert_eq!(
            Token::from_uuid(&u("01001122-3344-5566-7788-99aabb000001")),
            None,
            "marker"
        );
        assert_eq!(
            Token::from_uuid(&u("01001122-3344-5566-7788-99aabb010000")),
            None,
            "marker"
        );
        assert_eq!(Token::from_uuid(&SERVICE_UUID), None);
    }

    #[test]
    fn hex_is_24_digits_either_case_and_prints_lowercase() {
        assert_eq!(token().to_hex(), HEX);
        assert_eq!(Token::from_hex(&HEX.to_uppercase()).unwrap().to_hex(), HEX);
        assert!(Token::from_hex(&HEX[..22]).is_none());
        assert!(Token::from_hex(&format!("{HEX}00")).is_none());
        assert!(Token::from_hex("zz112233445566778899aabb").is_none());
        assert!(Token::from_hex("é0112233445566778899aab").is_none());
    }

    #[test]
    fn a_payload_must_be_13_bytes_of_version_1() {
        assert_eq!(Token::from_payload(&token().payload()), Some(token()));
        let mut v2 = token().payload();
        v2[0] = 2;
        assert_eq!(Token::from_payload(&v2), None);
        assert_eq!(Token::from_payload(&token().payload()[..12]), None);
        let mut long = token().payload().to_vec();
        long.push(0);
        assert_eq!(Token::from_payload(&long), None);
        assert_eq!(Token::from_payload(&[]), None);
    }

    fn with_data(data: Vec<u8>) -> Advertisement {
        Advertisement {
            service_data: vec![(SERVICE_UUID, data)],
            ..Default::default()
        }
    }

    #[test]
    fn service_data_under_the_service_uuid_is_the_token() {
        assert_eq!(with_data(token().payload().to_vec()).token(), Some(token()));
    }

    #[test]
    fn the_token_uuid_beside_the_service_uuid_is_the_token() {
        let ad = Advertisement {
            service_uuids: vec![SERVICE_UUID, token().to_uuid()],
            ..Default::default()
        };
        assert_eq!(ad.token(), Some(token()));
        // The order in the list does not matter, and neither does extra UUIDs.
        let ad = Advertisement {
            service_uuids: vec![Uuid::from_u128(5), token().to_uuid(), SERVICE_UUID],
            ..Default::default()
        };
        assert_eq!(ad.token(), Some(token()));
    }

    #[test]
    fn a_token_uuid_without_the_service_uuid_is_not_ours() {
        let ad = Advertisement {
            service_uuids: vec![token().to_uuid()],
            ..Default::default()
        };
        assert_eq!(ad.token(), None);
    }

    #[test]
    fn service_data_of_an_unknown_version_is_ignored_even_beside_a_token_uuid() {
        let mut p = token().payload();
        p[0] = 2;
        let ad = Advertisement {
            service_uuids: vec![SERVICE_UUID, token().to_uuid()],
            service_data: vec![(SERVICE_UUID, p.to_vec())],
            rssi: None,
        };
        assert_eq!(ad.token(), None);
    }

    #[test]
    fn service_data_under_another_uuid_is_not_ours() {
        let ad = Advertisement {
            service_data: vec![(Uuid::from_u128(9), token().payload().to_vec())],
            ..Default::default()
        };
        assert_eq!(ad.token(), None);
    }

    #[test]
    fn sections_of_the_air_are_read_little_endian() {
        // Advertising data and scan response of the contract's example, in
        // one list as a stack that merges them gives it.
        let uuid_list = uuid_to_le(&SERVICE_UUID);
        let sd = service_data_section(token());
        let ad = Advertisement::from_sections(
            [
                (0x01u8, &[0x06u8][..]),
                (0x07, &uuid_list[..]),
                (0x21, &sd[..]),
            ],
            Some(-60),
        );
        assert_eq!(ad.service_uuids, vec![SERVICE_UUID]);
        assert_eq!(
            ad.service_data,
            vec![(SERVICE_UUID, token().payload().to_vec())]
        );
        assert_eq!(ad.rssi, Some(-60));
        assert_eq!(ad.token(), Some(token()));
    }

    #[test]
    fn a_scan_response_alone_names_the_service_through_its_data() {
        let sd = service_data_section(token());
        let ad = Advertisement::from_sections([(0x21u8, &sd[..])], None);
        assert_eq!(ad.token(), Some(token()));
    }

    #[test]
    fn short_or_odd_sections_do_not_panic() {
        let ad = Advertisement::from_sections(
            [
                (0x07u8, &[1u8, 2, 3][..]),
                (0x21, &[1u8; 15][..]),
                (0x21, &[][..]),
                (0xff, &[9u8][..]),
            ],
            None,
        );
        assert_eq!(ad, Advertisement::default());
    }
}
