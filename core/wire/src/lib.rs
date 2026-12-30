// SPDX-License-Identifier: MIT OR Apache-2.0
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
    pub const ONE: Self = Self(NonZeroU32::MIN);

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
    /// Packed fields as on the wire. Unlike [`Frame::header`], `hop_limit > hop_start` is `Ok`.
    pub fn decode(raw: &[u8]) -> Result<Self, WireError> {
        decode_header(raw)
    }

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

/// On-air bytes. Payload is ciphertext and is never rewritten.
/// Relays call [`Frame::decrement_hop_limit`] and [`Frame::set_relay`] (or [`Frame::relay_copy`]
/// when hop_limit should stay as-is).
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
        if !out.set_relay(relay, next_hop) {
            return None;
        }
        Some(out)
    }

    /// Decrements bits 0..2 of the flags byte. Other flag bits and the payload are left alone.
    /// Returns the new hop_limit, or `None` when it is already 0 (frame unchanged).
    pub fn decrement_hop_limit(&mut self) -> Option<Hops> {
        let flags = self.bytes.get_mut(12)?;
        let next = (*flags & HOP_LIMIT_MASK).checked_sub(1)?;
        *flags = (*flags & !HOP_LIMIT_MASK) | (next & HOP_LIMIT_MASK);
        Some(Hops::from_bits(next))
    }

    /// Writes `next_hop` and `relay_node` over header bytes 14 and 15. Payload is left alone.
    /// Returns `false` and leaves the bytes unchanged when `hop_start` is 0.
    pub fn set_relay(&mut self, relay: RelayByte, next_hop: Option<RelayByte>) -> bool {
        let Some(&flags) = self.bytes.get(12) else {
            return false;
        };
        if Hops::from_bits(flags >> HOP_START_SHIFT).as_u8() == 0 {
            return false;
        }
        match self.bytes.get_mut(14..16) {
            Some([next_slot, relay_slot]) => {
                *next_slot = RelayByte::to_wire(next_hop);
                *relay_slot = relay.get();
                true
            }
            _ => false,
        }
    }

    /// Decrements hop_limit and stamps relayer bytes. Payload is not rewritten.
    pub fn relay_mutate(&mut self, relay: RelayByte, next_hop: Option<RelayByte>) -> Option<Hops> {
        let hops = self.decrement_hop_limit()?;
        let _ = self.set_relay(relay, next_hop);
        Some(hops)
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
        Header::decode(self.as_bytes())?.normalized()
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
        struct Case {
            name: &'static str,
            n: u32,
            want: Option<u32>,
        }
        let cases = [
            Case {
                name: "zero",
                n: 0,
                want: None,
            },
            Case {
                name: "broadcast",
                n: u32::MAX,
                want: None,
            },
            Case {
                name: "one",
                n: 1,
                want: Some(1),
            },
            Case {
                name: "max_unicast",
                n: 0xFFFF_FFFE,
                want: Some(0xFFFF_FFFE),
            },
        ];
        for case in cases {
            assert_eq!(
                NodeNum::new(case.n).map(NodeNum::get),
                case.want,
                "case: {}",
                case.name
            );
        }
        assert_eq!(NodeNum::ONE, NodeNum::new(1).expect("one"));
    }

    #[test]
    fn destination_broadcast_constants() {
        struct Case {
            name: &'static str,
            dest: Destination,
            as_u32: u32,
            broadcast: bool,
            no_lora: bool,
        }
        let cases = [
            Case {
                name: "broadcast",
                dest: Destination::BROADCAST,
                as_u32: u32::MAX,
                broadcast: true,
                no_lora: false,
            },
            Case {
                name: "no_lora",
                dest: Destination::BROADCAST_NO_LORA,
                as_u32: 1,
                broadcast: false,
                no_lora: true,
            },
            Case {
                name: "from_node",
                dest: Destination::from(sample_from()),
                as_u32: 0x1234_5678,
                broadcast: false,
                no_lora: false,
            },
            Case {
                name: "from_u32_unicast",
                dest: Destination::from_u32(0x0A0B_0C0D),
                as_u32: 0x0A0B_0C0D,
                broadcast: false,
                no_lora: false,
            },
        ];
        for case in cases {
            assert_eq!(case.dest.as_u32(), case.as_u32, "case: {}", case.name);
            assert_eq!(
                case.dest.is_broadcast(),
                case.broadcast,
                "case: {}",
                case.name
            );
            assert_eq!(case.dest.is_no_lora(), case.no_lora, "case: {}", case.name);
        }
    }

    #[test]
    fn packet_id_zero_is_none() {
        struct Case {
            name: &'static str,
            n: u32,
            want: Option<PacketId>,
        }
        let one = PacketId::new(1).expect("id");
        let cases = [
            Case {
                name: "new_zero",
                n: 0,
                want: None,
            },
            Case {
                name: "from_wire_zero",
                n: 0,
                want: None,
            },
            Case {
                name: "one",
                n: 1,
                want: Some(one),
            },
        ];
        for case in cases {
            assert_eq!(PacketId::new(case.n), case.want, "case: {}", case.name);
            assert_eq!(
                PacketId::from_wire(case.n),
                case.want,
                "case: {}",
                case.name
            );
        }
        assert_eq!(PacketId::to_wire(None), 0);
        assert_eq!(PacketId::to_wire(Some(one)), 1);
        assert_eq!(PacketId::ONE, one);
    }

    #[test]
    fn hops_range_is_zero_to_seven() {
        struct Case {
            name: &'static str,
            n: u8,
            want: Option<Hops>,
        }
        let cases = [
            Case {
                name: "zero",
                n: 0,
                want: Some(Hops::ZERO),
            },
            Case {
                name: "default",
                n: 3,
                want: Some(Hops::DEFAULT),
            },
            Case {
                name: "max",
                n: 7,
                want: Some(Hops::MAX),
            },
            Case {
                name: "overflow",
                n: 8,
                want: None,
            },
        ];
        for case in cases {
            assert_eq!(Hops::new(case.n), case.want, "case: {}", case.name);
        }
        assert_eq!(
            Hops::from_bits(0b1111_1010),
            Hops::new(0b010).expect("bits")
        );
    }

    #[test]
    fn relay_byte_maps_low_zero_to_ff() {
        struct Case {
            name: &'static str,
            num: u32,
            want: u8,
        }
        let cases = [
            Case {
                name: "low_zero",
                num: 0x100,
                want: 0xFF,
            },
            Case {
                name: "passthrough",
                num: 0xAB,
                want: 0xAB,
            },
            Case {
                name: "one",
                num: 1,
                want: 1,
            },
        ];
        for case in cases {
            let n = NodeNum::new(case.num).expect("node");
            assert_eq!(n.relay_byte().get(), case.want, "case: {}", case.name);
            assert_eq!(
                RelayByte::from_node_num(n),
                n.relay_byte(),
                "case: {}",
                case.name
            );
        }
        assert_eq!(RelayByte::from_wire(0), None);
        assert_eq!(RelayByte::to_wire(None), 0);
        assert_eq!(RelayByte::FF.get(), 0xFF);
    }

    #[test]
    fn channel_hash_is_opaque_u8() {
        assert_eq!(ChannelHash::new(8).as_u8(), 8);
        assert_eq!(ChannelHash::new(0).as_u8(), 0);
    }

    #[test]
    fn parse_rejects_truncated_and_too_long() {
        struct Case {
            name: &'static str,
            raw: &'static [u8],
            want: WireError,
        }
        let cases = [
            Case {
                name: "empty",
                raw: &[],
                want: WireError::Truncated,
            },
            Case {
                name: "fifteen",
                raw: &[0; 15],
                want: WireError::Truncated,
            },
            Case {
                name: "two_fifty_six",
                raw: &[0; 256],
                want: WireError::TooLong,
            },
        ];
        for case in cases {
            assert_eq!(
                Frame::parse(case.raw),
                Err(case.want),
                "case: {}",
                case.name
            );
        }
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
    fn decode_keeps_hops_that_normalized_rejects() {
        #[derive(Clone, Copy)]
        struct Case {
            name: &'static str,
            hop_limit: u8,
            hop_start: u8,
            want_normalized: Result<(), WireError>,
        }
        let cases = [
            Case {
                name: "equal",
                hop_limit: 3,
                hop_start: 3,
                want_normalized: Ok(()),
            },
            Case {
                name: "decremented",
                hop_limit: 2,
                hop_start: 3,
                want_normalized: Ok(()),
            },
            Case {
                name: "zero",
                hop_limit: 0,
                hop_start: 0,
                want_normalized: Ok(()),
            },
            Case {
                name: "over_start",
                hop_limit: 3,
                hop_start: 2,
                want_normalized: Err(WireError::Hops),
            },
            Case {
                name: "increment",
                hop_limit: 4,
                hop_start: 3,
                want_normalized: Err(WireError::Hops),
            },
        ];
        let got = cases.map(|case| {
            let mut raw = [0u8; 16];
            raw[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
            raw[4..8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
            raw[8..12].copy_from_slice(&1u32.to_le_bytes());
            raw[12] = case.hop_limit | (case.hop_start << 5);
            let decoded = Header::decode(&raw).expect("decode");
            (
                case.name,
                (decoded.hop_limit.as_u8(), decoded.hop_start.as_u8()),
                decoded.normalized().map(|_| ()),
                Frame::parse(&raw).map(|_| ()),
            )
        });
        let want = cases.map(|case| {
            (
                case.name,
                (case.hop_limit, case.hop_start),
                case.want_normalized,
                case.want_normalized,
            )
        });
        assert_eq!(got, want);
    }

    #[test]
    fn parse_and_new_round_trip_payload() {
        let header = sample_header();
        let frame = Frame::new(&header, b"hi").expect("frame");
        assert_eq!(frame.payload(), b"hi");
        let parsed = Frame::parse(frame.as_bytes()).expect("parse");
        assert_eq!(parsed, frame);
        assert_eq!(parsed.header().expect("header"), header);
        assert!(!parsed.is_empty());
        assert_eq!(parsed.len(), HEADER_LEN + 2);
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
        let mut expected = header;
        expected.next_hop = None;
        expected.relay_node = None;
        assert_eq!(frame.header().expect("header"), expected);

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
        let mut expected = header;
        expected.relay_node = Some(relay);
        expected.next_hop = next;
        assert_eq!(copied.header().expect("header"), expected);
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
        assert_eq!(frame.header().expect("header"), header);
    }

    /// Independent packer matching meshtastic/firmware@30ff12ee `PacketHeader`.
    #[expect(
        clippy::too_many_arguments,
        reason = "Field order matches RadioInterface.h PacketHeader plus payload."
    )]
    fn pack_cpp(
        to: u32,
        from: u32,
        id: u32,
        hop_limit: u8,
        hop_start: u8,
        want_ack: bool,
        via_mqtt: bool,
        channel: u8,
        next_hop: u8,
        relay: u8,
        payload: &[u8],
    ) -> ([u8; MAX_FRAME], usize) {
        let mut flags = hop_limit & HOP_LIMIT_MASK;
        if want_ack {
            flags |= WANT_ACK_BIT;
        }
        if via_mqtt {
            flags |= VIA_MQTT_BIT;
        }
        flags |= (hop_start & HOP_LIMIT_MASK) << HOP_START_SHIFT;
        let mut out = [0u8; MAX_FRAME];
        out[0..4].copy_from_slice(&to.to_le_bytes());
        out[4..8].copy_from_slice(&from.to_le_bytes());
        out[8..12].copy_from_slice(&id.to_le_bytes());
        out[12] = flags;
        out[13] = channel;
        out[14] = next_hop;
        out[15] = relay;
        let total = HEADER_LEN + payload.len();
        out[HEADER_LEN..total].copy_from_slice(payload);
        (out, total)
    }

    #[test]
    fn golden_broadcast_empty_matches_upstream_30ff12ee() {
        let header = sample_header();
        let frame = Frame::new(&header, &[]).expect("frame");
        let (packed, n) = pack_cpp(u32::MAX, 0x1234_5678, 1, 3, 3, false, false, 8, 0, 0, &[]);
        let expected = [
            0xff, 0xff, 0xff, 0xff, 0x78, 0x56, 0x34, 0x12, 0x01, 0x00, 0x00, 0x00, 0x63, 0x08,
            0x00, 0x00,
        ];
        assert_eq!(&packed[..n], expected.as_slice());
        assert_eq!(frame.as_bytes(), expected.as_slice());
        let mut encoded = [0u8; HEADER_LEN];
        assert_eq!(header.encode(&mut encoded), Ok(HEADER_LEN));
        assert_eq!(encoded.as_slice(), expected.as_slice());
        assert_eq!(Frame::parse(&expected).expect("parse"), frame);
    }

    #[test]
    fn golden_want_ack_via_mqtt_and_relay_bytes() {
        let mut header = sample_header();
        header.want_ack = true;
        header.via_mqtt = true;
        header.next_hop = RelayByte::from_wire(0xAB);
        header.relay_node = RelayByte::from_wire(0xCD);
        let payload = b"hi";
        let frame = Frame::new(&header, payload).expect("frame");
        let (packed, n) = pack_cpp(
            u32::MAX,
            0x1234_5678,
            1,
            3,
            3,
            true,
            true,
            8,
            0xAB,
            0xCD,
            payload,
        );
        let expected = [
            0xff, 0xff, 0xff, 0xff, 0x78, 0x56, 0x34, 0x12, 0x01, 0x00, 0x00, 0x00, 0x7b, 0x08,
            0xab, 0xcd, b'h', b'i',
        ];
        assert_eq!(&packed[..n], expected.as_slice());
        assert_eq!(frame.as_bytes(), expected.as_slice());
        assert_eq!(frame.payload(), payload);
    }

    #[test]
    fn golden_unicast_le_layout_and_max_hops() {
        let from = NodeNum::new(0x0102_0304).expect("from");
        let header = Header {
            to: Destination::from_u32(0x0a0b_0c0d),
            from,
            id: PacketId::new(0x89ab_cdef),
            hop_limit: Hops::MAX,
            hop_start: Hops::MAX,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let frame = Frame::new(&header, b"x").expect("frame");
        let (packed, n) = pack_cpp(
            0x0a0b_0c0d,
            0x0102_0304,
            0x89ab_cdef,
            7,
            7,
            false,
            false,
            0,
            0,
            0,
            b"x",
        );
        let expected = [
            0x0d, 0x0c, 0x0b, 0x0a, 0x04, 0x03, 0x02, 0x01, 0xef, 0xcd, 0xab, 0x89, 0xe7, 0x00,
            0x00, 0x00, b'x',
        ];
        assert_eq!(&packed[..n], expected.as_slice());
        assert_eq!(frame.as_bytes(), expected.as_slice());
        assert_eq!(frame.header().expect("header"), header);
    }

    #[test]
    fn parse_rejects_every_truncated_length() {
        let mut raw = [0u8; HEADER_LEN];
        raw[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        raw[4..8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        raw[8..12].copy_from_slice(&1u32.to_le_bytes());
        raw[12] = 3 | (3 << 5);
        for n in 0..HEADER_LEN {
            assert_eq!(
                Frame::parse(&raw[..n]),
                Err(WireError::Truncated),
                "len {n}"
            );
        }
        assert!(Frame::parse(&raw).is_ok());
    }

    #[test]
    fn payload_zero_max_and_oversize() {
        let header = sample_header();
        let empty = Frame::new(&header, &[]).expect("empty");
        assert_eq!(empty.len(), HEADER_LEN);
        assert_eq!(empty.payload(), b"");
        assert_eq!(Frame::parse(empty.as_bytes()).expect("parse"), empty);

        let max = [0x5au8; MAX_PAYLOAD];
        let full = Frame::new(&header, &max).expect("max");
        assert_eq!(full.len(), MAX_FRAME);
        assert_eq!(full.payload(), max.as_slice());
        assert_eq!(Frame::parse(full.as_bytes()).expect("parse"), full);

        let over = [0u8; MAX_PAYLOAD + 1];
        assert_eq!(Frame::new(&header, &over), Err(WireError::TooLong));
        assert_eq!(Frame::parse(&[0u8; MAX_FRAME + 1]), Err(WireError::TooLong));
        assert_eq!(Frame::parse(&[0u8; 256]), Err(WireError::TooLong));
    }

    #[test]
    fn hop_limit_and_hop_start_bitpack_all_legal_pairs() {
        for hop_start in 0..=7 {
            for hop_limit in 0..=7 {
                let mut header = sample_header();
                header.hop_start = Hops::new(hop_start).expect("start");
                header.hop_limit = Hops::new(hop_limit).expect("limit");
                if hop_start < hop_limit {
                    assert_eq!(Frame::new(&header, &[]), Err(WireError::Hops));
                    continue;
                }
                let frame = Frame::new(&header, &[]).expect("frame");
                let flags = frame.as_bytes().get(12).copied().expect("flags");
                assert_eq!(flags & HOP_LIMIT_MASK, hop_limit);
                assert_eq!(flags >> HOP_START_SHIFT, hop_start);
                assert_eq!(flags & WANT_ACK_BIT, 0);
                assert_eq!(flags & VIA_MQTT_BIT, 0);
                let got = frame.header().expect("header");
                assert_eq!(got.hop_limit.as_u8(), hop_limit);
                assert_eq!(got.hop_start.as_u8(), hop_start);
            }
        }
    }

    #[test]
    fn header_encode_rejects_short_buffer_and_leaves_tail() {
        let header = sample_header();
        let mut short = [0u8; 15];
        assert_eq!(header.encode(&mut short), Err(WireError::Truncated));
        let mut buf = [0xaau8; 20];
        assert_eq!(header.encode(&mut buf), Ok(HEADER_LEN));
        assert_eq!(&buf[HEADER_LEN..], &[0xaa; 4]);
    }

    #[test]
    fn decrement_hop_limit_preserves_other_flags_and_payload() {
        let mut header = sample_header();
        header.want_ack = true;
        header.via_mqtt = true;
        header.hop_limit = Hops::new(2).expect("hops");
        header.hop_start = Hops::DEFAULT;
        let payload = b"ctext";
        let mut frame = Frame::new(&header, payload).expect("frame");
        let before_flags = frame.as_bytes().get(12).copied().expect("flags");
        assert_eq!(
            frame.decrement_hop_limit(),
            Some(Hops::new(1).expect("one"))
        );
        let after = frame.as_bytes().get(12).copied().expect("flags");
        assert_eq!(after & HOP_LIMIT_MASK, 1);
        assert_eq!(after & !HOP_LIMIT_MASK, before_flags & !HOP_LIMIT_MASK);
        assert_eq!(frame.payload(), payload);
        assert_eq!(frame.header().expect("header").hop_start, Hops::DEFAULT);
        assert!(frame.header().expect("header").want_ack);
        assert!(frame.header().expect("header").via_mqtt);

        assert_eq!(frame.decrement_hop_limit(), Some(Hops::ZERO));
        let zeroed = frame;
        assert_eq!(frame.decrement_hop_limit(), None);
        assert_eq!(frame, zeroed);
        assert_eq!(frame.header().expect("header").hop_limit, Hops::ZERO);
    }

    #[test]
    fn set_relay_and_relay_mutate_do_not_rewrite_payload() {
        let header = sample_header();
        let payload = [0x3cu8; 17];
        let mut frame = Frame::new(&header, &payload).expect("frame");
        let relay = RelayByte::from_wire(0x11).expect("relay");
        let next = RelayByte::from_wire(0x22);
        assert!(frame.set_relay(relay, next));
        assert_eq!(frame.payload(), payload.as_slice());
        assert_eq!(frame.as_bytes().get(14).copied(), Some(0x22));
        assert_eq!(frame.as_bytes().get(15).copied(), Some(0x11));

        let remaining = frame.relay_mutate(relay, None).expect("mutate");
        assert_eq!(remaining.as_u8(), Hops::DEFAULT.as_u8() - 1);
        assert_eq!(frame.payload(), payload.as_slice());
        assert_eq!(frame.as_bytes().get(14).copied(), Some(0));
        assert_eq!(frame.as_bytes().get(15).copied(), Some(0x11));
        assert_eq!(
            frame.header().expect("header").hop_limit.as_u8(),
            Hops::DEFAULT.as_u8() - 1
        );
    }

    #[test]
    fn relay_mutate_is_none_at_zero_hops() {
        let mut header = sample_header();
        header.hop_limit = Hops::ZERO;
        header.hop_start = Hops::ZERO;
        let mut frame = Frame::new(&header, b"x").expect("frame");
        let before = frame;
        let relay = RelayByte::from_wire(0xAB).expect("relay");
        assert_eq!(frame.relay_mutate(relay, None), None);
        assert_eq!(frame, before);
        assert!(!frame.set_relay(relay, None));
        assert_eq!(frame.as_bytes().get(14).copied(), Some(0));
        assert_eq!(frame.as_bytes().get(15).copied(), Some(0));
    }
}
