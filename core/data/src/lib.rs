// SPDX-License-Identifier: MIT OR Apache-2.0
//! `meshtastic.Data`, `MeshPacket`, and PhoneAPI codecs via `micropb`.
//!
//! Encode matches nanopb 0.4.9.3. `Data.bitfield` is proto3 `optional` and
//! preserves [`Some(0)`]. `MeshPacket` matches firmware `30ff12ee` UDP multicast.
#![no_std]
#![forbid(unsafe_code)]

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod classify;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod config;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod meshrs;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod neighborinfo;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod packet;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod phone;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod position;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod radio;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod telemetry;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod traceroute;

pub use classify::{
    Addressing, HEARD_PAYLOAD_MAX, HeardIds, HeardSlot, OFFLINE_CAP, OfflineFifo, RxMeta,
};
pub use config::{
    ConfigExt, ConfigFlash, ConfigStore, DeviceConfig, FirehoseMode, HOP_LIMIT_DEFAULT,
    HOP_LIMIT_MAX, LoRaConfig, LoRaPatch, LocSource, ModemPreset, NTP_SERVER_MAX,
    NeighborInfoConfig, NtpServer, Owner, PERSIST_MAX, PersistError, RamConfigStore, RegionCode,
    SavePlan, SavedPosition, TelemetryConfig, commit_config,
};
pub use meshrs::{
    MESHRS_VERSION, MeshrsFromRadio, MeshrsToRadio, decode_meshrs_from_radio_drop_count,
    decode_meshrs_heard, decode_meshrs_to_radio, encode_meshrs_from_radio, encode_meshrs_heard,
    encode_meshrs_to_radio, encode_stock_packet,
};
pub use neighborinfo::{
    NEIGHBOR_LIST_SIZE, Neighbor, NeighborInfo, decode_neighbor_info, encode_neighbor_info,
};
pub use packet::{MAX_ENCRYPTED, MAX_MESH_PACKET, MeshPacket};
pub use phone::{
    ClientPacket, ConfigKind, DecodedFrame, DecodedFromRadio, FrameDecoder, FrameError, FrameKind,
    FromRadio, HEADER_LEN as PHONE_HEADER_LEN, HW_MODEL_RAK4631, MAX_TO_FROM_RADIO, MOTA_MAGIC,
    RoutingError, START1, START2, START2_MESHR, StreamKind, StreamScan, ToRadio,
    WANT_CONFIG_FRAMES, decode_from_radio, decode_routing, decode_to_radio, decode_user_public_key,
    encode_frame, encode_frame_kind, encode_from_radio, encode_from_radio_id, encode_routing,
    encode_to_radio_get_config, encode_to_radio_heartbeat, encode_to_radio_packet,
    encode_to_radio_reboot, encode_to_radio_remove_fixed_position, encode_to_radio_set_config,
    encode_to_radio_set_fixed_position, encode_to_radio_set_owner, encode_to_radio_set_time,
    encode_to_radio_want_config, encode_user, looks_like_mota, looks_like_phoneapi,
};
pub use position::{
    DecodedPosition, apply_precision, decode_position, encode_position, truncate_coordinate,
};
pub use radio::{CHANNEL_PSK, RadioPlan, djb2};
pub use telemetry::{
    DeviceMetrics, USB_BATTERY_LEVEL, decode_device_metrics, encode_device_metrics,
};
pub use traceroute::{ROUTE_SIZE, RouteDiscovery, UNKNOWN_HOP, UNKNOWN_SNR};

use mesh_pb::meshtastic_ as pb;
use micropb::{DecodeError as PbDecodeError, MessageDecode, MessageEncode, PbEncoder};

/// Maximum `Data.payload` length in bytes.
pub const MAX_PAYLOAD: usize = 237;

/// `meshtastic.PortNum`. Unknown values decode as [`PortNum::Unknown`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum PortNum {
    #[default]
    UnknownApp,
    TextMessageApp,
    PositionApp,
    NodeInfoApp,
    RoutingApp,
    AdminApp,
    TextMessageCompressedApp,
    TelemetryApp,
    TraceRouteApp,
    NeighborInfoApp,
    Unknown(u32),
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl PortNum {
    pub const UNKNOWN_APP: Self = Self::UnknownApp;
    pub const TEXT_MESSAGE_APP: Self = Self::TextMessageApp;
    pub const POSITION_APP: Self = Self::PositionApp;
    pub const NODEINFO_APP: Self = Self::NodeInfoApp;
    pub const ROUTING_APP: Self = Self::RoutingApp;
    pub const ADMIN_APP: Self = Self::AdminApp;
    pub const TEXT_MESSAGE_COMPRESSED_APP: Self = Self::TextMessageCompressedApp;
    pub const TELEMETRY_APP: Self = Self::TelemetryApp;
    pub const TRACEROUTE_APP: Self = Self::TraceRouteApp;
    pub const NEIGHBORINFO_APP: Self = Self::NeighborInfoApp;

    pub const fn from_u32(n: u32) -> Self {
        match n {
            0 => Self::UnknownApp,
            1 => Self::TextMessageApp,
            3 => Self::PositionApp,
            4 => Self::NodeInfoApp,
            5 => Self::RoutingApp,
            6 => Self::AdminApp,
            7 => Self::TextMessageCompressedApp,
            67 => Self::TelemetryApp,
            70 => Self::TraceRouteApp,
            71 => Self::NeighborInfoApp,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::UnknownApp => 0,
            Self::TextMessageApp => 1,
            Self::PositionApp => 3,
            Self::NodeInfoApp => 4,
            Self::RoutingApp => 5,
            Self::AdminApp => 6,
            Self::TextMessageCompressedApp => 7,
            Self::TelemetryApp => 67,
            Self::TraceRouteApp => 70,
            Self::NeighborInfoApp => 71,
            Self::Unknown(n) => n,
        }
    }
}

/// `meshtastic.Data`. `payload` is borrowed from the decode buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Data<'a> {
    pub portnum: PortNum,
    pub payload: &'a [u8],
    pub want_response: bool,
    pub dest: u32,
    pub source: u32,
    pub request_id: u32,
    pub reply_id: u32,
    pub emoji: u32,
    pub bitfield: Option<u32>,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl<'a> Data<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut msg = pb::Data::default();
        msg.decode_from_bytes(bytes).map_err(map_decode)?;
        Ok(Self {
            portnum: PortNum::from_u32(msg.portnum.0),
            payload: borrow_bytes(bytes, msg.payload.as_slice()),
            want_response: msg.want_response,
            dest: msg.dest,
            source: msg.source,
            request_id: msg.request_id,
            reply_id: msg.reply_id,
            emoji: msg.emoji,
            bitfield: msg.bitfield,
        })
    }

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(EncodeError::PayloadTooLong);
        }
        let msg = pb::Data {
            portnum: pb::PortNum(self.portnum.as_u32()),
            payload: heapless::Vec::from_slice(self.payload)
                .map_err(|_| EncodeError::PayloadTooLong)?,
            want_response: self.want_response,
            dest: self.dest,
            source: self.source,
            request_id: self.request_id,
            reply_id: self.reply_id,
            emoji: self.emoji,
            bitfield: self.bitfield,
        };
        encode_pb(&msg, out)
    }
}

impl Default for Data<'_> {
    fn default() -> Self {
        Self {
            portnum: PortNum::UnknownApp,
            payload: &[],
            want_response: false,
            dest: 0,
            source: 0,
            request_id: 0,
            reply_id: 0,
            emoji: 0,
            bitfield: None,
        }
    }
}

/// Decode failure for truncated, overlong, or illegal protobuf input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum DecodeError {
    Truncated,
    OverlongVarint,
    LengthOverflow,
    BadWireType,
    PayloadTooLong,
}

/// Encode failure when the output buffer is short or `payload` exceeds [`MAX_PAYLOAD`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum EncodeError {
    BufferFull,
    PayloadTooLong,
}

pub(crate) fn map_decode<E>(err: PbDecodeError<E>) -> DecodeError {
    match err {
        PbDecodeError::UnexpectedEof => DecodeError::Truncated,
        PbDecodeError::VarIntLimit => DecodeError::OverlongVarint,
        PbDecodeError::UnknownWireType
        | PbDecodeError::Deprecation
        | PbDecodeError::WrongWireType => DecodeError::BadWireType,
        PbDecodeError::Capacity => DecodeError::PayloadTooLong,
        PbDecodeError::WrongLen => DecodeError::LengthOverflow,
        _ => DecodeError::Truncated,
    }
}

pub(crate) fn borrow_bytes<'a>(src: &'a [u8], owned: &[u8]) -> &'a [u8] {
    if owned.is_empty() {
        return &[];
    }
    let mut off: usize = 0;
    while let Some(end) = off.checked_add(owned.len()) {
        match src.get(off..end) {
            Some(window) if window == owned => return window,
            Some(_) => off = off.saturating_add(1),
            None => break,
        }
    }
    &[]
}

pub(crate) fn encode_pb<M: MessageEncode>(msg: &M, out: &mut [u8]) -> Result<usize, EncodeError> {
    let cap = out.len();
    let mut writer = out;
    let mut encoder = PbEncoder::new(&mut writer);
    msg.encode(&mut encoder)
        .map_err(|_| EncodeError::BufferFull)?;
    Ok(cap.saturating_sub(writer.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// nanopb 0.4.9.3: `portnum=TEXT_MESSAGE_APP`, payload `hello`, `bitfield=Some(0)`.
    const GOLDEN_TEXT_HELLO_BITFIELD0: &[u8] = &[
        0x08, 0x01, 0x12, 0x05, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x48, 0x00,
    ];

    fn encode_to_vec(msg: &Data<'_>) -> ([u8; 512], usize) {
        let mut buf = [0u8; 512];
        let n = msg.encode(&mut buf).expect("encode");
        (buf, n)
    }

    fn round_trip(msg: &Data<'_>) {
        let (buf, n) = encode_to_vec(msg);
        let got = Data::decode(buf.get(..n).expect("slice")).expect("decode");
        assert_eq!(got, *msg);
    }

    #[test]
    fn golden_text_hello_bitfield_zero() {
        let encoded = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hello",
            want_response: false,
            dest: 0,
            source: 0,
            request_id: 0,
            reply_id: 0,
            emoji: 0,
            bitfield: Some(0),
        };
        assert_eq!(
            Data::decode(GOLDEN_TEXT_HELLO_BITFIELD0).expect("decode"),
            encoded
        );
        let (buf, n) = encode_to_vec(&encoded);
        assert_eq!(buf.get(..n).expect("slice"), GOLDEN_TEXT_HELLO_BITFIELD0);
    }

    #[test]
    fn bitfield_some_zero_vs_none() {
        let with = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hello",
            bitfield: Some(0),
            ..Data::default()
        };
        let without = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hello",
            bitfield: None,
            ..Data::default()
        };
        let (a, na) = encode_to_vec(&with);
        let (b, nb) = encode_to_vec(&without);
        assert_eq!(a.get(..na).expect("a"), GOLDEN_TEXT_HELLO_BITFIELD0);
        assert_eq!(
            b.get(..nb).expect("b"),
            &[0x08, 0x01, 0x12, 0x05, 0x68, 0x65, 0x6c, 0x6c, 0x6f]
        );
        assert_ne!(a.get(..na).expect("a"), b.get(..nb).expect("b"));
        assert_eq!(
            Data::decode(b.get(..nb).expect("b"))
                .expect("decode")
                .bitfield,
            None
        );
        round_trip(&with);
        round_trip(&without);
    }

    #[test]
    fn empty_message() {
        let msg = Data::default();
        let (buf, n) = encode_to_vec(&msg);
        assert_eq!(n, 0);
        let got = Data::decode(&[]).expect("decode empty");
        assert_eq!(got, msg);
        assert_eq!(buf.get(..n).expect("slice"), &[] as &[u8]);
    }

    #[test]
    fn all_fields_set() {
        let msg = Data {
            portnum: PortNum::TELEMETRY_APP,
            payload: b"xyz",
            want_response: true,
            dest: 0x0102_0304,
            source: 0x0506_0708,
            request_id: 0x090A_0B0C,
            reply_id: 0x0D0E_0F10,
            emoji: 0x0001_F600,
            bitfield: Some(3),
        };
        let expected = [
            0x08, 0x43, 0x12, 0x03, b'x', b'y', b'z', 0x18, 0x01, 0x25, 0x04, 0x03, 0x02, 0x01,
            0x2D, 0x08, 0x07, 0x06, 0x05, 0x35, 0x0C, 0x0B, 0x0A, 0x09, 0x3D, 0x10, 0x0F, 0x0E,
            0x0D, 0x45, 0x00, 0xF6, 0x01, 0x00, 0x48, 0x03,
        ];
        let (buf, n) = encode_to_vec(&msg);
        assert_eq!(buf.get(..n).expect("slice"), expected);
        let got = Data::decode(&expected).expect("decode");
        assert_eq!(got, msg);
        round_trip(&msg);
    }

    #[test]
    fn max_payload_237_round_trips() {
        let payload = [0xABu8; MAX_PAYLOAD];
        let msg = Data {
            payload: &payload,
            portnum: PortNum::TEXT_MESSAGE_APP,
            bitfield: Some(0),
            ..Data::default()
        };
        round_trip(&msg);
        let (buf, n) = encode_to_vec(&msg);
        let got = Data::decode(buf.get(..n).expect("slice")).expect("decode");
        assert_eq!(got.payload.len(), MAX_PAYLOAD);
    }

    #[test]
    fn payload_238_rejected_on_encode_and_decode() {
        let payload = [0u8; MAX_PAYLOAD + 1];
        let msg = Data {
            payload: &payload,
            ..Data::default()
        };
        let mut buf = [0u8; 512];
        assert_eq!(msg.encode(&mut buf), Err(EncodeError::PayloadTooLong));

        let mut wire = [0u8; 3 + MAX_PAYLOAD + 1];
        wire[0] = 0x12;
        wire[1] = 0xEE;
        wire[2] = 0x01;
        assert_eq!(Data::decode(&wire), Err(DecodeError::PayloadTooLong));
    }

    #[test]
    fn unknown_portnum_preserved() {
        let msg = Data {
            portnum: PortNum::from_u32(99),
            payload: b"x",
            ..Data::default()
        };
        assert_eq!(msg.portnum, PortNum::Unknown(99));
        round_trip(&msg);
        struct Case {
            name: &'static str,
            n: u32,
            want: PortNum,
        }
        let cases = [
            Case {
                name: "unknown_app",
                n: 0,
                want: PortNum::UnknownApp,
            },
            Case {
                name: "text",
                n: 1,
                want: PortNum::TextMessageApp,
            },
            Case {
                name: "reserved_two",
                n: 2,
                want: PortNum::Unknown(2),
            },
            Case {
                name: "position",
                n: 3,
                want: PortNum::PositionApp,
            },
            Case {
                name: "nodeinfo",
                n: 4,
                want: PortNum::NodeInfoApp,
            },
            Case {
                name: "routing",
                n: 5,
                want: PortNum::RoutingApp,
            },
            Case {
                name: "admin",
                n: 6,
                want: PortNum::AdminApp,
            },
            Case {
                name: "compressed",
                n: 7,
                want: PortNum::TextMessageCompressedApp,
            },
            Case {
                name: "telemetry",
                n: 67,
                want: PortNum::TelemetryApp,
            },
            Case {
                name: "traceroute",
                n: 70,
                want: PortNum::TraceRouteApp,
            },
            Case {
                name: "neighborinfo",
                n: 71,
                want: PortNum::NeighborInfoApp,
            },
            Case {
                name: "unknown_99",
                n: 99,
                want: PortNum::Unknown(99),
            },
        ];
        for case in cases {
            assert_eq!(PortNum::from_u32(case.n), case.want, "case: {}", case.name);
            assert_eq!(case.want.as_u32(), case.n, "case: {}", case.name);
        }
    }

    #[test]
    fn unknown_fields_skipped() {
        let wire = [
            0x08, 0x01, 0x78, 0x2A, 0x12, 0x05, b'h', b'e', b'l', b'l', b'o', 0x52, 0x03, b's',
            b'i', b'g', 0x48, 0x00,
        ];
        let msg = Data::decode(&wire).expect("decode");
        assert_eq!(msg.portnum, PortNum::TEXT_MESSAGE_APP);
        assert_eq!(msg.payload, b"hello");
        assert_eq!(msg.bitfield, Some(0));
    }

    #[test]
    fn last_field_wins() {
        let wire = [0x08, 0x01, 0x08, 0x03];
        let msg = Data::decode(&wire).expect("decode");
        assert_eq!(msg.portnum, PortNum::POSITION_APP);
    }

    #[test]
    fn mismatched_wire_type_is_rejected() {
        let wire = [0x0D, 0x01, 0x00, 0x00, 0x00, 0x08, 0x04];
        assert_eq!(Data::decode(&wire), Err(DecodeError::BadWireType));
    }

    #[test]
    fn malformed_corpus_is_rejected() {
        struct Case {
            name: &'static str,
            bytes: &'static [u8],
            err: DecodeError,
        }
        let cases = [
            Case {
                name: "truncated_varint",
                bytes: &[0x08, 0x80],
                err: DecodeError::Truncated,
            },
            Case {
                name: "overlong_varint",
                bytes: &[
                    0x08, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
                ],
                err: DecodeError::OverlongVarint,
            },
            Case {
                name: "truncated_payload",
                bytes: &[0x12, 0x05, 0x68, 0x65],
                err: DecodeError::Truncated,
            },
            Case {
                name: "wire_type_3",
                bytes: &[0x0B],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "wire_type_4",
                bytes: &[0x0C],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "wire_type_6",
                bytes: &[0x0E],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "wire_type_7",
                bytes: &[0x0F],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "truncated_fixed32",
                bytes: &[0x25, 0x01, 0x02],
                err: DecodeError::Truncated,
            },
            Case {
                name: "portnum_fixed64",
                bytes: &[0x09, 0x01, 0x02, 0x03],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "want_response_bytes",
                bytes: &[0x1A, 0x04, 0x00],
                err: DecodeError::BadWireType,
            },
            Case {
                name: "truncated_tag",
                bytes: &[0x80],
                err: DecodeError::Truncated,
            },
        ];
        for case in cases {
            assert_eq!(
                Data::decode(case.bytes),
                Err(case.err),
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn buffer_full_on_short_output() {
        let msg = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hello",
            bitfield: Some(0),
            ..Data::default()
        };
        let mut tiny = [0u8; 1];
        assert_eq!(msg.encode(&mut tiny), Err(EncodeError::BufferFull));
        let mut empty = [];
        assert_eq!(msg.encode(&mut empty), Err(EncodeError::BufferFull));
    }

    #[test]
    fn bool_nonzero_is_true() {
        let msg = Data::decode(&[0x18, 0x02]).expect("decode");
        assert!(msg.want_response);
        let encoded = Data {
            want_response: true,
            ..Data::default()
        };
        let (buf, n) = encode_to_vec(&encoded);
        assert_eq!(buf.get(..n).expect("slice"), &[0x18, 0x01]);
    }

    struct XorShift(u32);

    impl XorShift {
        fn next_u32(&mut self) -> u32 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            self.0 = x;
            x
        }
    }

    #[test]
    fn deterministic_round_trip_fuzz() {
        let mut rng = XorShift(0x4D45_5348);
        let mut payload_buf = [0u8; MAX_PAYLOAD];
        for _ in 0..10_000 {
            let plen = (rng.next_u32() as usize) % (MAX_PAYLOAD + 1);
            for slot in payload_buf.iter_mut().take(plen) {
                *slot = rng.next_u32() as u8;
            }
            let payload = payload_buf.get(..plen).expect("payload");
            let bitfield = match rng.next_u32() % 4 {
                0 => None,
                1 => Some(0),
                2 => Some(rng.next_u32()),
                _ => Some(rng.next_u32() & 0xFF),
            };
            let msg = Data {
                portnum: PortNum::from_u32(rng.next_u32() % 80),
                payload,
                want_response: rng.next_u32() & 1 != 0,
                dest: rng.next_u32(),
                source: rng.next_u32(),
                request_id: rng.next_u32(),
                reply_id: rng.next_u32(),
                emoji: rng.next_u32(),
                bitfield,
            };
            round_trip(&msg);
        }
    }

    #[test]
    fn garbage_input_never_panics() {
        let mut rng = XorShift(0x4655_5A5A);
        let mut bytes = [0u8; 512];
        for _ in 0..10_000 {
            let n = (rng.next_u32() as usize) % (bytes.len() + 1);
            for slot in bytes.iter_mut().take(n) {
                *slot = rng.next_u32() as u8;
            }
            let slice = bytes.get(..n).expect("slice");
            let _ = Data::decode(slice);
        }
    }
}
