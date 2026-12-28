//! Hand-written `meshtastic.Data` protobuf codec.
//!
//! Encode matches nanopb 0.4.9.3. `bitfield` is proto3 `optional` and
//! preserves [`Some(0)`].
#![no_std]
#![forbid(unsafe_code)]

/// Maximum `Data.payload` length in bytes.
pub const MAX_PAYLOAD: usize = 237;

const WIRE_VARINT: u32 = 0;
const WIRE_64: u32 = 1;
const WIRE_LEN: u32 = 2;
const WIRE_32: u32 = 5;

/// `meshtastic.PortNum`. Unknown values decode as [`PortNum::Unknown`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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
    Unknown(u32),
}

impl PortNum {
    pub const UNKNOWN_APP: Self = Self::UnknownApp;
    pub const TEXT_MESSAGE_APP: Self = Self::TextMessageApp;
    pub const POSITION_APP: Self = Self::PositionApp;
    pub const NODEINFO_APP: Self = Self::NodeInfoApp;
    pub const ROUTING_APP: Self = Self::RoutingApp;
    pub const ADMIN_APP: Self = Self::AdminApp;
    pub const TEXT_MESSAGE_COMPRESSED_APP: Self = Self::TextMessageCompressedApp;
    pub const TELEMETRY_APP: Self = Self::TelemetryApp;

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
            Self::Unknown(n) => n,
        }
    }
}

/// `meshtastic.Data`. `payload` is borrowed from the decode buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

impl<'a> Data<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut r = Reader { buf: bytes, pos: 0 };
        let mut portnum = PortNum::UnknownApp;
        let mut payload: &[u8] = &[];
        let mut want_response = false;
        let mut dest = 0;
        let mut source = 0;
        let mut request_id = 0;
        let mut reply_id = 0;
        let mut emoji = 0;
        let mut bitfield = None;

        while r.pos < r.buf.len() {
            let tag = r.varint32()?;
            let field = tag >> 3;
            let wire = tag & 7;
            match (field, wire) {
                (1, WIRE_VARINT) => portnum = PortNum::from_u32(r.varint32()?),
                (2, WIRE_LEN) => {
                    let len = r.varint32()?;
                    let n = usize::try_from(len).map_err(|_| DecodeError::LengthOverflow)?;
                    if n > MAX_PAYLOAD {
                        return Err(DecodeError::PayloadTooLong);
                    }
                    payload = r.take_len(n)?;
                }
                (3, WIRE_VARINT) => want_response = r.varint32()? != 0,
                (4, WIRE_32) => dest = r.fixed32()?,
                (5, WIRE_32) => source = r.fixed32()?,
                (6, WIRE_32) => request_id = r.fixed32()?,
                (7, WIRE_32) => reply_id = r.fixed32()?,
                (8, WIRE_32) => emoji = r.fixed32()?,
                (9, WIRE_VARINT) => bitfield = Some(r.varint32()?),
                _ => r.skip_field(wire)?,
            }
        }

        Ok(Self {
            portnum,
            payload,
            want_response,
            dest,
            source,
            request_id,
            reply_id,
            emoji,
            bitfield,
        })
    }

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(EncodeError::PayloadTooLong);
        }
        let mut w = Writer { buf: out, pos: 0 };
        if self.portnum.as_u32() != 0 {
            w.key(1, WIRE_VARINT)?;
            w.varint32(self.portnum.as_u32())?;
        }
        if !self.payload.is_empty() {
            w.key(2, WIRE_LEN)?;
            let len = u32::try_from(self.payload.len()).map_err(|_| EncodeError::PayloadTooLong)?;
            w.varint32(len)?;
            w.write_slice(self.payload)?;
        }
        if self.want_response {
            w.key(3, WIRE_VARINT)?;
            w.varint32(1)?;
        }
        if self.dest != 0 {
            w.key(4, WIRE_32)?;
            w.fixed32(self.dest)?;
        }
        if self.source != 0 {
            w.key(5, WIRE_32)?;
            w.fixed32(self.source)?;
        }
        if self.request_id != 0 {
            w.key(6, WIRE_32)?;
            w.fixed32(self.request_id)?;
        }
        if self.reply_id != 0 {
            w.key(7, WIRE_32)?;
            w.fixed32(self.reply_id)?;
        }
        if self.emoji != 0 {
            w.key(8, WIRE_32)?;
            w.fixed32(self.emoji)?;
        }
        if let Some(bits) = self.bitfield {
            w.key(9, WIRE_VARINT)?;
            w.varint32(bits)?;
        }
        Ok(w.pos)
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
pub enum DecodeError {
    Truncated,
    OverlongVarint,
    LengthOverflow,
    BadWireType,
    PayloadTooLong,
}

/// Encode failure when the output buffer is short or `payload` exceeds [`MAX_PAYLOAD`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    BufferFull,
    PayloadTooLong,
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn read_u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self.buf.get(self.pos).ok_or(DecodeError::Truncated)?;
        self.pos = self.pos.checked_add(1).ok_or(DecodeError::Truncated)?;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Truncated)?;
        let slice = self.buf.get(self.pos..end).ok_or(DecodeError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn take_len(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::LengthOverflow)?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or(DecodeError::LengthOverflow)?;
        self.pos = end;
        Ok(slice)
    }

    fn varint32(&mut self) -> Result<u32, DecodeError> {
        let mut result = 0u32;
        let mut shift = 0u32;
        for _ in 0..4 {
            let b = self.read_u8()?;
            result |= u32::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        let b = self.read_u8()?;
        if b > 0x0F {
            return Err(DecodeError::OverlongVarint);
        }
        Ok(result | (u32::from(b) << 28))
    }

    fn skip_varint(&mut self) -> Result<(), DecodeError> {
        for n in 0..10 {
            let b = self.read_u8()?;
            if b & 0x80 == 0 {
                if n == 9 && b > 1 {
                    return Err(DecodeError::OverlongVarint);
                }
                return Ok(());
            }
        }
        Err(DecodeError::OverlongVarint)
    }

    fn fixed32(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.take(4)?;
        let arr: [u8; 4] = bytes.try_into().map_err(|_| DecodeError::Truncated)?;
        Ok(u32::from_le_bytes(arr))
    }

    fn skip_field(&mut self, wire: u32) -> Result<(), DecodeError> {
        match wire {
            WIRE_VARINT => self.skip_varint(),
            WIRE_64 => {
                let _ = self.take(8)?;
                Ok(())
            }
            WIRE_LEN => {
                let len = self.varint32()?;
                let n = usize::try_from(len).map_err(|_| DecodeError::LengthOverflow)?;
                let _ = self.take_len(n)?;
                Ok(())
            }
            WIRE_32 => {
                let _ = self.take(4)?;
                Ok(())
            }
            3 | 4 | 6 | 7 => Err(DecodeError::BadWireType),
            _ => Err(DecodeError::BadWireType),
        }
    }
}

struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Writer<'_> {
    fn write_u8(&mut self, b: u8) -> Result<(), EncodeError> {
        *self.buf.get_mut(self.pos).ok_or(EncodeError::BufferFull)? = b;
        self.pos = self.pos.checked_add(1).ok_or(EncodeError::BufferFull)?;
        Ok(())
    }

    fn write_slice(&mut self, src: &[u8]) -> Result<(), EncodeError> {
        let end = self
            .pos
            .checked_add(src.len())
            .ok_or(EncodeError::BufferFull)?;
        let dst = self
            .buf
            .get_mut(self.pos..end)
            .ok_or(EncodeError::BufferFull)?;
        if dst.len() != src.len() {
            return Err(EncodeError::BufferFull);
        }
        dst.copy_from_slice(src);
        self.pos = end;
        Ok(())
    }

    fn varint32(&mut self, mut v: u32) -> Result<(), EncodeError> {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            self.write_u8(b)?;
            if v == 0 {
                return Ok(());
            }
        }
    }

    fn key(&mut self, field: u32, wire: u32) -> Result<(), EncodeError> {
        self.varint32((field << 3) | wire)
    }

    fn fixed32(&mut self, v: u32) -> Result<(), EncodeError> {
        self.write_slice(&v.to_le_bytes())
    }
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
        assert_eq!(got.portnum, msg.portnum);
        assert_eq!(got.payload, msg.payload);
        assert_eq!(got.want_response, msg.want_response);
        assert_eq!(got.dest, msg.dest);
        assert_eq!(got.source, msg.source);
        assert_eq!(got.request_id, msg.request_id);
        assert_eq!(got.reply_id, msg.reply_id);
        assert_eq!(got.emoji, msg.emoji);
        assert_eq!(got.bitfield, msg.bitfield);
    }

    #[test]
    fn golden_text_hello_bitfield_zero() {
        let msg = Data::decode(GOLDEN_TEXT_HELLO_BITFIELD0).expect("decode");
        assert_eq!(msg.portnum, PortNum::TEXT_MESSAGE_APP);
        assert_eq!(msg.payload, b"hello");
        assert!(!msg.want_response);
        assert_eq!(msg.dest, 0);
        assert_eq!(msg.source, 0);
        assert_eq!(msg.request_id, 0);
        assert_eq!(msg.reply_id, 0);
        assert_eq!(msg.emoji, 0);
        assert_eq!(msg.bitfield, Some(0));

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
        assert_eq!(PortNum::from_u32(2), PortNum::Unknown(2));
        assert_eq!(PortNum::POSITION_APP.as_u32(), 3);
        assert_eq!(PortNum::NODEINFO_APP.as_u32(), 4);
        assert_eq!(PortNum::ROUTING_APP.as_u32(), 5);
        assert_eq!(PortNum::ADMIN_APP.as_u32(), 6);
        assert_eq!(PortNum::TEXT_MESSAGE_COMPRESSED_APP.as_u32(), 7);
        assert_eq!(PortNum::TELEMETRY_APP.as_u32(), 67);
    }

    #[test]
    fn unknown_fields_skipped() {
        let wire = [
            0x08, 0x01, 0x78, 0x2A, 0x12, 0x05, b'h', b'e', b'l', b'l', b'o', 0x09, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x52, 0x03, b's', b'i', b'g', 0x48, 0x00,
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
    fn mismatched_wire_type_is_skipped() {
        let wire = [0x0D, 0x01, 0x00, 0x00, 0x00, 0x08, 0x04];
        let msg = Data::decode(&wire).expect("decode");
        assert_eq!(msg.portnum, PortNum::NODEINFO_APP);
        assert_eq!(msg.dest, 0);
    }

    #[test]
    fn malformed_corpus_is_rejected() {
        let cases: &[(&[u8], DecodeError)] = &[
            (&[0x08, 0x80], DecodeError::Truncated),
            (
                &[0x08, 0x80, 0x80, 0x80, 0x80, 0x10],
                DecodeError::OverlongVarint,
            ),
            (
                &[0x08, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00],
                DecodeError::OverlongVarint,
            ),
            (&[0x12, 0x05, 0x68, 0x65], DecodeError::LengthOverflow),
            (&[0x0B], DecodeError::BadWireType),
            (&[0x0C], DecodeError::BadWireType),
            (&[0x0E], DecodeError::BadWireType),
            (&[0x0F], DecodeError::BadWireType),
            (&[0x25, 0x01, 0x02], DecodeError::Truncated),
            (&[0x09, 0x01, 0x02, 0x03], DecodeError::Truncated),
            (&[0x1A, 0x04, 0x00], DecodeError::LengthOverflow),
            (&[0x80], DecodeError::Truncated),
        ];
        for (bytes, err) in cases {
            assert_eq!(Data::decode(bytes), Err(*err), "{bytes:?}");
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
