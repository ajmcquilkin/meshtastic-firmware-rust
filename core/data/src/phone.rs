// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{DecodeError, EncodeError, PortNum, borrow_bytes, encode_pb, map_decode};
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

pub const START1: u8 = 0x94;
pub const START2: u8 = 0xC3;
pub const HEADER_LEN: usize = 4;
pub const MAX_TO_FROM_RADIO: usize = 512;

const ADMIN_PORT: u32 = 6;
const TEXT_PORT: u32 = 1;
const CONFIG_LORA: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Truncated,
    Oversize,
    Magic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToRadio<'a> {
    WantConfig(u32),
    Disconnect,
    Heartbeat { nonce: u32 },
    SendText(&'a [u8]),
    SetLoraTx(bool),
    GetLoraConfig,
    Reboot { seconds: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromRadio<'a> {
    MyInfo { node_num: u32 },
    LoraTx { armed: bool },
    LogRecord(&'a [u8]),
    ConfigComplete(u32),
    Rebooted,
}

pub fn decode_to_radio(bytes: &[u8]) -> Result<ToRadio<'_>, DecodeError> {
    let mut msg = pb::ToRadio::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.payload_variant {
        Some(pb::ToRadio_::PayloadVariant::WantConfigId(id)) => Ok(ToRadio::WantConfig(id)),
        Some(pb::ToRadio_::PayloadVariant::Disconnect(_)) => Ok(ToRadio::Disconnect),
        Some(pb::ToRadio_::PayloadVariant::Heartbeat(hb)) => {
            Ok(ToRadio::Heartbeat { nonce: hb.nonce })
        }
        Some(pb::ToRadio_::PayloadVariant::Packet(pkt)) => decode_packet(bytes, pkt),
        None => Err(DecodeError::Truncated),
    }
}

fn decode_packet(src: &[u8], pkt: pb::MeshPacket) -> Result<ToRadio<'_>, DecodeError> {
    let Some(pb::MeshPacket_::PayloadVariant::Decoded(data)) = pkt.payload_variant else {
        return Err(DecodeError::BadWireType);
    };
    let payload = borrow_bytes(src, data.payload.as_slice());
    match data.portnum.0 {
        TEXT_PORT => Ok(ToRadio::SendText(payload)),
        ADMIN_PORT => decode_admin(payload),
        _ => Err(DecodeError::BadWireType),
    }
}

fn decode_admin(bytes: &[u8]) -> Result<ToRadio<'_>, DecodeError> {
    let mut msg = pb::AdminMessage::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.payload_variant {
        Some(pb::AdminMessage_::PayloadVariant::RebootSeconds(seconds)) => {
            Ok(ToRadio::Reboot { seconds })
        }
        Some(pb::AdminMessage_::PayloadVariant::GetConfigRequest(kind))
            if kind.0 == CONFIG_LORA =>
        {
            Ok(ToRadio::GetLoraConfig)
        }
        Some(pb::AdminMessage_::PayloadVariant::SetConfig(cfg)) => match cfg.payload_variant {
            Some(pb::Config_::PayloadVariant::Lora(lora)) => {
                Ok(ToRadio::SetLoraTx(lora.tx_enabled))
            }
            _ => Err(DecodeError::BadWireType),
        },
        _ => Err(DecodeError::BadWireType),
    }
}

pub fn encode_from_radio(msg: FromRadio<'_>, out: &mut [u8]) -> Result<usize, EncodeError> {
    let encoded = match msg {
        FromRadio::MyInfo { node_num } => pb::FromRadio {
            payload_variant: Some(pb::FromRadio_::PayloadVariant::MyInfo(pb::MyNodeInfo {
                my_node_num: node_num,
            })),
            ..pb::FromRadio::default()
        },
        FromRadio::LoraTx { armed } => pb::FromRadio {
            payload_variant: Some(pb::FromRadio_::PayloadVariant::Config(pb::Config {
                payload_variant: Some(pb::Config_::PayloadVariant::Lora(pb::Config_::LoRaConfig {
                    tx_enabled: armed,
                })),
            })),
            ..pb::FromRadio::default()
        },
        FromRadio::LogRecord(text) => {
            let s = core::str::from_utf8(text).map_err(|_| EncodeError::PayloadTooLong)?;
            let message = heapless::String::try_from(s).map_err(|_| EncodeError::PayloadTooLong)?;
            pb::FromRadio {
                payload_variant: Some(pb::FromRadio_::PayloadVariant::LogRecord(pb::LogRecord {
                    message,
                })),
                ..pb::FromRadio::default()
            }
        }
        FromRadio::ConfigComplete(id) => pb::FromRadio {
            payload_variant: Some(pb::FromRadio_::PayloadVariant::ConfigCompleteId(id)),
            ..pb::FromRadio::default()
        },
        FromRadio::Rebooted => pb::FromRadio {
            payload_variant: Some(pb::FromRadio_::PayloadVariant::Rebooted(true)),
            ..pb::FromRadio::default()
        },
    };
    encode_pb(&encoded, out)
}

pub fn encode_to_radio_want_config(id: u32, out: &mut [u8]) -> Result<usize, EncodeError> {
    let msg = pb::ToRadio {
        payload_variant: Some(pb::ToRadio_::PayloadVariant::WantConfigId(id)),
    };
    encode_pb(&msg, out)
}

pub fn encode_to_radio_heartbeat(nonce: u32, out: &mut [u8]) -> Result<usize, EncodeError> {
    let msg = pb::ToRadio {
        payload_variant: Some(pb::ToRadio_::PayloadVariant::Heartbeat(pb::Heartbeat {
            nonce,
        })),
    };
    encode_pb(&msg, out)
}

pub fn encode_to_radio_text(text: &[u8], out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_to_radio_decoded(PortNum::TEXT_MESSAGE_APP, text, out)
}

pub fn encode_to_radio_set_lora_tx(armed: bool, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetConfig(pb::Config {
            payload_variant: Some(pb::Config_::PayloadVariant::Lora(pb::Config_::LoRaConfig {
                tx_enabled: armed,
            })),
        })),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_get_lora_config(out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::GetConfigRequest(
            pb::AdminMessage_::ConfigType(CONFIG_LORA),
        )),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_reboot(seconds: i32, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::RebootSeconds(seconds)),
    };
    encode_admin_packet(&admin, out)
}

fn encode_admin_packet(admin: &pb::AdminMessage, out: &mut [u8]) -> Result<usize, EncodeError> {
    let mut payload = [0u8; crate::MAX_PAYLOAD];
    let n = encode_pb(admin, &mut payload)?;
    let bytes = payload.get(..n).ok_or(EncodeError::BufferFull)?;
    encode_to_radio_decoded(PortNum::ADMIN_APP, bytes, out)
}

fn encode_to_radio_decoded(
    port: PortNum,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let data = pb::Data {
        portnum: pb::PortNum(port.as_u32()),
        payload: heapless::Vec::from_slice(payload).map_err(|_| EncodeError::PayloadTooLong)?,
        ..pb::Data::default()
    };
    let pkt = pb::MeshPacket {
        payload_variant: Some(pb::MeshPacket_::PayloadVariant::Decoded(data)),
        ..pb::MeshPacket::default()
    };
    let msg = pb::ToRadio {
        payload_variant: Some(pb::ToRadio_::PayloadVariant::Packet(pkt)),
    };
    encode_pb(&msg, out)
}

pub fn encode_frame(payload: &[u8], out: &mut [u8]) -> Result<usize, FrameError> {
    if payload.len() > MAX_TO_FROM_RADIO {
        return Err(FrameError::Oversize);
    }
    let total = HEADER_LEN.saturating_add(payload.len());
    let dst = out.get_mut(..total).ok_or(FrameError::Truncated)?;
    let len = u16::try_from(payload.len()).map_err(|_| FrameError::Oversize)?;
    let be = len.to_be_bytes();
    let hi = *be.first().ok_or(FrameError::Truncated)?;
    let lo = *be.get(1).ok_or(FrameError::Truncated)?;
    if let Some(b) = dst.get_mut(0) {
        *b = START1;
    }
    if let Some(b) = dst.get_mut(1) {
        *b = START2;
    }
    if let Some(b) = dst.get_mut(2) {
        *b = hi;
    }
    if let Some(b) = dst.get_mut(3) {
        *b = lo;
    }
    let body = dst.get_mut(HEADER_LEN..).ok_or(FrameError::Truncated)?;
    if body.len() != payload.len() {
        return Err(FrameError::Truncated);
    }
    body.copy_from_slice(payload);
    Ok(total)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameState {
    Start1,
    Start2,
    LenHi,
    LenLo,
    Payload,
}

pub struct FrameDecoder {
    state: FrameState,
    len: usize,
    fill: usize,
    buf: [u8; MAX_TO_FROM_RADIO],
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    pub const fn new() -> Self {
        Self {
            state: FrameState::Start1,
            len: 0,
            fill: 0,
            buf: [0; MAX_TO_FROM_RADIO],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn push(&mut self, byte: u8) -> Result<Option<&[u8]>, FrameError> {
        match self.state {
            FrameState::Start1 => {
                if byte == START1 {
                    self.state = FrameState::Start2;
                }
                Ok(None)
            }
            FrameState::Start2 => {
                if byte == START2 {
                    self.state = FrameState::LenHi;
                    Ok(None)
                } else if byte == START1 {
                    Ok(None)
                } else {
                    self.state = FrameState::Start1;
                    Err(FrameError::Magic)
                }
            }
            FrameState::LenHi => {
                self.len = usize::from(byte) << 8;
                self.state = FrameState::LenLo;
                Ok(None)
            }
            FrameState::LenLo => {
                self.len |= usize::from(byte);
                if self.len == 0 || self.len > MAX_TO_FROM_RADIO {
                    self.reset();
                    return Err(FrameError::Oversize);
                }
                self.fill = 0;
                self.state = FrameState::Payload;
                Ok(None)
            }
            FrameState::Payload => {
                if let Some(slot) = self.buf.get_mut(self.fill) {
                    *slot = byte;
                    self.fill = self.fill.saturating_add(1);
                } else {
                    self.reset();
                    return Err(FrameError::Oversize);
                }
                if self.fill == self.len {
                    self.state = FrameState::Start1;
                    let n = self.len;
                    self.fill = 0;
                    self.len = 0;
                    return Ok(self.buf.get(..n));
                }
                Ok(None)
            }
        }
    }
}

pub const MOTA_MAGIC: &[u8; 4] = b"MOTA";

pub fn looks_like_phoneapi(prefix: &[u8]) -> bool {
    match prefix {
        [START1, START2, ..] => true,
        [START1] => false,
        _ => false,
    }
}

pub fn looks_like_mota(prefix: &[u8]) -> bool {
    prefix.len() >= 4 && prefix.get(..4) == Some(MOTA_MAGIC.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip_to(msg: ToRadio<'_>) {
        let mut buf = [0u8; MAX_TO_FROM_RADIO];
        let n = match msg {
            ToRadio::WantConfig(id) => encode_to_radio_want_config(id, &mut buf).unwrap(),
            ToRadio::Heartbeat { nonce } => encode_to_radio_heartbeat(nonce, &mut buf).unwrap(),
            ToRadio::SendText(t) => encode_to_radio_text(t, &mut buf).unwrap(),
            ToRadio::SetLoraTx(armed) => encode_to_radio_set_lora_tx(armed, &mut buf).unwrap(),
            ToRadio::GetLoraConfig => encode_to_radio_get_lora_config(&mut buf).unwrap(),
            ToRadio::Reboot { seconds } => encode_to_radio_reboot(seconds, &mut buf).unwrap(),
            ToRadio::Disconnect => panic!("disconnect encode not used in tests"),
        };
        let got = decode_to_radio(buf.get(..n).unwrap()).unwrap();
        assert_eq!(got, msg);
    }

    #[test]
    fn want_config_round_trip() {
        round_trip_to(ToRadio::WantConfig(7));
    }

    #[test]
    fn heartbeat_round_trip() {
        round_trip_to(ToRadio::Heartbeat { nonce: 9 });
    }

    #[test]
    fn text_and_admin_round_trip() {
        round_trip_to(ToRadio::SendText(b"hi"));
        round_trip_to(ToRadio::SetLoraTx(true));
        round_trip_to(ToRadio::SetLoraTx(false));
        round_trip_to(ToRadio::GetLoraConfig);
        round_trip_to(ToRadio::Reboot { seconds: 1 });
    }

    #[test]
    fn want_config_field3_varint() {
        let mut buf = [0u8; 16];
        let n = encode_to_radio_want_config(1, &mut buf).unwrap();
        assert_eq!(buf.get(..n).unwrap(), &[0x18, 0x01]);
    }

    #[test]
    fn frame_round_trip_bytewise() {
        let mut payload = [0u8; 8];
        let n = encode_to_radio_want_config(3, &mut payload).unwrap();
        let payload = payload.get(..n).unwrap();
        let mut framed = [0u8; 32];
        let flen = encode_frame(payload, &mut framed).unwrap();
        assert_eq!(framed.first().copied(), Some(START1));
        assert_eq!(framed.get(1).copied(), Some(START2));
        let mut dec = FrameDecoder::new();
        let mut got = None;
        for b in framed.get(..flen).unwrap() {
            got = dec.push(*b).unwrap();
        }
        assert_eq!(got, Some(payload));
    }

    #[test]
    fn frame_rejects_bad_magic() {
        let mut dec = FrameDecoder::new();
        assert_eq!(dec.push(START1).unwrap(), None);
        assert_eq!(dec.push(0x00), Err(FrameError::Magic));
    }

    #[test]
    fn frame_rejects_oversize_len() {
        let mut dec = FrameDecoder::new();
        assert_eq!(dec.push(START1).unwrap(), None);
        assert_eq!(dec.push(START2).unwrap(), None);
        assert_eq!(dec.push(0x02).unwrap(), None);
        assert_eq!(dec.push(0x01), Err(FrameError::Oversize));
    }

    #[test]
    fn mota_and_phoneapi_peek() {
        assert!(looks_like_mota(b"MOTAxxxx"));
        assert!(!looks_like_mota(b"\x94\xc3\x00\x01"));
        assert!(looks_like_phoneapi(&[START1, START2, 0, 1]));
        assert!(!looks_like_phoneapi(b"MOTA"));
    }

    #[test]
    fn from_radio_lora_tx_encodes_config() {
        let mut buf = [0u8; 64];
        let n = encode_from_radio(FromRadio::LoraTx { armed: true }, &mut buf).unwrap();
        let mut msg = pb::FromRadio::default();
        msg.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
        match msg.payload_variant {
            Some(pb::FromRadio_::PayloadVariant::Config(cfg)) => match cfg.payload_variant {
                Some(pb::Config_::PayloadVariant::Lora(lora)) => assert!(lora.tx_enabled),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }
}
