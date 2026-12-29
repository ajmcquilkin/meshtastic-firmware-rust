// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![allow(dead_code, reason = "micropb-gen emits unused variants and accessors")]
#![allow(
    unused_imports,
    reason = "micropb-gen imports PbMap/PbString for every message"
)]
#![allow(
    nonstandard_style,
    reason = "micropb-gen suffixes package modules with _"
)]
#![allow(
    irrefutable_let_patterns,
    reason = "micropb-gen oneof match is irrefutable when only Encrypted is generated"
)]
#![allow(
    unused_variables,
    reason = "micropb-gen compute_size binds unused val_ref on some oneof arms"
)]
#![allow(clippy::all, reason = "micropb-gen output is not hand-written")]
#![allow(missing_docs, reason = "micropb-gen output is the crate body")]
#![allow(unreachable_pub, reason = "micropb-gen emits pub items")]

include!(concat!(env!("OUT_DIR"), "/meshtastic.rs"));

pub mod meshrs {
    include!(concat!(env!("OUT_DIR"), "/meshrs.rs"));
}

pub mod has;

#[cfg(test)]
mod tests {
    use micropb::{MessageDecode, MessageEncode, PbEncoder};

    use crate::meshrs::meshrs_::v1_ as meshrs;
    use crate::meshtastic_ as pb;

    fn encode<M: MessageEncode>(msg: &M) -> ([u8; 256], usize) {
        let mut buf = [0u8; 256];
        let cap = buf.len();
        let mut writer = buf.as_mut_slice();
        let mut encoder = PbEncoder::new(&mut writer);
        msg.encode(&mut encoder).expect("encode");
        let n = cap.saturating_sub(writer.len());
        (buf, n)
    }

    fn hstr<const N: usize>(s: &str) -> heapless::String<N> {
        heapless::String::try_from(s).expect("str")
    }

    #[test]
    fn data_round_trips_text_hello() {
        let msg = pb::Data {
            portnum: pb::PortNum::TextMessageApp,
            payload: heapless::Vec::from_slice(b"hello").expect("payload"),
            bitfield: Some(0),
            ..pb::Data::default()
        };
        let (buf, n) = encode(&msg);
        assert_eq!(
            buf.get(..n).expect("slice"),
            &[
                0x08, 0x01, 0x12, 0x05, b'h', b'e', b'l', b'l', b'o', 0x48, 0x00
            ]
        );
        let mut got = pb::Data::default();
        got.decode_from_bytes(buf.get(..n).expect("slice"))
            .expect("decode");
        assert_eq!(got, msg);
    }

    #[test]
    fn portnum_table() {
        struct Case {
            name: &'static str,
            n: u32,
            want: pb::PortNum,
        }
        let cases = [
            Case {
                name: "unknown",
                n: 0,
                want: pb::PortNum::UnknownApp,
            },
            Case {
                name: "text",
                n: 1,
                want: pb::PortNum::TextMessageApp,
            },
            Case {
                name: "position",
                n: 3,
                want: pb::PortNum::PositionApp,
            },
            Case {
                name: "nodeinfo",
                n: 4,
                want: pb::PortNum::NodeinfoApp,
            },
            Case {
                name: "admin",
                n: 6,
                want: pb::PortNum::AdminApp,
            },
            Case {
                name: "telemetry",
                n: 67,
                want: pb::PortNum::TelemetryApp,
            },
            Case {
                name: "neighborinfo",
                n: 71,
                want: pb::PortNum::NeighborinfoApp,
            },
        ];
        for case in cases {
            assert_eq!(pb::PortNum(case.n), case.want, "case: {}", case.name);
            assert_eq!(case.want.0, case.n, "case: {}", case.name);
        }
    }

    #[test]
    fn nodeinfo_user_requires_hazzer() {
        let user = pb::User {
            id: hstr("!12345678"),
            long_name: hstr("RAK4631"),
            short_name: hstr("5678"),
            hw_model: pb::HardwareModel(9),
            ..pb::User::default()
        };
        let mut info = pb::NodeInfo {
            num: 0x1234_5678,
            user: user.clone(),
            _has: pb::NodeInfo_::_Hazzer::default(),
        };
        assert_eq!(info.user(), None);
        let (buf, n) = encode(&info);
        let mut got = pb::NodeInfo::default();
        got.decode_from_bytes(buf.get(..n).expect("slice"))
            .expect("decode");
        assert_eq!(got, info);
        assert_eq!(got.user(), None);
        crate::has::set_user(&mut info, user.clone());
        let (buf, n) = encode(&info);
        assert!(
            buf.get(..n).expect("slice").windows(1).any(|w| w == [0x12]),
            "user field 2 must be on the wire after set_user"
        );
        got = pb::NodeInfo::default();
        got.decode_from_bytes(buf.get(..n).expect("slice"))
            .expect("decode");
        assert_eq!(got, info);
        assert_eq!(got.user(), Some(&user));
    }

    #[test]
    fn channel_settings_requires_hazzer() {
        let settings = pb::ChannelSettings {
            psk: heapless::Vec::from_slice(&[1]).expect("psk"),
            name: hstr("LongFast"),
        };
        let mut ch = pb::Channel {
            index: 0,
            settings: settings.clone(),
            role: pb::Channel_::Role(1),
            _has: pb::Channel_::_Hazzer::default(),
        };
        let (buf, n) = encode(&ch);
        assert_eq!(buf.get(..n).expect("role only"), &[0x18, 0x01]);
        crate::has::set_settings(&mut ch, settings.clone());
        let (buf, n) = encode(&ch);
        let mut got = pb::Channel::default();
        got.decode_from_bytes(buf.get(..n).expect("slice"))
            .expect("decode");
        assert_eq!(got, ch);
        assert_eq!(got.settings(), Some(&settings));
    }

    #[test]
    fn mesh_packet_encrypted_and_rx_rssi_hazzer() {
        let mut pkt = pb::MeshPacket {
            from: 10,
            to: u32::MAX,
            channel: 8,
            id: 1,
            hop_limit: 3,
            hop_start: 3,
            rx_rssi: -73,
            payload_variant: Some(pb::MeshPacket_::PayloadVariant::Encrypted(
                heapless::Vec::from_slice(&[0xAA, 0xBB]).expect("ct"),
            )),
            ..pb::MeshPacket::default()
        };
        let (without, n0) = encode(&pkt);
        crate::has::set_rx_rssi(&mut pkt, -73);
        let (with, n1) = encode(&pkt);
        assert_ne!(without.get(..n0).expect("a"), with.get(..n1).expect("b"));
        let mut got = pb::MeshPacket::default();
        got.decode_from_bytes(with.get(..n1).expect("slice"))
            .expect("decode");
        assert_eq!(got, pkt);
        assert_eq!(got.rx_rssi(), Some(&-73));
    }

    #[test]
    fn heartbeat_and_hello_round_trip() {
        struct Case {
            name: &'static str,
            heartbeat: Option<u32>,
            hello: u32,
            hello_empty: bool,
        }
        let cases = [
            Case {
                name: "heartbeat_nonce",
                heartbeat: Some(9),
                hello: 1,
                hello_empty: false,
            },
            Case {
                name: "hello_v0_omitted",
                heartbeat: None,
                hello: 0,
                hello_empty: true,
            },
        ];
        for case in cases {
            if let Some(nonce) = case.heartbeat {
                let hb = pb::Heartbeat { nonce };
                let (buf, n) = encode(&hb);
                let mut got = pb::Heartbeat::default();
                got.decode_from_bytes(buf.get(..n).expect("slice"))
                    .expect("hb");
                assert_eq!(got, hb, "case: {}", case.name);
            }
            let hello = meshrs::Hello {
                version: case.hello,
            };
            let (buf, n) = encode(&hello);
            if case.hello_empty {
                assert_eq!(n, 0, "case: {}", case.name);
            }
            let mut got = meshrs::Hello::default();
            got.decode_from_bytes(buf.get(..n).expect("slice"))
                .expect("hello");
            assert_eq!(got, hello, "case: {}", case.name);
        }
    }

    #[test]
    fn truncated_and_wrong_wire_type() {
        let mut data = pb::Data::default();
        assert!(data.decode_from_bytes(&[0x08, 0x80]).is_err());
        assert!(
            data.decode_from_bytes(&[0x0D, 0x01, 0x00, 0x00, 0x00])
                .is_err()
        );
        let mut hello = meshrs::Hello::default();
        assert!(
            hello
                .decode_from_bytes(&[0x0D, 0x01, 0x00, 0x00, 0x00])
                .is_err()
        );
    }
}
