// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::config::{
    DeviceConfig, LoRaConfig, LoRaPatch, LocSource, ModemPreset, Owner, PersistError, RegionCode,
    SavedPosition,
};
use crate::{Data, DecodeError, EncodeError, PortNum, borrow_bytes, encode_pb, map_decode};
use mesh_pb::has;
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

pub const START1: u8 = 0x94;
pub const START2: u8 = 0xC3;
pub const START2_MESHR: u8 = 0xC4;
pub const HEADER_LEN: usize = 4;
pub const MAX_TO_FROM_RADIO: usize = 512;

const ADMIN_PORT: u32 = 6;
const CONFIG_LORA: u32 = 5;
const ADMIN_SET_CONFIG: u32 = 34;
const CONFIG_LORA_FIELD: u32 = 6;
const LORA_USE_PRESET: u32 = 1;
const LORA_MODEM_PRESET: u32 = 2;
const LORA_REGION: u32 = 7;
const LORA_HOP_LIMIT: u32 = 8;
const LORA_TX_ENABLED: u32 = 9;
pub const HW_MODEL_RAK4631: u32 = 9;
pub(crate) const CHANNEL_ROLE_PRIMARY: u32 = 1;
pub const WANT_CONFIG_FRAMES: usize = 5;
const FIRMWARE_VERSION: &str = "0.0.0-rust";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Truncated,
    Oversize,
    Magic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    PhoneApi,
    Meshrs,
}

impl FrameKind {
    pub const fn start2(self) -> u8 {
        match self {
            Self::PhoneApi => START2,
            Self::Meshrs => START2_MESHR,
        }
    }

    const fn from_start2(b: u8) -> Option<Self> {
        match b {
            START2 => Some(Self::PhoneApi),
            START2_MESHR => Some(Self::Meshrs),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedFrame<'a> {
    pub kind: FrameKind,
    pub payload: &'a [u8],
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
pub struct ClientPacket<'a> {
    pub to: u32,
    pub channel: u32,
    pub id: u32,
    pub hop_limit: u32,
    pub want_ack: bool,
    pub data: Data<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutingError {
    None,
    MaxRetransmit,
}

impl RoutingError {
    pub const NONE: Self = Self::None;
    pub const MAX_RETRANSMIT: Self = Self::MaxRetransmit;

    pub const fn from_u32(n: u32) -> Option<Self> {
        match n {
            0 => Some(Self::None),
            5 => Some(Self::MaxRetransmit),
            _ => None,
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::None => 0,
            Self::MaxRetransmit => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToRadio<'a> {
    WantConfig(u32),
    Disconnect,
    Heartbeat { nonce: u32 },
    Packet(ClientPacket<'a>),
    SetConfig(LoRaPatch),
    GetConfig(ConfigKind),
    SetOwner(Owner),
    SetFixedPosition(SavedPosition),
    RemoveFixedPosition,
    SetTime { unix_secs: u32 },
    Reboot { seconds: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromRadio<'a> {
    MyInfo { node_num: u32 },
    NodeInfo { node_num: u32, owner: Owner },
    Metadata,
    Config(DeviceConfig),
    ChannelPrimary,
    LogRecord(&'a [u8]),
    ConfigComplete(u32),
    Rebooted,
    Packet(ClientPacket<'a>),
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
    if data.portnum.0 == ADMIN_PORT
        && let Ok(admin) = decode_admin(payload)
    {
        return Ok(admin);
    }
    Ok(ToRadio::Packet(ClientPacket {
        to: pkt.to,
        channel: pkt.channel,
        id: pkt.id,
        hop_limit: pkt.hop_limit,
        want_ack: pkt.want_ack,
        data: Data {
            portnum: PortNum::from_u32(data.portnum.0),
            payload,
            want_response: data.want_response,
            dest: data.dest,
            source: data.source,
            request_id: data.request_id,
            reply_id: data.reply_id,
            emoji: data.emoji,
            bitfield: data.bitfield,
        },
    }))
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
        Some(pb::AdminMessage_::PayloadVariant::SetConfig(_)) => {
            Ok(ToRadio::SetConfig(lora_patch_from_admin(bytes)?))
        }
        Some(pb::AdminMessage_::PayloadVariant::SetOwner(user)) => {
            Ok(ToRadio::SetOwner(owner_from_user(&user)?))
        }
        Some(pb::AdminMessage_::PayloadVariant::SetFixedPosition(pos)) => {
            Ok(ToRadio::SetFixedPosition(saved_from_pb(&pos)?))
        }
        Some(pb::AdminMessage_::PayloadVariant::RemoveFixedPosition(_)) => {
            Ok(ToRadio::RemoveFixedPosition)
        }
        Some(pb::AdminMessage_::PayloadVariant::SetTimeOnly(unix_secs)) => {
            Ok(ToRadio::SetTime { unix_secs })
        }
        _ => Err(DecodeError::BadWireType),
    }
}

fn saved_from_pb(pos: &pb::Position) -> Result<SavedPosition, DecodeError> {
    let latitude_i = pos.latitude_i.unwrap_or(0);
    let longitude_i = pos.longitude_i.unwrap_or(0);
    let precision_bits = match pos.precision_bits {
        0 => 32,
        n => u8::try_from(n).map_err(|_| DecodeError::BadWireType)?,
    };
    if precision_bits > 32 {
        return Err(DecodeError::BadWireType);
    }
    Ok(SavedPosition {
        latitude_i,
        longitude_i,
        altitude: pos.altitude,
        precision_bits,
        location_source: LocSource::MANUAL,
    })
}

fn owner_from_user(user: &pb::User) -> Result<Owner, DecodeError> {
    Owner::from_bytes(
        user.short_name.as_bytes(),
        user.long_name.as_bytes(),
        user.public_key.as_slice(),
    )
    .map_err(map_persist)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodedFromRadio {
    MyInfo { radio_id: u32, node_num: u32 },
    NodeInfo { radio_id: u32, node_num: u32 },
    Metadata { radio_id: u32 },
    Config { radio_id: u32, cfg: DeviceConfig },
    Channel { radio_id: u32 },
    LogRecord { radio_id: u32 },
    ConfigComplete { radio_id: u32, nonce: u32 },
    Other { radio_id: u32 },
}

pub fn decode_from_radio(bytes: &[u8]) -> Result<DecodedFromRadio, DecodeError> {
    let mut msg = pb::FromRadio::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    let radio_id = msg.id;
    match msg.payload_variant {
        Some(pb::FromRadio_::PayloadVariant::MyInfo(info)) => Ok(DecodedFromRadio::MyInfo {
            radio_id,
            node_num: info.my_node_num,
        }),
        Some(pb::FromRadio_::PayloadVariant::NodeInfo(info)) => Ok(DecodedFromRadio::NodeInfo {
            radio_id,
            node_num: info.num,
        }),
        Some(pb::FromRadio_::PayloadVariant::Metadata(_)) => {
            Ok(DecodedFromRadio::Metadata { radio_id })
        }
        Some(pb::FromRadio_::PayloadVariant::Config(cfg)) => Ok(DecodedFromRadio::Config {
            radio_id,
            cfg: device_config_from_pb(&cfg)?,
        }),
        Some(pb::FromRadio_::PayloadVariant::Channel(_)) => {
            Ok(DecodedFromRadio::Channel { radio_id })
        }
        Some(pb::FromRadio_::PayloadVariant::LogRecord(_)) => {
            Ok(DecodedFromRadio::LogRecord { radio_id })
        }
        Some(pb::FromRadio_::PayloadVariant::ConfigCompleteId(nonce)) => {
            Ok(DecodedFromRadio::ConfigComplete { radio_id, nonce })
        }
        _ => Ok(DecodedFromRadio::Other { radio_id }),
    }
}

pub fn encode_from_radio(msg: FromRadio<'_>, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_from_radio_id(0, msg, out)
}

pub fn encode_from_radio_id(
    id: u32,
    msg: FromRadio<'_>,
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let payload_variant = match msg {
        FromRadio::MyInfo { node_num } => {
            Some(pb::FromRadio_::PayloadVariant::MyInfo(pb::MyNodeInfo {
                my_node_num: node_num,
            }))
        }
        FromRadio::NodeInfo { node_num, owner } => Some(pb::FromRadio_::PayloadVariant::NodeInfo(
            node_info_to_pb(node_num, owner)?,
        )),
        FromRadio::Metadata => Some(pb::FromRadio_::PayloadVariant::Metadata(
            device_metadata_to_pb()?,
        )),
        FromRadio::Config(cfg) => Some(pb::FromRadio_::PayloadVariant::Config(config_to_pb(cfg))),
        FromRadio::ChannelPrimary => Some(pb::FromRadio_::PayloadVariant::Channel(
            primary_channel_to_pb()?,
        )),
        FromRadio::LogRecord(text) => {
            let s = core::str::from_utf8(text).map_err(|_| EncodeError::PayloadTooLong)?;
            let message = heapless::String::try_from(s).map_err(|_| EncodeError::PayloadTooLong)?;
            Some(pb::FromRadio_::PayloadVariant::LogRecord(pb::LogRecord {
                message,
            }))
        }
        FromRadio::ConfigComplete(nonce) => {
            Some(pb::FromRadio_::PayloadVariant::ConfigCompleteId(nonce))
        }
        FromRadio::Rebooted => Some(pb::FromRadio_::PayloadVariant::Rebooted(true)),
        FromRadio::Packet(pkt) => Some(pb::FromRadio_::PayloadVariant::Packet(
            client_packet_to_pb(pkt)?,
        )),
    };
    encode_pb(
        &pb::FromRadio {
            id,
            payload_variant,
        },
        out,
    )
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

pub fn encode_to_radio_packet(pkt: ClientPacket<'_>, out: &mut [u8]) -> Result<usize, EncodeError> {
    let msg = pb::ToRadio {
        payload_variant: Some(pb::ToRadio_::PayloadVariant::Packet(client_packet_to_pb(
            pkt,
        )?)),
    };
    encode_pb(&msg, out)
}

pub fn encode_routing(err: RoutingError, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_pb(
        &pb::Routing {
            variant: Some(pb::Routing_::Variant::ErrorReason(pb::Routing_::Error(
                err.as_u32(),
            ))),
        },
        out,
    )
}

pub fn decode_routing(bytes: &[u8]) -> Result<RoutingError, DecodeError> {
    if bytes.is_empty() {
        return Ok(RoutingError::None);
    }
    let mut msg = pb::Routing::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.variant {
        Some(pb::Routing_::Variant::ErrorReason(e)) => {
            RoutingError::from_u32(e.0).ok_or(DecodeError::BadWireType)
        }
        None => Ok(RoutingError::None),
    }
}

fn client_packet_to_pb(pkt: ClientPacket<'_>) -> Result<pb::MeshPacket, EncodeError> {
    if pkt.data.payload.len() > crate::MAX_PAYLOAD {
        return Err(EncodeError::PayloadTooLong);
    }
    let data = pb::Data {
        portnum: pb::PortNum(pkt.data.portnum.as_u32()),
        payload: heapless::Vec::from_slice(pkt.data.payload)
            .map_err(|_| EncodeError::PayloadTooLong)?,
        want_response: pkt.data.want_response,
        dest: pkt.data.dest,
        source: pkt.data.source,
        request_id: pkt.data.request_id,
        reply_id: pkt.data.reply_id,
        emoji: pkt.data.emoji,
        bitfield: pkt.data.bitfield,
    };
    Ok(pb::MeshPacket {
        to: pkt.to,
        channel: pkt.channel,
        id: pkt.id,
        hop_limit: pkt.hop_limit,
        want_ack: pkt.want_ack,
        payload_variant: Some(pb::MeshPacket_::PayloadVariant::Decoded(data)),
        ..pb::MeshPacket::default()
    })
}

pub fn encode_to_radio_set_config(cfg: DeviceConfig, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_admin_set_config_patch(cfg.into(), out)
}

fn encode_admin_set_config_patch(patch: LoRaPatch, out: &mut [u8]) -> Result<usize, EncodeError> {
    let mut lora = [0u8; 32];
    let ln = encode_lora_patch_bytes(patch, &mut lora)?;
    let lora_bytes = lora.get(..ln).ok_or(EncodeError::BufferFull)?;
    let mut cfg = [0u8; 40];
    let cn = encode_len_field(&mut cfg, CONFIG_LORA_FIELD, lora_bytes)?;
    let cfg_bytes = cfg.get(..cn).ok_or(EncodeError::BufferFull)?;
    let mut admin = [0u8; 48];
    let an = encode_len_field(&mut admin, ADMIN_SET_CONFIG, cfg_bytes)?;
    let admin_bytes = admin.get(..an).ok_or(EncodeError::BufferFull)?;
    encode_to_radio_decoded(PortNum::ADMIN_APP, admin_bytes, out)
}

fn encode_lora_patch_bytes(patch: LoRaPatch, out: &mut [u8]) -> Result<usize, EncodeError> {
    let mut i = 0usize;
    put_key_varint(out, &mut i, LORA_USE_PRESET, 1)?;
    if let Some(p) = patch.modem_preset {
        put_key_varint(out, &mut i, LORA_MODEM_PRESET, u64::from(p.as_u32()))?;
    }
    if let Some(r) = patch.region {
        put_key_varint(out, &mut i, LORA_REGION, u64::from(r.as_u32()))?;
    }
    if let Some(hop) = patch.hop_limit {
        put_key_varint(out, &mut i, LORA_HOP_LIMIT, u64::from(hop))?;
    }
    if let Some(tx) = patch.tx_enabled {
        put_key_varint(out, &mut i, LORA_TX_ENABLED, u64::from(tx))?;
    }
    Ok(i)
}

fn encode_len_field(out: &mut [u8], field: u32, inner: &[u8]) -> Result<usize, EncodeError> {
    let mut i = 0usize;
    put_varint(out, &mut i, (u64::from(field) << 3) | 2)?;
    put_varint(out, &mut i, inner.len() as u64)?;
    let dst = out
        .get_mut(i..i.saturating_add(inner.len()))
        .ok_or(EncodeError::BufferFull)?;
    dst.copy_from_slice(inner);
    Ok(i.saturating_add(inner.len()))
}

fn put_key_varint(out: &mut [u8], i: &mut usize, field: u32, val: u64) -> Result<(), EncodeError> {
    put_varint(out, i, u64::from(field) << 3)?;
    put_varint(out, i, val)
}

fn put_varint(out: &mut [u8], i: &mut usize, mut n: u64) -> Result<(), EncodeError> {
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        *out.get_mut(*i).ok_or(EncodeError::BufferFull)? = b;
        *i = i.saturating_add(1);
        if n == 0 {
            return Ok(());
        }
    }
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
            hop_limit: u32::from(cfg.lora.hop_limit),
        })),
    }
}

fn node_info_to_pb(node_num: u32, owner: Owner) -> Result<pb::NodeInfo, EncodeError> {
    let mut info = pb::NodeInfo {
        num: node_num,
        ..pb::NodeInfo::default()
    };
    has::set_user(&mut info, user_to_pb(node_num, owner)?);
    Ok(info)
}

pub fn encode_user(node_num: u32, owner: Owner, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_pb(&user_to_pb(node_num, owner)?, out)
}

pub fn decode_user_public_key(bytes: &[u8]) -> Result<[u8; 32], DecodeError> {
    let mut msg = pb::User::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    if msg.public_key.len() != 32 {
        return Err(DecodeError::BadWireType);
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(msg.public_key.as_slice());
    Ok(key)
}

fn user_to_pb(node_num: u32, owner: Owner) -> Result<pb::User, EncodeError> {
    let mut id = heapless::String::<16>::new();
    id.push('!').map_err(|_| EncodeError::PayloadTooLong)?;
    push_hex_u32(&mut id, node_num)?;
    let short_name = if owner.short_len == 0 {
        let mut s = heapless::String::<5>::new();
        push_hex_u16(&mut s, (node_num & 0xffff) as u16)?;
        s
    } else {
        let s =
            core::str::from_utf8(owner.short_bytes()).map_err(|_| EncodeError::PayloadTooLong)?;
        heapless::String::try_from(s).map_err(|_| EncodeError::PayloadTooLong)?
    };
    let long_name = if owner.long_len == 0 {
        heapless::String::try_from("RAK4631").map_err(|_| EncodeError::PayloadTooLong)?
    } else {
        let s =
            core::str::from_utf8(owner.long_bytes()).map_err(|_| EncodeError::PayloadTooLong)?;
        heapless::String::try_from(s).map_err(|_| EncodeError::PayloadTooLong)?
    };
    let public_key = heapless::Vec::from_slice(owner.public_key_bytes())
        .map_err(|_| EncodeError::PayloadTooLong)?;
    Ok(pb::User {
        id,
        long_name,
        short_name,
        hw_model: pb::HardwareModel(HW_MODEL_RAK4631),
        public_key,
    })
}

fn device_metadata_to_pb() -> Result<pb::DeviceMetadata, EncodeError> {
    let firmware_version =
        heapless::String::try_from(FIRMWARE_VERSION).map_err(|_| EncodeError::PayloadTooLong)?;
    Ok(pb::DeviceMetadata {
        firmware_version,
        hw_model: pb::HardwareModel(HW_MODEL_RAK4631),
    })
}

fn primary_channel_to_pb() -> Result<pb::Channel, EncodeError> {
    let mut psk = heapless::Vec::<u8, 32>::new();
    psk.push(1).map_err(|_| EncodeError::PayloadTooLong)?;
    let mut ch = pb::Channel {
        index: 0,
        role: pb::Channel_::Role(CHANNEL_ROLE_PRIMARY),
        ..pb::Channel::default()
    };
    has::set_settings(
        &mut ch,
        pb::ChannelSettings {
            psk,
            name: heapless::String::new(),
        },
    );
    Ok(ch)
}

fn push_hex_u32(out: &mut heapless::String<16>, n: u32) -> Result<(), EncodeError> {
    for b in n.to_be_bytes() {
        push_hex_byte(out, b)?;
    }
    Ok(())
}

fn push_hex_u16(out: &mut heapless::String<5>, n: u16) -> Result<(), EncodeError> {
    for b in n.to_be_bytes() {
        push_hex_byte(out, b)?;
    }
    Ok(())
}

fn push_hex_byte<const N: usize>(out: &mut heapless::String<N>, b: u8) -> Result<(), EncodeError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let hi = HEX.get(usize::from(b >> 4)).copied().unwrap_or(b'0');
    let lo = HEX.get(usize::from(b & 0x0f)).copied().unwrap_or(b'0');
    out.push(char::from(hi))
        .map_err(|_| EncodeError::PayloadTooLong)?;
    out.push(char::from(lo))
        .map_err(|_| EncodeError::PayloadTooLong)?;
    Ok(())
}

fn lora_patch_from_admin(bytes: &[u8]) -> Result<LoRaPatch, DecodeError> {
    let config = find_len_field(bytes, ADMIN_SET_CONFIG)?.ok_or(DecodeError::BadWireType)?;
    let lora = find_len_field(config, CONFIG_LORA_FIELD)?.ok_or(DecodeError::BadWireType)?;
    lora_patch_from_lora_bytes(lora)
}

fn lora_patch_from_lora_bytes(bytes: &[u8]) -> Result<LoRaPatch, DecodeError> {
    let mut patch = LoRaPatch::EMPTY;
    let mut i = 0usize;
    while i < bytes.len() {
        let tag = read_varint(bytes, &mut i)?;
        let field = (tag >> 3) as u32;
        let wt = (tag & 7) as u32;
        if wt != 0 {
            skip_value(bytes, &mut i, wt)?;
            continue;
        }
        let val = read_varint(bytes, &mut i)?;
        match field {
            LORA_MODEM_PRESET => {
                let n = u8::try_from(val).map_err(|_| DecodeError::BadWireType)?;
                patch.modem_preset = Some(ModemPreset::from_u8(n).ok_or(DecodeError::BadWireType)?);
            }
            LORA_REGION => {
                let n = u8::try_from(val).map_err(|_| DecodeError::BadWireType)?;
                patch.region = Some(RegionCode::from_u8(n).ok_or(DecodeError::BadWireType)?);
            }
            LORA_HOP_LIMIT => {
                let hop = if val == 0 {
                    crate::HOP_LIMIT_DEFAULT
                } else {
                    u8::try_from(val).map_err(|_| DecodeError::BadWireType)?
                };
                if hop == 0 || hop > crate::HOP_LIMIT_MAX {
                    return Err(DecodeError::BadWireType);
                }
                patch.hop_limit = Some(hop);
            }
            LORA_TX_ENABLED => patch.tx_enabled = Some(val != 0),
            _ => {}
        }
    }
    Ok(patch)
}

fn find_len_field(bytes: &[u8], want: u32) -> Result<Option<&[u8]>, DecodeError> {
    let mut i = 0usize;
    let mut found = None;
    while i < bytes.len() {
        let tag = read_varint(bytes, &mut i)?;
        let field = (tag >> 3) as u32;
        let wt = (tag & 7) as u32;
        if field == want && wt == 2 {
            let n = usize::try_from(read_varint(bytes, &mut i)?)
                .map_err(|_| DecodeError::LengthOverflow)?;
            let start = i;
            i = i.checked_add(n).ok_or(DecodeError::Truncated)?;
            found = Some(bytes.get(start..i).ok_or(DecodeError::Truncated)?);
        } else {
            skip_value(bytes, &mut i, wt)?;
        }
    }
    Ok(found)
}

fn read_varint(bytes: &[u8], i: &mut usize) -> Result<u64, DecodeError> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let b = *bytes.get(*i).ok_or(DecodeError::Truncated)?;
        *i = i.saturating_add(1);
        result |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(result);
        }
        shift = shift.saturating_add(7);
        if shift >= 64 {
            return Err(DecodeError::OverlongVarint);
        }
    }
    Err(DecodeError::OverlongVarint)
}

fn skip_value(bytes: &[u8], i: &mut usize, wt: u32) -> Result<(), DecodeError> {
    match wt {
        0 => {
            read_varint(bytes, i)?;
            Ok(())
        }
        1 => add_len(bytes, i, 8),
        2 => {
            let n =
                usize::try_from(read_varint(bytes, i)?).map_err(|_| DecodeError::LengthOverflow)?;
            add_len(bytes, i, n)
        }
        5 => add_len(bytes, i, 4),
        _ => Err(DecodeError::BadWireType),
    }
}

fn add_len(bytes: &[u8], i: &mut usize, n: usize) -> Result<(), DecodeError> {
    *i = i.checked_add(n).ok_or(DecodeError::Truncated)?;
    if *i > bytes.len() {
        Err(DecodeError::Truncated)
    } else {
        Ok(())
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
            let hop_limit = if lora.hop_limit == 0 {
                crate::HOP_LIMIT_DEFAULT
            } else {
                u8::try_from(lora.hop_limit).map_err(|_| DecodeError::BadWireType)?
            };
            if hop_limit == 0 || hop_limit > crate::HOP_LIMIT_MAX {
                return Err(DecodeError::BadWireType);
            }
            let cfg = DeviceConfig {
                lora: LoRaConfig {
                    tx_enabled: lora.tx_enabled,
                    region,
                    modem_preset,
                    hop_limit,
                },
                ..crate::DeviceConfig::FACTORY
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

pub fn encode_to_radio_set_owner(owner: Owner, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetOwner(user_to_pb(
            0, owner,
        )?)),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_set_fixed_position(
    pos: SavedPosition,
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetFixedPosition(
            pb::Position {
                latitude_i: Some(pos.latitude_i),
                longitude_i: Some(pos.longitude_i),
                altitude: pos.altitude,
                location_source: pb::Position_::LocSource(pos.location_source.as_u32()),
                precision_bits: u32::from(pos.precision_bits),
            },
        )),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_remove_fixed_position(out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::RemoveFixedPosition(true)),
    };
    encode_admin_packet(&admin, out)
}

pub fn encode_to_radio_set_time(unix_secs: u32, out: &mut [u8]) -> Result<usize, EncodeError> {
    let admin = pb::AdminMessage {
        payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetTimeOnly(unix_secs)),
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
    encode_frame_kind(FrameKind::PhoneApi, payload, out)
}

pub fn encode_frame_kind(
    kind: FrameKind,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, FrameError> {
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
        *b = kind.start2();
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
    kind: FrameKind,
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
            kind: FrameKind::PhoneApi,
            len: 0,
            fill: 0,
            buf: [0; MAX_TO_FROM_RADIO],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn push(&mut self, byte: u8) -> Result<Option<DecodedFrame<'_>>, FrameError> {
        match self.state {
            FrameState::Start1 => {
                if byte == START1 {
                    self.state = FrameState::Start2;
                }
                Ok(None)
            }
            FrameState::Start2 => {
                if let Some(kind) = FrameKind::from_start2(byte) {
                    self.kind = kind;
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
                    let payload = self.buf.get(..n).ok_or(FrameError::Truncated)?;
                    return Ok(Some(DecodedFrame {
                        kind: self.kind,
                        payload,
                    }));
                }
                Ok(None)
            }
        }
    }
}

pub const MOTA_MAGIC: &[u8; 4] = b"MOTA";

pub fn looks_like_phoneapi(prefix: &[u8]) -> bool {
    match prefix {
        [START1, START2, ..] | [START1, START2_MESHR, ..] => true,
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
    Meshrs,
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
            1 if byte == START2_MESHR => return Some(StreamKind::Meshrs),
            1 if byte == START1 => {}
            _ => self.phone = 0,
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{FIRMWARE_VERSION, pb};
    use micropb::MessageDecode;

    fn encode_to(msg: ToRadio<'_>) -> ([u8; MAX_TO_FROM_RADIO], usize) {
        let mut buf = [0u8; MAX_TO_FROM_RADIO];
        let n = match msg {
            ToRadio::WantConfig(id) => encode_to_radio_want_config(id, &mut buf).unwrap(),
            ToRadio::Heartbeat { nonce } => encode_to_radio_heartbeat(nonce, &mut buf).unwrap(),
            ToRadio::Packet(pkt) => encode_to_radio_packet(pkt, &mut buf).unwrap(),
            ToRadio::SetConfig(patch) => encode_to_radio_set_config(
                DeviceConfig {
                    lora: patch.merge(DeviceConfig::FACTORY.lora),
                    ..DeviceConfig::FACTORY
                },
                &mut buf,
            )
            .unwrap(),
            ToRadio::GetConfig(kind) => encode_to_radio_get_config(kind, &mut buf).unwrap(),
            ToRadio::SetOwner(owner) => encode_to_radio_set_owner(owner, &mut buf).unwrap(),
            ToRadio::SetFixedPosition(pos) => {
                encode_to_radio_set_fixed_position(pos, &mut buf).unwrap()
            }
            ToRadio::RemoveFixedPosition => {
                encode_to_radio_remove_fixed_position(&mut buf).unwrap()
            }
            ToRadio::SetTime { unix_secs } => {
                encode_to_radio_set_time(unix_secs, &mut buf).unwrap()
            }
            ToRadio::Reboot { seconds } => encode_to_radio_reboot(seconds, &mut buf).unwrap(),
            ToRadio::Disconnect => crate::encode_pb(
                &pb::ToRadio {
                    payload_variant: Some(pb::ToRadio_::PayloadVariant::Disconnect(true)),
                },
                &mut buf,
            )
            .unwrap(),
        };
        (buf, n)
    }

    fn round_trip_to(msg: ToRadio<'_>) {
        let (buf, n) = encode_to(msg);
        assert_eq!(decode_to_radio(buf.get(..n).unwrap()).unwrap(), msg);
    }

    #[test]
    fn to_radio_round_trips() {
        let on = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
                hop_limit: crate::HOP_LIMIT_DEFAULT,
            },
            ..DeviceConfig::FACTORY
        };
        let owner = Owner::from_bytes(b"ab", b"Ada", &[0x11; 32]).unwrap();
        let text = ClientPacket {
            to: 0,
            channel: 0,
            id: 0,
            hop_limit: 0,
            want_ack: false,
            data: Data {
                portnum: PortNum::TEXT_MESSAGE_APP,
                payload: b"hi",
                ..Data::default()
            },
        };
        struct Case<'a> {
            name: &'static str,
            msg: ToRadio<'a>,
        }
        let cases = [
            Case {
                name: "want_config",
                msg: ToRadio::WantConfig(7),
            },
            Case {
                name: "heartbeat",
                msg: ToRadio::Heartbeat { nonce: 9 },
            },
            Case {
                name: "packet_text",
                msg: ToRadio::Packet(text),
            },
            Case {
                name: "set_config_on",
                msg: ToRadio::SetConfig(on.into()),
            },
            Case {
                name: "set_config_factory",
                msg: ToRadio::SetConfig(DeviceConfig::FACTORY.into()),
            },
            Case {
                name: "get_config",
                msg: ToRadio::GetConfig(ConfigKind::Lora),
            },
            Case {
                name: "set_owner",
                msg: ToRadio::SetOwner(owner),
            },
            Case {
                name: "set_fixed_position",
                msg: ToRadio::SetFixedPosition(SavedPosition {
                    latitude_i: 375_118_047,
                    longitude_i: -1_220_800_000,
                    altitude: Some(12),
                    precision_bits: 13,
                    location_source: LocSource::MANUAL,
                }),
            },
            Case {
                name: "remove_fixed_position",
                msg: ToRadio::RemoveFixedPosition,
            },
            Case {
                name: "set_time",
                msg: ToRadio::SetTime {
                    unix_secs: 1_700_000_000,
                },
            },
            Case {
                name: "reboot",
                msg: ToRadio::Reboot { seconds: 1 },
            },
            Case {
                name: "disconnect",
                msg: ToRadio::Disconnect,
            },
        ];
        for case in cases {
            let (buf, n) = encode_to(case.msg);
            assert_eq!(
                decode_to_radio(buf.get(..n).unwrap()).unwrap(),
                case.msg,
                "case: {}",
                case.name
            );
        }
        assert_eq!(decode_to_radio(&[]), Err(DecodeError::Truncated));
        assert_eq!(ConfigKind::from_u32(5), Some(ConfigKind::Lora));
        assert_eq!(ConfigKind::from_u32(0), None);
        assert_eq!(ConfigKind::Lora.as_u32(), 5);
    }

    #[test]
    fn golden_set_time_only_fixed32() {
        // stock 2.7.26 `admin.proto` field 43 `fixed32`; firmware `54e0d8d`
        // `AdminModule.cpp:448` `perhapsSetRTC(RTCQualityNTP)`.
        const GOLDEN: &[u8] = &[0xDD, 0x02, 0x00, 0xF1, 0x53, 0x65];
        let admin = pb::AdminMessage {
            payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetTimeOnly(
                1_700_000_000,
            )),
        };
        let mut buf = [0u8; 16];
        let n = crate::encode_pb(&admin, &mut buf).unwrap();
        assert_eq!(buf.get(..n).unwrap(), GOLDEN);
        let mut got = pb::AdminMessage::default();
        got.decode_from_bytes(GOLDEN).unwrap();
        assert_eq!(got, admin);
        round_trip_to(ToRadio::SetTime {
            unix_secs: 1_700_000_000,
        });
        round_trip_to(ToRadio::SetTime { unix_secs: 0 });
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
        let frame = got.expect("frame");
        assert_eq!(frame.kind, FrameKind::PhoneApi);
        assert_eq!(frame.payload, payload);
    }

    #[test]
    fn c4_frame_round_trip_and_c3_unchanged() {
        let payload = b"\x18\x01";
        let mut c3 = [0u8; 16];
        let n3 = encode_frame(payload, &mut c3).unwrap();
        assert_eq!(c3.get(1).copied(), Some(START2));
        let mut c4 = [0u8; 16];
        let n4 = encode_frame_kind(FrameKind::Meshrs, payload, &mut c4).unwrap();
        assert_eq!(c4.get(1).copied(), Some(START2_MESHR));
        assert_ne!(c3.get(..n3).unwrap(), c4.get(..n4).unwrap());
        let mut dec = FrameDecoder::new();
        let mut got = None;
        for b in c4.get(..n4).unwrap() {
            got = dec.push(*b).unwrap();
        }
        let frame = got.expect("c4");
        assert_eq!(frame.kind, FrameKind::Meshrs);
        assert_eq!(frame.payload, payload);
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
        assert!(looks_like_phoneapi(&[START1, START2_MESHR, 0, 1]));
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
                hop_limit: crate::HOP_LIMIT_DEFAULT,
            },
            ..DeviceConfig::FACTORY
        };
        let n = encode_from_radio(FromRadio::Config(cfg), &mut buf).unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::Config { radio_id: 0, cfg }
        );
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
    fn stream_scan_meshrs() {
        let mut scan = StreamScan::new();
        assert_eq!(scan.push(START1), None);
        assert_eq!(scan.push(START2_MESHR), Some(StreamKind::Meshrs));
    }

    #[test]
    fn stream_scan_mota() {
        let mut scan = StreamScan::new();
        assert_eq!(scan.push(b'M'), None);
        assert_eq!(scan.push(b'O'), None);
        assert_eq!(scan.push(b'T'), None);
        assert_eq!(scan.push(b'A'), Some(StreamKind::Mota));
    }

    #[test]
    fn config_complete_echoes_random_want_config_id() {
        let nonce = 0xA1B2_C3D4;
        let mut buf = [0u8; 32];
        let n = encode_from_radio_id(6, FromRadio::ConfigComplete(nonce), &mut buf).unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::ConfigComplete { radio_id: 6, nonce }
        );
        assert_ne!(nonce, 1);
    }

    #[test]
    fn want_config_identity_frames_round_trip() {
        let node = 0x1234_5678;
        let mut buf = [0u8; 128];
        let n = encode_from_radio_id(1, FromRadio::MyInfo { node_num: node }, &mut buf).unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::MyInfo {
                radio_id: 1,
                node_num: node
            }
        );
        let n = encode_from_radio_id(
            2,
            FromRadio::NodeInfo {
                node_num: node,
                owner: Owner::EMPTY,
            },
            &mut buf,
        )
        .unwrap();
        let mut fr = pb::FromRadio::default();
        fr.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
        match fr.payload_variant {
            Some(pb::FromRadio_::PayloadVariant::NodeInfo(info)) => {
                assert_eq!(info.num, node);
                assert_eq!(info.user.id.as_str(), "!12345678");
                assert_eq!(info.user.long_name.as_str(), "RAK4631");
                assert_eq!(info.user.short_name.as_str(), "5678");
                assert_eq!(info.user.hw_model.0, HW_MODEL_RAK4631);
            }
            other => panic!("{other:?}"),
        }
        let n = encode_from_radio_id(3, FromRadio::Metadata, &mut buf).unwrap();
        fr = pb::FromRadio::default();
        fr.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
        match fr.payload_variant {
            Some(pb::FromRadio_::PayloadVariant::Metadata(meta)) => {
                assert_eq!(meta.firmware_version.as_str(), FIRMWARE_VERSION);
                assert_eq!(meta.hw_model.0, HW_MODEL_RAK4631);
            }
            other => panic!("{other:?}"),
        }
        let n = encode_from_radio_id(4, FromRadio::ChannelPrimary, &mut buf).unwrap();
        fr = pb::FromRadio::default();
        fr.decode_from_bytes(buf.get(..n).unwrap()).unwrap();
        match fr.payload_variant {
            Some(pb::FromRadio_::PayloadVariant::Channel(ch)) => {
                assert_eq!(ch.index, 0);
                assert_eq!(ch.role.0, CHANNEL_ROLE_PRIMARY);
                assert_eq!(ch.settings.psk.as_slice(), &[1]);
            }
            other => panic!("{other:?}"),
        }
        let n = encode_from_radio_id(
            2,
            FromRadio::NodeInfo {
                node_num: node,
                owner: Owner::EMPTY,
            },
            &mut buf,
        )
        .unwrap();
        let bytes = buf.get(..n).unwrap();
        assert!(
            bytes.windows(2).any(|w| w == [0x12, 0x09] || w[0] == 0x12),
            "NodeInfo.user (field 2) must be present on the wire"
        );
    }

    #[test]
    fn from_radio_log_reboot_and_missing_config() {
        let mut buf = [0u8; 64];
        let n = encode_from_radio(FromRadio::LogRecord(b"hi"), &mut buf).unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::LogRecord { radio_id: 0 }
        );
        let n = encode_from_radio(FromRadio::Rebooted, &mut buf).unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::Other { radio_id: 0 }
        );
        let n = crate::encode_pb(
            &pb::FromRadio {
                id: 3,
                payload_variant: Some(pb::FromRadio_::PayloadVariant::Config(pb::Config {
                    payload_variant: None,
                })),
            },
            &mut buf,
        )
        .unwrap();
        assert_eq!(
            decode_from_radio(buf.get(..n).unwrap()),
            Err(DecodeError::BadWireType)
        );
    }

    #[test]
    fn encode_frame_rejects_oversize_and_short_out() {
        let big = [0u8; MAX_TO_FROM_RADIO + 1];
        let mut out = [0u8; 8];
        assert_eq!(encode_frame(&big, &mut out), Err(FrameError::Oversize));
        assert_eq!(
            encode_frame(b"hi", &mut out[..3]),
            Err(FrameError::Truncated)
        );
        let mut dec = FrameDecoder::new();
        assert_eq!(dec.push(START1).unwrap(), None);
        assert_eq!(dec.push(START1).unwrap(), None);
        assert_eq!(dec.push(START2).unwrap(), None);
        assert_eq!(dec.push(0).unwrap(), None);
        assert_eq!(dec.push(0), Err(FrameError::Oversize));
    }

    #[test]
    fn packet_fields_and_routing_round_trip() {
        let pkt = ClientPacket {
            to: 0xAABB_CCDD,
            channel: 0,
            id: 0x1111_2222,
            hop_limit: 7,
            want_ack: true,
            data: Data {
                portnum: PortNum::TEXT_MESSAGE_APP,
                payload: b"raw",
                request_id: 9,
                bitfield: Some(2),
                ..Data::default()
            },
        };
        round_trip_to(ToRadio::Packet(pkt));
        let mut buf = [0u8; 16];
        let n = encode_routing(RoutingError::None, &mut buf).unwrap();
        assert_eq!(
            decode_routing(buf.get(..n).unwrap()).unwrap(),
            RoutingError::None
        );
        assert_eq!(decode_routing(&[]).unwrap(), RoutingError::None);
        let n = encode_routing(RoutingError::MaxRetransmit, &mut buf).unwrap();
        assert_eq!(
            decode_routing(buf.get(..n).unwrap()).unwrap(),
            RoutingError::MaxRetransmit
        );
        let owner = Owner::from_bytes(b"zz", b"Zed", &[0x22; 32]).unwrap();
        let mut user = [0u8; 128];
        let n = encode_user(0x1234_5678, owner, &mut user).unwrap();
        assert_eq!(
            decode_user_public_key(user.get(..n).unwrap()).unwrap(),
            [0x22; 32]
        );
    }

    #[test]
    fn partial_set_config_is_presence_aware() {
        let admin = pb::AdminMessage {
            payload_variant: Some(pb::AdminMessage_::PayloadVariant::SetConfig(pb::Config {
                payload_variant: Some(pb::Config_::PayloadVariant::Lora(pb::Config_::LoRaConfig {
                    tx_enabled: true,
                    ..pb::Config_::LoRaConfig::default()
                })),
            })),
        };
        let mut payload = [0u8; crate::MAX_PAYLOAD];
        let n = encode_pb(&admin, &mut payload).unwrap();
        let admin_bytes = payload.get(..n).unwrap();
        let patch = lora_patch_from_admin(admin_bytes).unwrap();
        assert_eq!(
            patch,
            LoRaPatch {
                tx_enabled: Some(true),
                region: None,
                modem_preset: None,
                hop_limit: None,
            }
        );
        let base = LoRaConfig {
            tx_enabled: false,
            region: RegionCode::EU_868,
            modem_preset: ModemPreset::SHORT_FAST,
            hop_limit: 5,
        };
        assert_eq!(
            patch.merge(base),
            LoRaConfig {
                tx_enabled: true,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::SHORT_FAST,
                hop_limit: 5,
            }
        );

        let mut to = [0u8; MAX_TO_FROM_RADIO];
        let tn = encode_to_radio_decoded(PortNum::ADMIN_APP, admin_bytes, &mut to).unwrap();
        match decode_to_radio(to.get(..tn).unwrap()).unwrap() {
            ToRadio::SetConfig(got) => assert_eq!(got, patch),
            other => panic!("{other:?}"),
        }
    }
}
