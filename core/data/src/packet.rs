// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{DecodeError, EncodeError, borrow_bytes, encode_pb, map_decode};
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

/// nanopb `MeshPacket.encrypted` max_size in firmware `30ff12ee` `mesh.options`.
pub const MAX_ENCRYPTED: usize = 256;
/// Bound for a UDP datagram holding one encoded `MeshPacket`.
pub const MAX_MESH_PACKET: usize = 512;

/// `meshtastic.MeshPacket` as firmware `30ff12ee` `UdpMulticastHandler.h` puts it
/// on UDP (`239.0.0.69:4403` at that commit; 2.6/2.7 and current `develop` use
/// `224.0.0.69:4403`). RX accepts only `payload_variant = encrypted`.
/// `from`/`to`/`id` are proto3 `fixed32`; `channel`/`hop_limit`/`hop_start`/
/// `next_hop`/`relay_node` are nanopb `int_size:8`. Empty `encrypted` is still
/// emitted so the oneof tag exists (otherwise the datagram is dropped).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshPacket<'a> {
    pub from: u32,
    pub to: u32,
    pub channel: u32,
    pub encrypted: Option<&'a [u8]>,
    pub id: u32,
    pub hop_limit: u32,
    pub want_ack: bool,
    pub via_mqtt: bool,
    pub hop_start: u32,
    pub next_hop: u32,
    pub relay_node: u32,
}

impl<'a> MeshPacket<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut msg = pb::MeshPacket::default();
        msg.decode_from_bytes(bytes).map_err(map_decode)?;
        let encrypted = match msg.payload_variant {
            Some(pb::MeshPacket_::PayloadVariant::Encrypted(ref ct)) => {
                Some(borrow_bytes(bytes, ct.as_slice()))
            }
            Some(pb::MeshPacket_::PayloadVariant::Decoded(_)) | None => None,
        };
        Ok(Self {
            from: msg.from,
            to: msg.to,
            channel: msg.channel,
            encrypted,
            id: msg.id,
            hop_limit: msg.hop_limit,
            want_ack: msg.want_ack,
            via_mqtt: msg.via_mqtt,
            hop_start: msg.hop_start,
            next_hop: msg.next_hop,
            relay_node: msg.relay_node,
        })
    }

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        if let Some(ct) = self.encrypted
            && ct.len() > MAX_ENCRYPTED
        {
            return Err(EncodeError::PayloadTooLong);
        }
        let payload_variant = match self.encrypted {
            Some(ct) => Some(pb::MeshPacket_::PayloadVariant::Encrypted(
                heapless::Vec::from_slice(ct).map_err(|_| EncodeError::PayloadTooLong)?,
            )),
            None => None,
        };
        let msg = pb::MeshPacket {
            from: self.from,
            to: self.to,
            channel: self.channel,
            id: self.id,
            hop_limit: self.hop_limit,
            want_ack: self.want_ack,
            via_mqtt: self.via_mqtt,
            hop_start: self.hop_start,
            next_hop: self.next_hop,
            relay_node: self.relay_node,
            payload_variant,
            ..pb::MeshPacket::default()
        };
        encode_pb(&msg, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent proto3 packer matching nanopb field order for firmware `30ff12ee`.
    struct Packer {
        out: [u8; MAX_MESH_PACKET],
        n: usize,
    }

    impl Packer {
        fn new() -> Self {
            Self {
                out: [0u8; MAX_MESH_PACKET],
                n: 0,
            }
        }

        fn put(&mut self, b: u8) {
            self.out[self.n] = b;
            self.n += 1;
        }

        fn put_slice(&mut self, s: &[u8]) {
            self.out[self.n..self.n + s.len()].copy_from_slice(s);
            self.n += s.len();
        }

        fn varint(&mut self, mut v: u32) {
            loop {
                let mut b = (v & 0x7F) as u8;
                v >>= 7;
                if v != 0 {
                    b |= 0x80;
                }
                self.put(b);
                if v == 0 {
                    break;
                }
            }
        }
    }

    fn pack(msg: &MeshPacket<'_>) -> ([u8; MAX_MESH_PACKET], usize) {
        let mut p = Packer::new();
        if msg.from != 0 {
            p.put(0x0D);
            p.put_slice(&msg.from.to_le_bytes());
        }
        if msg.to != 0 {
            p.put(0x15);
            p.put_slice(&msg.to.to_le_bytes());
        }
        if msg.channel != 0 {
            p.put(0x18);
            p.varint(msg.channel);
        }
        if let Some(ct) = msg.encrypted {
            p.put(0x2A);
            p.varint(ct.len() as u32);
            p.put_slice(ct);
        }
        if msg.id != 0 {
            p.put(0x35);
            p.put_slice(&msg.id.to_le_bytes());
        }
        if msg.hop_limit != 0 {
            p.put(0x48);
            p.varint(msg.hop_limit);
        }
        if msg.want_ack {
            p.put(0x50);
            p.varint(1);
        }
        if msg.via_mqtt {
            p.put(0x70);
            p.varint(1);
        }
        if msg.hop_start != 0 {
            p.put(0x78);
            p.varint(msg.hop_start);
        }
        if msg.next_hop != 0 {
            p.put(0x90);
            p.put(0x01);
            p.varint(msg.next_hop);
        }
        if msg.relay_node != 0 {
            p.put(0x98);
            p.put(0x01);
            p.varint(msg.relay_node);
        }
        (p.out, p.n)
    }

    /// firmware `30ff12ee` nanopb: broadcast encrypted LongFast-shaped header.
    const GOLDEN_BROADCAST_ENCRYPTED: &[u8] = &[
        0x0D, 0x78, 0x56, 0x34, 0x12, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, 0x18, 0x08, 0x2A, 0x02, 0xAA,
        0xBB, 0x35, 0x01, 0x00, 0x00, 0x00, 0x48, 0x03, 0x78, 0x03, 0x98, 0x01, 0x78,
    ];

    /// `meshtastic.Data` `portnum=TEXT_MESSAGE_APP`, payload `hello`, `bitfield=Some(0)`,
    /// AES-CTR LongFast `AQ==` (`DEFAULT_PSK`), packet id `1`, from `0x12345678`, extraNonce `0`.
    /// Ciphertext produced by OpenSSL 3 AES-128-CTR matching firmware `30ff12ee` `initNonce`.
    const GOLDEN_LONGFAST_HELLO_CT: &[u8] = &[
        0xE7, 0x7A, 0x51, 0x9D, 0x3C, 0x49, 0x10, 0x09, 0x85, 0xCB, 0x40,
    ];
    const GOLDEN_UDP_LONGFAST_HELLO: &[u8] = &[
        0x0D, 0x78, 0x56, 0x34, 0x12, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, 0x18, 0x08, 0x2A, 0x0B, 0xE7,
        0x7A, 0x51, 0x9D, 0x3C, 0x49, 0x10, 0x09, 0x85, 0xCB, 0x40, 0x35, 0x01, 0x00, 0x00, 0x00,
        0x48, 0x03, 0x78, 0x03, 0x98, 0x01, 0x78,
    ];

    fn encode_to(msg: &MeshPacket<'_>) -> ([u8; MAX_MESH_PACKET], usize) {
        let mut buf = [0u8; MAX_MESH_PACKET];
        let n = msg.encode(&mut buf).expect("encode");
        (buf, n)
    }

    #[test]
    fn golden_broadcast_encrypted_matches_independent_packer() {
        let msg = MeshPacket {
            from: 0x1234_5678,
            to: u32::MAX,
            channel: 8,
            encrypted: Some(&[0xAA, 0xBB]),
            id: 1,
            hop_limit: 3,
            hop_start: 3,
            relay_node: 0x78,
            ..MeshPacket::default()
        };
        let (packed, n) = pack(&msg);
        assert_eq!(packed.get(..n).expect("slice"), GOLDEN_BROADCAST_ENCRYPTED);
        let (buf, m) = encode_to(&msg);
        assert_eq!(buf.get(..m).expect("slice"), GOLDEN_BROADCAST_ENCRYPTED);
        assert_eq!(
            MeshPacket::decode(GOLDEN_BROADCAST_ENCRYPTED).expect("d"),
            msg
        );
    }

    #[test]
    fn empty_encrypted_emits_oneof_tag() {
        let msg = MeshPacket {
            from: 1,
            encrypted: Some(&[]),
            ..MeshPacket::default()
        };
        let (buf, n) = encode_to(&msg);
        assert_eq!(
            buf.get(..n).expect("slice"),
            &[0x0D, 0x01, 0x00, 0x00, 0x00, 0x2A, 0x00]
        );
        let got = MeshPacket::decode(buf.get(..n).expect("slice")).expect("d");
        assert_eq!(got, msg);
    }

    #[test]
    fn absent_encrypted_is_none() {
        let msg = MeshPacket {
            from: 1,
            encrypted: None,
            ..MeshPacket::default()
        };
        let (buf, n) = encode_to(&msg);
        let got = MeshPacket::decode(buf.get(..n).expect("slice")).expect("d");
        assert_eq!(got, msg);
    }

    #[test]
    fn flags_and_relay_round_trip() {
        let msg = MeshPacket {
            from: 0x0A0B_0C0D,
            to: 0x0102_0304,
            channel: 8,
            encrypted: Some(b"ct"),
            id: 0x89AB_CDEF,
            hop_limit: 7,
            want_ack: true,
            via_mqtt: true,
            hop_start: 7,
            next_hop: 0xAB,
            relay_node: 0xCD,
        };
        let (packed, n) = pack(&msg);
        let (buf, m) = encode_to(&msg);
        assert_eq!(buf.get(..m).expect("a"), packed.get(..n).expect("b"));
        assert_eq!(
            MeshPacket::decode(buf.get(..m).expect("slice")).expect("d"),
            msg
        );
    }

    #[test]
    fn longfast_hello_ciphertext_wraps() {
        let msg = MeshPacket {
            from: 0x1234_5678,
            to: u32::MAX,
            channel: 8,
            encrypted: Some(GOLDEN_LONGFAST_HELLO_CT),
            id: 1,
            hop_limit: 3,
            hop_start: 3,
            relay_node: 0x78,
            ..MeshPacket::default()
        };
        let (buf, n) = encode_to(&msg);
        assert_eq!(buf.get(..n).expect("slice"), GOLDEN_UDP_LONGFAST_HELLO);
        assert_eq!(
            MeshPacket::decode(GOLDEN_UDP_LONGFAST_HELLO).expect("d"),
            msg
        );
    }

    #[test]
    fn encrypted_257_rejected() {
        let ct = [0u8; MAX_ENCRYPTED + 1];
        let msg = MeshPacket {
            encrypted: Some(&ct),
            ..MeshPacket::default()
        };
        let mut buf = [0u8; MAX_MESH_PACKET];
        assert_eq!(msg.encode(&mut buf), Err(EncodeError::PayloadTooLong));
        let mut wire = [0u8; 4 + MAX_ENCRYPTED];
        wire[0] = 0x2A;
        wire[1] = 0x81;
        wire[2] = 0x02;
        assert_eq!(MeshPacket::decode(&wire), Err(DecodeError::PayloadTooLong));
    }

    #[test]
    fn unknown_fields_skipped() {
        let mut wire = GOLDEN_BROADCAST_ENCRYPTED.to_vec();
        wire.extend_from_slice(&[0x45, 0x00, 0x00, 0x00, 0x00]);
        let msg = MeshPacket::decode(&wire).expect("d");
        assert_eq!(
            msg,
            MeshPacket {
                from: 0x1234_5678,
                to: u32::MAX,
                channel: 8,
                encrypted: Some(&[0xAA, 0xBB]),
                id: 1,
                hop_limit: 3,
                hop_start: 3,
                relay_node: 0x78,
                ..MeshPacket::default()
            }
        );
    }

    #[test]
    fn decoded_payload_is_ignored() {
        let wire = [0x22, 0x02, 0x08, 0x01, 0x0D, 0x02, 0x00, 0x00, 0x00];
        let msg = MeshPacket::decode(&wire).expect("d");
        assert_eq!(
            msg,
            MeshPacket {
                from: 2,
                encrypted: None,
                ..MeshPacket::default()
            }
        );
    }

    /// Live UDP datagrams from GitHub Actions `interop` vs
    /// `meshtastic/meshtasticd:beta` digest `sha256:23e92b1331a3a471eaef0c63cbca4365ca40b3111a9781cfdbe5a5114e5773d4`
    /// (run 52403948858). Payload format matches firmware `30ff12ee`.
    const GOLDEN_UDP_HOST_FROM_HOST: &[u8] = &[
        0x0D, 0x0A, 0x00, 0x00, 0x00, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, 0x18, 0x08, 0x2A, 0x0F, 0x10,
        0x15, 0x52, 0x93, 0x69, 0xD8, 0x3D, 0xBB, 0x54, 0xD7, 0x64, 0xE7, 0xD3, 0xB0, 0x73, 0x35,
        0x00, 0x18, 0x5F, 0x76, 0x48, 0x03, 0x78, 0x03, 0x98, 0x01, 0x0A,
    ];
    const GOLDEN_UDP_D_RELAY_HOST: &[u8] = &[
        0x0D, 0x0A, 0x00, 0x00, 0x00, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, 0x18, 0x08, 0x2A, 0x0F, 0x10,
        0x15, 0x52, 0x93, 0x69, 0xD8, 0x3D, 0xBB, 0x54, 0xD7, 0x64, 0xE7, 0xD3, 0xB0, 0x73, 0x35,
        0x00, 0x18, 0x5F, 0x76, 0x48, 0x02, 0x58, 0x64, 0x78, 0x03, 0x98, 0x01, 0x60, 0xA8, 0x01,
        0x06,
    ];
    const GOLDEN_UDP_D_FROM_D: &[u8] = &[
        0x0D, 0x60, 0x53, 0x07, 0x05, 0x15, 0xFF, 0xFF, 0xFF, 0xFF, 0x18, 0x08, 0x2A, 0x0C, 0x35,
        0x5E, 0x70, 0xBD, 0xEF, 0xA3, 0xDE, 0x84, 0x8B, 0xC3, 0x5F, 0x93, 0x35, 0xE5, 0x03, 0xE8,
        0x49, 0x48, 0x03, 0x58, 0x46, 0x78, 0x03, 0x98, 0x01, 0x60,
    ];
    const GOLDEN_UDP_HOST_CT: &[u8] = &[
        0x10, 0x15, 0x52, 0x93, 0x69, 0xD8, 0x3D, 0xBB, 0x54, 0xD7, 0x64, 0xE7, 0xD3, 0xB0, 0x73,
    ];
    const GOLDEN_UDP_D_CT: &[u8] = &[
        0x35, 0x5E, 0x70, 0xBD, 0xEF, 0xA3, 0xDE, 0x84, 0x8B, 0xC3, 0x5F, 0x93,
    ];

    #[test]
    fn live_meshtasticd_host_text_datagram() {
        let want = MeshPacket {
            from: 10,
            to: u32::MAX,
            channel: 8,
            encrypted: Some(GOLDEN_UDP_HOST_CT),
            id: 0x765F_1800,
            hop_limit: 3,
            hop_start: 3,
            relay_node: 10,
            ..MeshPacket::default()
        };
        assert_eq!(
            MeshPacket::decode(GOLDEN_UDP_HOST_FROM_HOST).expect("d"),
            want
        );
    }

    #[test]
    fn live_meshtasticd_relays_host_with_decremented_hops() {
        let orig = MeshPacket::decode(GOLDEN_UDP_HOST_FROM_HOST).expect("o");
        let mut want = orig;
        want.hop_limit = orig.hop_limit.saturating_sub(1);
        want.relay_node = 0x60;
        assert_eq!(
            MeshPacket::decode(GOLDEN_UDP_D_RELAY_HOST).expect("r"),
            want
        );
    }

    #[test]
    fn live_meshtasticd_text_datagram() {
        let want = MeshPacket {
            from: 0x0507_5360,
            to: u32::MAX,
            channel: 8,
            encrypted: Some(GOLDEN_UDP_D_CT),
            id: 0x49E8_03E5,
            hop_limit: 3,
            hop_start: 3,
            relay_node: 0x60,
            ..MeshPacket::default()
        };
        assert_eq!(MeshPacket::decode(GOLDEN_UDP_D_FROM_D).expect("d"), want);
    }
}
