//! LoRa packet header types and on-air frame buffer.
#![no_std]
#![forbid(unsafe_code)]

use core::num::{NonZeroU8, NonZeroU32};

/// On-air header is 16 bytes. Total frame is at most 255 bytes.
pub const HEADER_LEN: usize = 16;
pub const MAX_FRAME: usize = 255;
pub const MAX_PAYLOAD: usize = MAX_FRAME - HEADER_LEN;

/// Bits 0..2 of the flags byte.
const HOP_LIMIT_MASK: u8 = 0x07;
/// Bit 3 of the flags byte.
const WANT_ACK_BIT: u8 = 0x08;
/// Bit 4 of the flags byte.
const VIA_MQTT_BIT: u8 = 0x10;
/// Bits 5..7 of the flags byte.
const HOP_START_SHIFT: u8 = 5;

/// Node number. Never 0 and never [`u32::MAX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeNum(NonZeroU32);

impl NodeNum {
    /// Returns `None` when `n` is 0 or `u32::MAX`.
    pub const fn new(n: u32) -> Option<Self> {
        if n == u32::MAX {
            return None;
        }
        match NonZeroU32::new(n) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// Last byte of the node number, mapped to [`RelayByte`].
    pub const fn relay_byte(self) -> RelayByte {
        RelayByte::from_node_num(self)
    }
}

/// Packet destination. Broadcast is `u32::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Destination(u32);

impl Destination {
    pub const BROADCAST: Self = Self(u32::MAX);
    /// Never transmitted or relayed on LoRa.
    pub const BROADCAST_NO_LORA: Self = Self(1);

    pub const fn from_u32(n: u32) -> Self {
        Self(n)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }

    pub const fn is_broadcast(self) -> bool {
        self.0 == u32::MAX
    }

    pub const fn is_no_lora(self) -> bool {
        self.0 == 1
    }
}

impl From<NodeNum> for Destination {
    fn from(num: NodeNum) -> Self {
        Self(num.get())
    }
}

/// Packet id. Wire 0 parses to `None`. That packet is never deduped or relayed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PacketId(NonZeroU32);

impl PacketId {
    pub const ONE: Self = Self(NonZeroU32::MIN);

    pub const fn new(n: u32) -> Option<Self> {
        match NonZeroU32::new(n) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }

    pub const fn from_wire(n: u32) -> Option<Self> {
        Self::new(n)
    }

    pub const fn to_wire(id: Option<Self>) -> u32 {
        match id {
            Some(id) => id.get(),
            None => 0,
        }
    }
}

/// Hop count. Valid range is 0..=7. Default is 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hops(u8);

impl Hops {
    pub const DEFAULT: Self = Self(3);
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(7);

    pub const fn new(n: u8) -> Option<Self> {
        if n <= 7 { Some(Self(n)) } else { None }
    }

    /// Masks to 3 bits.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & HOP_LIMIT_MASK)
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

/// Relayer id. Wire 0 is `None`. A node whose last byte is 0 uses 0xFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RelayByte(NonZeroU8);

impl RelayByte {
    pub const FF: Self = Self(match NonZeroU8::new(0xFF) {
        Some(n) => n,
        None => NonZeroU8::MIN,
    });

    pub const fn from_wire(v: u8) -> Option<Self> {
        match NonZeroU8::new(v) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    pub const fn to_wire(this: Option<Self>) -> u8 {
        match this {
            Some(r) => r.0.get(),
            None => 0,
        }
    }

    pub const fn get(self) -> u8 {
        self.0.get()
    }

    pub const fn from_node_num(num: NodeNum) -> Self {
        let b = (num.get() & 0xFF) as u8;
        if b == 0 {
            Self::FF
        } else {
            match NonZeroU8::new(b) {
                Some(n) => Self(n),
                None => Self::FF,
            }
        }
    }
}

/// XOR of the channel name and key, optionally XOR `0xAE` when AEAD is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelHash(u8);

impl ChannelHash {
    pub const fn new(v: u8) -> Self {
        Self(v)
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// `from` is 0 or `u32::MAX`.
    Sender,
    /// `hop_start < hop_limit`.
    Hops,
    Truncated,
    TooLong,
}

/// Parsed 16-byte LoRa header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub to: Destination,
    pub from: NodeNum,
    pub id: Option<PacketId>,
    pub hop_limit: Hops,
    pub hop_start: Hops,
    pub want_ack: bool,
    pub via_mqtt: bool,
    pub channel: ChannelHash,
    pub next_hop: Option<RelayByte>,
    pub relay_node: Option<RelayByte>,
}

impl Header {
    /// Clears `next_hop` and `relay_node` when `hop_start` is 0.
    pub const fn normalized(mut self) -> Result<Self, WireError> {
        if self.hop_start.as_u8() < self.hop_limit.as_u8() {
            return Err(WireError::Hops);
        }
        if self.hop_start.as_u8() == 0 {
            self.next_hop = None;
            self.relay_node = None;
        }
        Ok(self)
    }

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, WireError> {
        let header = self.normalized()?;
        write_header(&header, out)?;
        Ok(HEADER_LEN)
    }
}

/// On-air bytes. Payload is immutable. Relays use [`Frame::relay_copy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; MAX_FRAME],
    len: u8,
}

impl Frame {
    pub fn parse(raw: &[u8]) -> Result<Self, WireError> {
        if raw.len() > MAX_FRAME {
            return Err(WireError::TooLong);
        }
        let header = decode_header(raw)?;
        let _ = header.normalized()?;
        let mut bytes = [0u8; MAX_FRAME];
        let Some(dst) = bytes.get_mut(..raw.len()) else {
            return Err(WireError::TooLong);
        };
        if dst.len() != raw.len() {
            return Err(WireError::TooLong);
        }
        dst.copy_from_slice(raw);
        let len = u8::try_from(raw.len()).map_err(|_| WireError::TooLong)?;
        let frame = Self { bytes, len };
        Ok(frame.force_hop_start_zeros())
    }

    pub fn new(header: &Header, payload: &[u8]) -> Result<Self, WireError> {
        if payload.len() > MAX_PAYLOAD {
            return Err(WireError::TooLong);
        }
        let header = header.normalized()?;
        let total = HEADER_LEN
            .checked_add(payload.len())
            .ok_or(WireError::TooLong)?;
        if total > MAX_FRAME {
            return Err(WireError::TooLong);
        }
        let mut bytes = [0u8; MAX_FRAME];
        write_header(&header, &mut bytes)?;
        let Some(dst) = bytes.get_mut(HEADER_LEN..total) else {
            return Err(WireError::TooLong);
        };
        if dst.len() != payload.len() {
            return Err(WireError::TooLong);
        }
        dst.copy_from_slice(payload);
        let len = u8::try_from(total).map_err(|_| WireError::TooLong)?;
        Ok(Self { bytes, len })
    }

    /// Copies ciphertext and patches relayer fields. Does not decrement hops.
    pub fn relay_copy(&self, relay: RelayByte, next_hop: Option<RelayByte>) -> Option<Self> {
        let header = self.header().ok()?;
        if header.hop_start.as_u8() == 0 {
            return Some(*self);
        }
        let mut out = *self;
        let next = RelayByte::to_wire(next_hop);
        let relay_b = relay.get();
        *out.bytes.get_mut(14)? = next;
        *out.bytes.get_mut(15)? = relay_b;
        Some(out)
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub fn payload(&self) -> &[u8] {
        self.bytes
            .get(HEADER_LEN..usize::from(self.len))
            .unwrap_or(&[])
    }

    pub fn header(&self) -> Result<Header, WireError> {
        decode_header(self.as_bytes())?.normalized()
    }

    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn force_hop_start_zeros(mut self) -> Self {
        let Ok(header) = decode_header(self.as_bytes()) else {
            return self;
        };
        if header.hop_start.as_u8() != 0 {
            return self;
        }
        if let Some(b) = self.bytes.get_mut(14) {
            *b = 0;
        }
        if let Some(b) = self.bytes.get_mut(15) {
            *b = 0;
        }
        self
    }
}

fn decode_header(raw: &[u8]) -> Result<Header, WireError> {
    if raw.len() < HEADER_LEN {
        return Err(WireError::Truncated);
    }
    let to = Destination::from_u32(read_u32_le(raw, 0)?);
    let from_raw = read_u32_le(raw, 4)?;
    let from = NodeNum::new(from_raw).ok_or(WireError::Sender)?;
    let id = PacketId::from_wire(read_u32_le(raw, 8)?);
    let flags = *raw.get(12).ok_or(WireError::Truncated)?;
    let hop_limit = Hops::from_bits(flags);
    let hop_start = Hops::from_bits(flags >> HOP_START_SHIFT);
    let want_ack = flags & WANT_ACK_BIT != 0;
    let via_mqtt = flags & VIA_MQTT_BIT != 0;
    let channel = ChannelHash::new(*raw.get(13).ok_or(WireError::Truncated)?);
    let mut next_hop = RelayByte::from_wire(*raw.get(14).ok_or(WireError::Truncated)?);
    let mut relay_node = RelayByte::from_wire(*raw.get(15).ok_or(WireError::Truncated)?);
    if hop_start.as_u8() == 0 {
        next_hop = None;
        relay_node = None;
    }
    Ok(Header {
        to,
        from,
        id,
        hop_limit,
        hop_start,
        want_ack,
        via_mqtt,
        channel,
        next_hop,
        relay_node,
    })
}

fn write_header(header: &Header, out: &mut [u8]) -> Result<(), WireError> {
    let dst = out.get_mut(..HEADER_LEN).ok_or(WireError::Truncated)?;
    write_u32_le(dst, 0, header.to.as_u32())?;
    write_u32_le(dst, 4, header.from.get())?;
    write_u32_le(dst, 8, PacketId::to_wire(header.id))?;
    let mut flags = header.hop_limit.as_u8() & HOP_LIMIT_MASK;
    if header.want_ack {
        flags |= WANT_ACK_BIT;
    }
    if header.via_mqtt {
        flags |= VIA_MQTT_BIT;
    }
    flags |= (header.hop_start.as_u8() & HOP_LIMIT_MASK) << HOP_START_SHIFT;
    *dst.get_mut(12).ok_or(WireError::Truncated)? = flags;
    *dst.get_mut(13).ok_or(WireError::Truncated)? = header.channel.as_u8();
    let (next, relay) = if header.hop_start.as_u8() == 0 {
        (0, 0)
    } else {
        (
            RelayByte::to_wire(header.next_hop),
            RelayByte::to_wire(header.relay_node),
        )
    };
    *dst.get_mut(14).ok_or(WireError::Truncated)? = next;
    *dst.get_mut(15).ok_or(WireError::Truncated)? = relay;
    Ok(())
}

fn read_u32_le(raw: &[u8], off: usize) -> Result<u32, WireError> {
    let end = off.checked_add(4).ok_or(WireError::Truncated)?;
    let slice = raw.get(off..end).ok_or(WireError::Truncated)?;
    let arr: [u8; 4] = slice.try_into().map_err(|_| WireError::Truncated)?;
    Ok(u32::from_le_bytes(arr))
}

fn write_u32_le(buf: &mut [u8], off: usize, v: u32) -> Result<(), WireError> {
    let end = off.checked_add(4).ok_or(WireError::Truncated)?;
    let slice = buf.get_mut(off..end).ok_or(WireError::Truncated)?;
    let bytes = v.to_le_bytes();
    if slice.len() != bytes.len() {
        return Err(WireError::Truncated);
    }
    slice.copy_from_slice(&bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_from() -> NodeNum {
        NodeNum::new(0x1234_5678).expect("valid node")
    }

    fn sample_header() -> Header {
        Header {
            to: Destination::BROADCAST,
            from: sample_from(),
            id: PacketId::new(1),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        }
    }

    #[test]
    fn node_num_rejects_zero_and_broadcast() {
        assert_eq!(NodeNum::new(0), None);
        assert_eq!(NodeNum::new(u32::MAX), None);
        assert_eq!(NodeNum::new(1).map(NodeNum::get), Some(1));
        assert_eq!(
            NodeNum::new(0xFFFF_FFFE).map(NodeNum::get),
            Some(0xFFFF_FFFE)
        );
    }

    #[test]
    fn destination_broadcast_constants() {
        assert!(Destination::BROADCAST.is_broadcast());
        assert!(!Destination::BROADCAST.is_no_lora());
        assert!(Destination::BROADCAST_NO_LORA.is_no_lora());
        assert_eq!(Destination::BROADCAST_NO_LORA.as_u32(), 1);
        let dest = Destination::from(sample_from());
        assert_eq!(dest.as_u32(), 0x1234_5678);
    }

    #[test]
    fn packet_id_zero_is_none() {
        assert_eq!(PacketId::new(0), None);
        assert_eq!(PacketId::from_wire(0), None);
        assert_eq!(PacketId::to_wire(None), 0);
        let id = PacketId::new(1).expect("id");
        assert_eq!(id.get(), 1);
        assert_eq!(PacketId::to_wire(Some(id)), 1);
    }

    #[test]
    fn hops_range_is_zero_to_seven() {
        assert_eq!(Hops::new(0), Some(Hops::ZERO));
        assert_eq!(Hops::new(7), Some(Hops::MAX));
        assert_eq!(Hops::new(8), None);
        assert_eq!(Hops::DEFAULT.as_u8(), 3);
        assert_eq!(Hops::from_bits(0b1111_1010).as_u8(), 0b010);
    }

    #[test]
    fn relay_byte_maps_low_zero_to_ff() {
        assert_eq!(RelayByte::from_wire(0), None);
        assert_eq!(RelayByte::to_wire(None), 0);
        let n = NodeNum::new(0x100).expect("node 256");
        assert_eq!(n.relay_byte().get(), 0xFF);
        let n = NodeNum::new(0xAB).expect("node");
        assert_eq!(n.relay_byte().get(), 0xAB);
    }

    #[test]
    fn channel_hash_is_opaque_u8() {
        assert_eq!(ChannelHash::new(8).as_u8(), 8);
        assert_eq!(ChannelHash::new(0).as_u8(), 0);
    }

    #[test]
    fn parse_rejects_truncated_and_too_long() {
        assert_eq!(Frame::parse(&[]), Err(WireError::Truncated));
        assert_eq!(Frame::parse(&[0; 15]), Err(WireError::Truncated));
        assert_eq!(Frame::parse(&[0; 256]), Err(WireError::TooLong));
    }

    #[test]
    fn parse_rejects_zero_and_broadcast_sender() {
        let mut raw = [0u8; 16];
        raw[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        raw[8..12].copy_from_slice(&1u32.to_le_bytes());
        raw[12] = 3 | (3 << 5);
        assert_eq!(Frame::parse(&raw), Err(WireError::Sender));

        raw[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(Frame::parse(&raw), Err(WireError::Sender));
    }

    #[test]
    fn parse_rejects_hop_start_below_limit() {
        let mut raw = [0u8; 16];
        raw[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        raw[4..8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        raw[8..12].copy_from_slice(&1u32.to_le_bytes());
        raw[12] = 3 | (2 << 5);
        assert_eq!(Frame::parse(&raw), Err(WireError::Hops));
    }

    #[test]
    fn parse_and_new_round_trip_payload() {
        let header = sample_header();
        let frame = Frame::new(&header, b"hi").expect("frame");
        assert_eq!(frame.payload(), b"hi");
        let parsed = Frame::parse(frame.as_bytes()).expect("parse");
        assert_eq!(parsed, frame);
        let got = parsed.header().expect("header");
        assert_eq!(got.to, Destination::BROADCAST);
        assert_eq!(got.from, sample_from());
        assert_eq!(got.id, PacketId::new(1));
        assert_eq!(got.hop_limit, Hops::DEFAULT);
        assert_eq!(got.channel.as_u8(), 8);
        assert_eq!(got.id.map(PacketId::get), Some(1));
    }

    #[test]
    fn id_zero_parses_as_none() {
        let mut header = sample_header();
        header.id = None;
        let frame = Frame::new(&header, &[]).expect("frame");
        let got = frame.header().expect("header");
        assert_eq!(got.id, None);
    }

    #[test]
    fn hop_start_zero_forces_relay_fields_on_parse_and_encode() {
        let mut header = sample_header();
        header.hop_limit = Hops::ZERO;
        header.hop_start = Hops::ZERO;
        header.next_hop = RelayByte::from_wire(7);
        header.relay_node = RelayByte::from_wire(9);
        let frame = Frame::new(&header, &[]).expect("frame");
        let bytes = frame.as_bytes();
        assert_eq!(bytes.get(14).copied(), Some(0));
        assert_eq!(bytes.get(15).copied(), Some(0));
        let got = frame.header().expect("header");
        assert_eq!(got.next_hop, None);
        assert_eq!(got.relay_node, None);

        let mut raw = [0u8; 16];
        raw[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        raw[4..8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        raw[8..12].copy_from_slice(&1u32.to_le_bytes());
        raw[14] = 7;
        raw[15] = 9;
        let parsed = Frame::parse(&raw).expect("parse");
        assert_eq!(parsed.as_bytes().get(14).copied(), Some(0));
        assert_eq!(parsed.as_bytes().get(15).copied(), Some(0));
    }

    #[test]
    fn new_rejects_oversize_payload() {
        let header = sample_header();
        let payload = [0u8; MAX_PAYLOAD + 1];
        assert_eq!(Frame::new(&header, &payload), Err(WireError::TooLong));
    }

    #[test]
    fn new_rejects_inverted_hops() {
        let mut header = sample_header();
        header.hop_limit = Hops::DEFAULT;
        header.hop_start = Hops::new(2).expect("hops");
        assert_eq!(Frame::new(&header, &[]), Err(WireError::Hops));
    }

    #[test]
    fn relay_copy_patches_fields_and_keeps_payload() {
        let header = sample_header();
        let frame = Frame::new(&header, b"ct").expect("frame");
        let relay = RelayByte::from_wire(0xAB).expect("relay");
        let next = RelayByte::from_wire(0xCD);
        let copied = frame.relay_copy(relay, next).expect("copy");
        assert_eq!(copied.payload(), b"ct");
        let got = copied.header().expect("header");
        assert_eq!(got.relay_node.map(RelayByte::get), Some(0xAB));
        assert_eq!(got.next_hop.map(RelayByte::get), Some(0xCD));
        assert_eq!(copied.as_bytes().get(15).copied(), Some(0xAB));
        assert_eq!(copied.as_bytes().get(14).copied(), Some(0xCD));
    }

    #[test]
    fn relay_copy_is_noop_when_hop_start_is_zero() {
        let mut header = sample_header();
        header.hop_limit = Hops::ZERO;
        header.hop_start = Hops::ZERO;
        let frame = Frame::new(&header, b"x").expect("frame");
        let relay = RelayByte::from_wire(0xAB).expect("relay");
        let copied = frame.relay_copy(relay, None).expect("copy");
        assert_eq!(copied, frame);
        assert_eq!(copied.as_bytes().get(15).copied(), Some(0));
    }

    #[test]
    fn flags_pack_want_ack_and_via_mqtt() {
        let mut header = sample_header();
        header.want_ack = true;
        header.via_mqtt = true;
        let frame = Frame::new(&header, &[]).expect("frame");
        let flags = frame.as_bytes().get(12).copied().expect("flags");
        assert_ne!(flags & WANT_ACK_BIT, 0);
        assert_ne!(flags & VIA_MQTT_BIT, 0);
        let got = frame.header().expect("header");
        assert!(got.want_ack);
        assert!(got.via_mqtt);
    }
}
