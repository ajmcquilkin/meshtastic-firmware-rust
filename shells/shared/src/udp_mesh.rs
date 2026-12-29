// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::MeshPacket;
use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops, NodeNum, PacketId, RelayByte};

pub fn encode_udp_mesh(frame: &Frame, out: &mut [u8]) -> Option<usize> {
    let header = frame.header().ok()?;
    let pkt = MeshPacket {
        from: header.from.get(),
        to: header.to.as_u32(),
        channel: u32::from(header.channel.as_u8()),
        encrypted: Some(frame.payload()),
        id: PacketId::to_wire(header.id),
        hop_limit: u32::from(header.hop_limit.as_u8()),
        want_ack: header.want_ack,
        via_mqtt: header.via_mqtt,
        hop_start: u32::from(header.hop_start.as_u8()),
        next_hop: u32::from(RelayByte::to_wire(header.next_hop)),
        relay_node: u32::from(RelayByte::to_wire(header.relay_node)),
    };
    pkt.encode(out).ok()
}

pub fn decode_udp_mesh(bytes: &[u8]) -> Option<Frame> {
    let pkt = MeshPacket::decode(bytes).ok()?;
    let encrypted = pkt.encrypted?;
    if pkt.hop_limit > 7 || pkt.hop_start > 7 {
        return None;
    }
    let from = NodeNum::new(pkt.from)?;
    let hop_limit = Hops::new(u8::try_from(pkt.hop_limit).ok()?)?;
    let hop_start = Hops::new(u8::try_from(pkt.hop_start).ok()?)?;
    let channel = u8::try_from(pkt.channel).ok()?;
    let next = u8::try_from(pkt.next_hop).ok()?;
    let relay = u8::try_from(pkt.relay_node).ok()?;
    let header = Header {
        to: Destination::from_u32(pkt.to),
        from,
        id: PacketId::from_wire(pkt.id),
        hop_limit,
        hop_start,
        want_ack: pkt.want_ack,
        via_mqtt: pkt.via_mqtt,
        channel: ChannelHash::new(channel),
        next_hop: RelayByte::from_wire(next),
        relay_node: RelayByte::from_wire(relay),
    };
    Frame::new(&header, encrypted).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_from(num: u32) -> Frame {
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(num).expect("node"),
            id: PacketId::new(1),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        Frame::new(&header, b"x").expect("frame")
    }

    #[test]
    fn mesh_round_trip_preserves_lora_frame() {
        let frame = frame_from(10);
        let mut buf = [0u8; mesh_data::MAX_MESH_PACKET];
        let n = encode_udp_mesh(&frame, &mut buf).expect("encode");
        let got = decode_udp_mesh(buf.get(..n).expect("slice")).expect("decode");
        assert_eq!(got, frame);
    }

    #[test]
    fn decoded_only_datagram_is_dropped() {
        let wire = [0x0D, 0x0A, 0x00, 0x00, 0x00, 0x22, 0x03, 0x08, 0x01, 0x12];
        assert!(decode_udp_mesh(&wire).is_none());
    }
}
