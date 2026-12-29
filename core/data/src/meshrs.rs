// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::classify::{Addressing, HeardSlot, RxMeta};
use crate::config::{ConfigExt, FirehoseMode};
use crate::phone::MAX_TO_FROM_RADIO;
use crate::{DecodeError, EncodeError, encode_pb, map_decode};
use mesh_pb::has;
use mesh_pb::meshrs::meshrs_::v1_ as m;
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

pub const MESHRS_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshrsToRadio {
    Hello { version: u32 },
    SetConfig(ConfigExt),
    GetConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshrsFromRadio {
    Hello { version: u32 },
    Config(ConfigExt),
    DropCount(u32),
}

pub fn decode_meshrs_to_radio(bytes: &[u8]) -> Result<MeshrsToRadio, DecodeError> {
    let mut msg = m::ToRadio::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.payload {
        Some(m::ToRadio_::Payload::Hello(h)) => Ok(MeshrsToRadio::Hello { version: h.version }),
        Some(m::ToRadio_::Payload::SetConfig(cfg)) => {
            let mode = FirehoseMode::from_u8(u8::try_from(cfg.firehose_mode.0).ok().unwrap_or(255))
                .ok_or(DecodeError::BadWireType)?;
            Ok(MeshrsToRadio::SetConfig(ConfigExt {
                firehose_mode: mode,
            }))
        }
        Some(m::ToRadio_::Payload::GetConfig(_)) => Ok(MeshrsToRadio::GetConfig),
        None => Err(DecodeError::Truncated),
    }
}

pub fn encode_meshrs_to_radio(msg: MeshrsToRadio, out: &mut [u8]) -> Result<usize, EncodeError> {
    let payload = match msg {
        MeshrsToRadio::Hello { version } => Some(m::ToRadio_::Payload::Hello(m::Hello { version })),
        MeshrsToRadio::SetConfig(cfg) => Some(m::ToRadio_::Payload::SetConfig(m::ConfigExt {
            firehose_mode: m::FirehoseMode(i32::from(cfg.firehose_mode.as_u8())),
        })),
        MeshrsToRadio::GetConfig => Some(m::ToRadio_::Payload::GetConfig(true)),
    };
    encode_pb(&m::ToRadio { payload }, out)
}

pub fn encode_meshrs_from_radio(
    msg: MeshrsFromRadio,
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let payload = match msg {
        MeshrsFromRadio::Hello { version } => {
            Some(m::FromRadio_::Payload::Hello(m::Hello { version }))
        }
        MeshrsFromRadio::Config(cfg) => Some(m::FromRadio_::Payload::Config(m::ConfigExt {
            firehose_mode: m::FirehoseMode(i32::from(cfg.firehose_mode.as_u8())),
        })),
        MeshrsFromRadio::DropCount(n) => Some(m::FromRadio_::Payload::DropCount(n)),
    };
    encode_pb(&m::FromRadio { payload }, out)
}

pub fn encode_meshrs_heard(slot: &HeardSlot, out: &mut [u8]) -> Result<usize, EncodeError> {
    let mut packet = [0u8; MAX_TO_FROM_RADIO];
    let n = encode_mesh_packet(slot, &mut packet)?;
    let bytes = packet.get(..n).ok_or(EncodeError::BufferFull)?;
    let mut heard = m::Heard {
        addressing: m::Addressing(i32::from(slot.addressing.as_u8())),
        ..m::Heard::default()
    };
    heard
        .packet
        .extend_from_slice(bytes)
        .map_err(|_| EncodeError::PayloadTooLong)?;
    has::set_meta(
        &mut heard,
        m::RxMeta {
            duplicate: slot.meta.duplicate,
            relayed_by_us: slot.meta.relayed_by_us,
            rssi: i32::from(slot.meta.rssi_dbm),
            snr: i32::from(slot.meta.snr_quarter_db),
        },
    );
    encode_pb(
        &m::FromRadio {
            payload: Some(m::FromRadio_::Payload::Heard(heard)),
        },
        out,
    )
}

pub fn decode_meshrs_from_radio_drop_count(bytes: &[u8]) -> Result<u32, DecodeError> {
    let mut msg = m::FromRadio::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.payload {
        Some(m::FromRadio_::Payload::DropCount(n)) => Ok(n),
        _ => Err(DecodeError::BadWireType),
    }
}

pub fn decode_meshrs_heard(
    bytes: &[u8],
) -> Result<(Addressing, RxMeta, heapless::Vec<u8, 512>), DecodeError> {
    let mut msg = m::FromRadio::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.payload {
        Some(m::FromRadio_::Payload::Heard(h)) => {
            let addressing = Addressing::from_u8(u8::try_from(h.addressing.0).ok().unwrap_or(255))
                .ok_or(DecodeError::BadWireType)?;
            let meta = RxMeta {
                duplicate: h.meta.duplicate,
                relayed_by_us: h.meta.relayed_by_us,
                rssi_dbm: i16::try_from(h.meta.rssi).map_err(|_| DecodeError::BadWireType)?,
                snr_quarter_db: i8::try_from(h.meta.snr).map_err(|_| DecodeError::BadWireType)?,
            };
            Ok((addressing, meta, h.packet))
        }
        _ => Err(DecodeError::BadWireType),
    }
}

pub fn encode_stock_packet(
    id: u32,
    slot: &HeardSlot,
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let pkt = mesh_packet_pb(slot)?;
    encode_pb(
        &pb::FromRadio {
            id,
            payload_variant: Some(pb::FromRadio_::PayloadVariant::Packet(pkt)),
        },
        out,
    )
}

fn encode_mesh_packet(slot: &HeardSlot, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_pb(&mesh_packet_pb(slot)?, out)
}

fn mesh_packet_pb(slot: &HeardSlot) -> Result<pb::MeshPacket, EncodeError> {
    let payload_variant = if slot.decrypted {
        let data = crate::Data::decode(slot.payload()).map_err(|_| EncodeError::PayloadTooLong)?;
        Some(pb::MeshPacket_::PayloadVariant::Decoded(pb::Data {
            portnum: pb::PortNum(data.portnum.as_u32()),
            payload: heapless::Vec::from_slice(data.payload)
                .map_err(|_| EncodeError::PayloadTooLong)?,
            want_response: data.want_response,
            dest: data.dest,
            source: data.source,
            request_id: data.request_id,
            reply_id: data.reply_id,
            emoji: data.emoji,
            bitfield: data.bitfield,
        }))
    } else {
        Some(pb::MeshPacket_::PayloadVariant::Encrypted(
            heapless::Vec::from_slice(slot.payload()).map_err(|_| EncodeError::PayloadTooLong)?,
        ))
    };
    let mut pkt = pb::MeshPacket {
        from: slot.from,
        to: slot.to,
        channel: u32::from(slot.channel),
        id: slot.id,
        hop_limit: u32::from(slot.hop_limit),
        want_ack: slot.want_ack,
        via_mqtt: slot.via_mqtt,
        hop_start: u32::from(slot.hop_start),
        next_hop: u32::from(slot.next_hop),
        relay_node: u32::from(slot.relay_node),
        rx_snr: f32::from(slot.meta.snr_quarter_db) / 4.0,
        payload_variant,
        ..pb::MeshPacket::default()
    };
    has::set_rx_rssi(&mut pkt, i32::from(slot.meta.rssi_dbm));
    Ok(pkt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::HeardSlot;
    use crate::{START1, START2, START2_MESHR, decode_from_radio, encode_frame, encode_frame_kind};

    fn slot(addr: Addressing, dupe: bool, decrypted: bool, payload: &[u8]) -> HeardSlot {
        HeardSlot::new(
            addr,
            RxMeta {
                duplicate: dupe,
                relayed_by_us: true,
                rssi_dbm: -91,
                snr_quarter_db: 8,
            },
            decrypted,
            crate::HeardIds {
                from: 0x11,
                to: 0x22,
                id: 7,
                channel: 8,
                hop_limit: 3,
                hop_start: 3,
                want_ack: false,
                via_mqtt: false,
                next_hop: 0,
                relay_node: 0x11,
            },
            payload,
        )
        .unwrap()
    }

    #[test]
    fn to_radio_round_trips() {
        struct Case {
            name: &'static str,
            msg: MeshrsToRadio,
        }
        let cases = [
            Case {
                name: "hello_v1",
                msg: MeshrsToRadio::Hello { version: 1 },
            },
            Case {
                name: "hello_v0",
                msg: MeshrsToRadio::Hello { version: 0 },
            },
            Case {
                name: "get_config",
                msg: MeshrsToRadio::GetConfig,
            },
            Case {
                name: "set_addressed",
                msg: MeshrsToRadio::SetConfig(ConfigExt {
                    firehose_mode: FirehoseMode::ADDRESSED,
                }),
            },
            Case {
                name: "set_all",
                msg: MeshrsToRadio::SetConfig(ConfigExt {
                    firehose_mode: FirehoseMode::ALL,
                }),
            },
        ];
        let mut buf = [0u8; 32];
        for case in cases {
            let n = encode_meshrs_to_radio(case.msg, &mut buf).unwrap();
            assert_eq!(
                decode_meshrs_to_radio(buf.get(..n).unwrap()).unwrap(),
                case.msg,
                "case: {}",
                case.name
            );
        }
        assert_eq!(
            decode_meshrs_to_radio(&[]),
            Err(DecodeError::Truncated),
            "case: empty"
        );
    }

    #[test]
    fn from_radio_round_trips() {
        struct Case {
            name: &'static str,
            msg: MeshrsFromRadio,
        }
        let cases = [
            Case {
                name: "hello",
                msg: MeshrsFromRadio::Hello {
                    version: MESHRS_VERSION,
                },
            },
            Case {
                name: "config_all",
                msg: MeshrsFromRadio::Config(ConfigExt {
                    firehose_mode: FirehoseMode::ALL,
                }),
            },
            Case {
                name: "drop_count",
                msg: MeshrsFromRadio::DropCount(7),
            },
        ];
        let mut buf = [0u8; 32];
        for case in cases {
            let n = encode_meshrs_from_radio(case.msg, &mut buf).unwrap();
            match case.msg {
                MeshrsFromRadio::DropCount(want) => {
                    assert_eq!(
                        decode_meshrs_from_radio_drop_count(buf.get(..n).unwrap()).unwrap(),
                        want,
                        "case: {}",
                        case.name
                    );
                }
                MeshrsFromRadio::Hello { version } => {
                    let mut msg = m::FromRadio::default();
                    msg.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
                    assert_eq!(
                        msg.payload,
                        Some(m::FromRadio_::Payload::Hello(m::Hello { version })),
                        "case: {}",
                        case.name
                    );
                }
                MeshrsFromRadio::Config(ext) => {
                    let mut msg = m::FromRadio::default();
                    msg.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
                    assert_eq!(
                        msg.payload,
                        Some(m::FromRadio_::Payload::Config(m::ConfigExt {
                            firehose_mode: m::FirehoseMode(i32::from(ext.firehose_mode.as_u8())),
                        })),
                        "case: {}",
                        case.name
                    );
                }
            }
        }
    }

    #[test]
    fn heard_carries_rxmeta_and_opaque_ciphertext() {
        let s = slot(Addressing::Opaque, false, false, b"\x00cipher");
        let mut buf = [0u8; 256];
        let n = encode_meshrs_heard(&s, &mut buf).unwrap();
        let (addr, meta, pkt) = decode_meshrs_heard(buf.get(..n).unwrap()).unwrap();
        assert_eq!(addr, Addressing::Opaque);
        assert_eq!(
            meta,
            RxMeta {
                duplicate: false,
                relayed_by_us: true,
                rssi_dbm: -91,
                snr_quarter_db: 8,
            }
        );
        assert!(!pkt.is_empty());
    }

    #[test]
    fn heard_round_trips_every_addressing() {
        struct Case {
            name: &'static str,
            addr: Addressing,
        }
        let cases = [
            Case {
                name: "to_us",
                addr: Addressing::ToUs,
            },
            Case {
                name: "broadcast",
                addr: Addressing::Broadcast,
            },
            Case {
                name: "overheard",
                addr: Addressing::Overheard,
            },
            Case {
                name: "opaque",
                addr: Addressing::Opaque,
            },
        ];
        let mut buf = [0u8; 256];
        for case in cases {
            let s = slot(case.addr, true, false, b"ct");
            let n = encode_meshrs_heard(&s, &mut buf).unwrap();
            let (addr, meta, pkt) = decode_meshrs_heard(buf.get(..n).unwrap()).unwrap();
            assert_eq!(addr, case.addr, "case: {}", case.name);
            assert_eq!(
                meta,
                RxMeta {
                    duplicate: true,
                    relayed_by_us: true,
                    rssi_dbm: -91,
                    snr_quarter_db: 8,
                },
                "case: {}",
                case.name
            );
            assert!(!pkt.is_empty(), "case: {}", case.name);
        }
        assert_eq!(
            decode_meshrs_heard(&[]),
            Err(DecodeError::BadWireType),
            "case: empty"
        );
        let n = encode_meshrs_from_radio(
            MeshrsFromRadio::Hello {
                version: MESHRS_VERSION,
            },
            &mut buf,
        )
        .unwrap();
        assert_eq!(
            decode_meshrs_from_radio_drop_count(buf.get(..n).unwrap()),
            Err(DecodeError::BadWireType),
            "case: hello_as_drop"
        );
    }

    #[test]
    fn stock_packet_is_c3_fromradio() {
        let data = crate::Data {
            portnum: crate::PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield: Some(0),
            ..crate::Data::default()
        };
        let mut encoded = [0u8; 64];
        let n = data.encode(&mut encoded).unwrap();
        let s = slot(
            Addressing::Broadcast,
            false,
            true,
            encoded.get(..n).unwrap(),
        );
        let mut buf = [0u8; 256];
        let n = encode_stock_packet(1, &s, &mut buf).unwrap();
        match decode_from_radio(buf.get(..n).unwrap()).unwrap() {
            crate::DecodedFromRadio::Other { radio_id } => assert_eq!(radio_id, 1),
            other => panic!("{other:?}"),
        }
        let mut framed = [0u8; 260];
        let flen = encode_frame(buf.get(..n).unwrap(), &mut framed).unwrap();
        assert_eq!(framed.first().copied(), Some(START1));
        assert_eq!(framed.get(1).copied(), Some(START2));
        let mut c4 = [0u8; 260];
        let c4n =
            encode_frame_kind(crate::FrameKind::Meshrs, buf.get(..n).unwrap(), &mut c4).unwrap();
        assert_eq!(c4.get(1).copied(), Some(START2_MESHR));
        assert_ne!(framed.get(..flen).unwrap(), c4.get(..c4n).unwrap());
    }

    #[test]
    fn drop_count_round_trip() {
        let mut buf = [0u8; 16];
        let n = encode_meshrs_from_radio(MeshrsFromRadio::DropCount(7), &mut buf).unwrap();
        assert_eq!(
            decode_meshrs_from_radio_drop_count(buf.get(..n).unwrap()).unwrap(),
            7
        );
    }
}
