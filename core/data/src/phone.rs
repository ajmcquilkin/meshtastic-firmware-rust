// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::config::{DeviceConfig, LoRaConfig, ModemPreset, PersistError, RegionCode};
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
pub enum ConfigKind {
    Lora,
}

impl ConfigKind {
    pub const fn from_u32(n: u32) -> Option<Self> {
        match n {
            CONFIG_LORA => Some(Self::Lora),
            _ => None,
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Lora => CONFIG_LORA,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToRadio<'a> {
    WantConfig(u32),
    Disconnect,
    Heartbeat { nonce: u32 },
    SendText(&'a [u8]),
    SetConfig(DeviceConfig),
    GetConfig(ConfigKind),
    Reboot { seconds: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromRadio<'a> {
    MyInfo { node_num: u32 },
    Config(DeviceConfig),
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
        Some(pb::AdminMessage_::PayloadVariant::GetConfigRequest(kind)) => {
            let kind = ConfigKind::from_u32(kind.0).ok_or(DecodeError::BadWireType)?;
            Ok(ToRadio::GetConfig(kind))
        }
        Some(pb::AdminMessage_::PayloadVariant::SetConfig(cfg)) => {
            Ok(ToRadio::SetConfig(device_config_from_pb(&cfg)?))
        }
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
        FromRadio::Config(cfg) => pb::FromRadio {
            payload_variant: Some(pb::FromRadio_::PayloadVariant::Config(config_to_pb(cfg))),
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

pub fn encode_to_radio_set_config(cfg: DeviceConfig, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetConfig(config_to_pb(
            cfg,
        ))),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_get_config(kind: ConfigKind, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::GetConfigRequest(
            pb::AdminMessage_::ConfigType(kind.as_u32()),
        )),
    };
    encode_admin_packet(&admin, out)
}

fn config_to_pb(cfg: DeviceConfig) -> pb::Config {
    pb::Config {
        payload_variant: Some(pb::Config_::PayloadVariant::Lora(pb::Config_::LoRaConfig {
            tx_enabled: cfg.lora.tx_enabled,
            use_preset: true,
            modem_preset: pb::Config_::LoRaConfig_::ModemPreset(cfg.lora.modem_preset.as_u32()),
            region: pb::Config_::LoRaConfig_::RegionCode(cfg.lora.region.as_u32()),
        })),
    }
}

fn device_config_from_pb(cfg: &pb::Config) -> Result<DeviceConfig, DecodeError> {
    match cfg.payload_variant {
        Some(pb::Config_::PayloadVariant::Lora(lora)) => {
            let region = u8::try_from(lora.region.0)
                .ok()
                .and_then(RegionCode::from_u8)
                .ok_or(DecodeError::BadWireType)?;
            let modem_preset = u8::try_from(lora.modem_preset.0)
                .ok()
                .and_then(ModemPreset::from_u8)
                .ok_or(DecodeError::BadWireType)?;
            let cfg = DeviceConfig {
                lora: LoRaConfig {
                    tx_enabled: lora.tx_enabled,
                    region,
                    modem_preset,
                },
            };
            cfg.validate().map_err(map_persist)?;
            Ok(cfg)
        }
        _ => Err(DecodeError::BadWireType),
    }
}

fn map_persist(err: PersistError) -> DecodeError {
    match err {
        PersistError::Invalid | PersistError::Corrupt => DecodeError::BadWireType,
        PersistError::BufferFull => DecodeError::PayloadTooLong,
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    PhoneApi,
    Mota,
}

pub struct StreamScan {
    mota: u8,
    phone: u8,
}

impl Default for StreamScan {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamScan {
    pub const fn new() -> Self {
        Self { mota: 0, phone: 0 }
    }

    pub fn push(&mut self, byte: u8) -> Option<StreamKind> {
        let expect = MOTA_MAGIC.get(usize::from(self.mota)).copied();
        if expect == Some(byte) {
            self.mota = self.mota.saturating_add(1);
            if self.mota == 4 {
                return Some(StreamKind::Mota);
            }
        } else if MOTA_MAGIC.first().copied() == Some(byte) {
            self.mota = 1;
        } else {
            self.mota = 0;
        }
        match self.phone {
            0 if byte == START1 => self.phone = 1,
            1 if byte == START2 => return Some(StreamKind::PhoneApi),
            1 if byte == START1 => {}
            _ => self.phone = 0,
        }
        None
    }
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
            ToRadio::SetConfig(cfg) => encode_to_radio_set_config(cfg, &mut buf).unwrap(),
            ToRadio::GetConfig(kind) => encode_to_radio_get_config(kind, &mut buf).unwrap(),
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
        let on = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
            },
        };
        round_trip_to(ToRadio::SetConfig(on));
        round_trip_to(ToRadio::SetConfig(DeviceConfig::FACTORY));
        round_trip_to(ToRadio::GetConfig(ConfigKind::Lora));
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
    fn from_radio_config_encodes_lora() {
        let mut buf = [0u8; 64];
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
            },
        };
        let n = encode_from_radio(FromRadio::Config(cfg), &mut buf).unwrap();
        let mut msg = pb::FromRadio::default();
        msg.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
        match msg.payload_variant {
            Some(pb::FromRadio_::PayloadVariant::Config(got)) => match got.payload_variant {
                Some(pb::Config_::PayloadVariant::Lora(lora)) => {
                    assert!(lora.tx_enabled);
                    assert_eq!(lora.region.0, 1);
                    assert_eq!(lora.modem_preset.0, 0);
                }
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stream_scan_skips_wake_then_phoneapi() {
        let mut scan = StreamScan::new();
        for _ in 0..32 {
            assert_eq!(scan.push(START2), None);
        }
        assert_eq!(scan.push(START1), None);
        assert_eq!(scan.push(START2), Some(StreamKind::PhoneApi));
    }

    #[test]
    fn stream_scan_mota() {
        let mut scan = StreamScan::new();
        assert_eq!(scan.push(b'M'), None);
        assert_eq!(scan.push(b'O'), None);
        assert_eq!(scan.push(b'T'), None);
        assert_eq!(scan.push(b'A'), Some(StreamKind::Mota));
    }
}
