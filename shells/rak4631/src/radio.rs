// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address};
use mesh_data::{MAX_MESH_PACKET, MeshPacket};
use mesh_node::{Event, Leg, NodeNum, Signal, TxReport};
use mesh_router::Snr;
use mesh_shell_shared::Radio;
use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops, PacketId, RelayByte};

use crate::logbuf;

pub const MESH_GROUP: Ipv4Address = Ipv4Address::new(224, 0, 0, 69);
pub const MESH_GROUP_SCOPED: Ipv4Address = Ipv4Address::new(239, 0, 0, 69);
pub const MESH_PORT: u16 = 4403;

pub struct UdpMeshRadio {
    sock: UdpSocket<'static>,
    self_num: NodeNum,
    rx: [u8; MAX_MESH_PACKET],
    frame: [u8; mesh_wire::MAX_FRAME],
    frame_len: usize,
}

impl UdpMeshRadio {
    pub fn new(sock: UdpSocket<'static>, self_num: NodeNum) -> Self {
        Self {
            sock,
            self_num,
            rx: [0; MAX_MESH_PACKET],
            frame: [0; mesh_wire::MAX_FRAME],
            frame_len: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RadioError;

impl Radio for UdpMeshRadio {
    type Error = RadioError;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
        let mut buf = [0u8; MAX_MESH_PACKET];
        let Some(n) = encode_mesh(frame, &mut buf) else {
            return Ok(TxReport::udp_only(Leg::Failed));
        };
        let Some(pkt) = buf.get(..n) else {
            return Ok(TxReport::udp_only(Leg::Failed));
        };
        let dests = [
            IpEndpoint::new(IpAddress::Ipv4(MESH_GROUP), MESH_PORT),
            IpEndpoint::new(IpAddress::Ipv4(MESH_GROUP_SCOPED), MESH_PORT),
        ];
        let mut sent = false;
        for dest in dests {
            if self.sock.send_to(pkt, dest).await.is_ok() {
                sent = true;
            }
        }
        if !sent {
            logbuf::log(b"mesh tx fail");
            return Ok(TxReport::udp_only(Leg::Failed));
        }
        Ok(TxReport::udp_only(Leg::Sent))
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        loop {
            let Ok((n, _meta)) = self.sock.recv_from(&mut self.rx).await else {
                continue;
            };
            let datagram = self.rx.get(..n).unwrap_or(&[]);
            let Some(pkt) = MeshPacket::decode(datagram).ok() else {
                continue;
            };
            if NodeNum::new(pkt.from) == Some(self.self_num) {
                continue;
            }
            let Some(frame) = decode_mesh(datagram) else {
                continue;
            };
            let bytes = frame.as_bytes();
            let Some(dst) = self.frame.get_mut(..bytes.len()) else {
                continue;
            };
            dst.copy_from_slice(bytes);
            self.frame_len = bytes.len();
            break;
        }
        let bytes = self.frame.get(..self.frame_len).unwrap_or(&[]);
        Ok(Event::Received {
            bytes,
            signal: Signal::from_snr(Snr::from_db(0)),
        })
    }
}

pub fn encode_mesh(frame: &Frame, out: &mut [u8]) -> Option<usize> {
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

pub fn decode_mesh(bytes: &[u8]) -> Option<Frame> {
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

pub fn empty_meta() -> [PacketMetadata; 4] {
    [PacketMetadata::EMPTY; 4]
}
