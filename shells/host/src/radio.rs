// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use mesh_data::{MAX_MESH_PACKET, MeshPacket};
use mesh_node::{Event, Leg, NodeNum, Signal, TxReport};
use mesh_router::Snr;
use mesh_shell_shared::Radio;
use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops, PacketId, RelayByte};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::args::PeerSpec;

pub struct UdpVirtualRadio {
    sock: UdpSocket,
    peers: Vec<PeerSpec>,
    groups: Vec<SocketAddr>,
    local: SocketAddr,
    self_num: NodeNum,
    default_snr: Snr,
    rx: [u8; MAX_MESH_PACKET],
    frame: [u8; mesh_wire::MAX_FRAME],
    frame_len: usize,
}

impl UdpVirtualRadio {
    pub async fn bind(
        bind: SocketAddr,
        peers: Vec<PeerSpec>,
        groups: Vec<SocketAddr>,
        self_num: NodeNum,
        default_snr: Snr,
    ) -> io::Result<Self> {
        let sock = if groups.is_empty() {
            UdpSocket::bind(bind).await?
        } else {
            multicast_socket(bind, &groups)?
        };
        let local = sock.local_addr()?;
        Ok(Self {
            sock,
            peers,
            groups,
            local,
            self_num,
            default_snr,
            rx: [0; MAX_MESH_PACKET],
            frame: [0; mesh_wire::MAX_FRAME],
            frame_len: 0,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    pub fn set_peers(&mut self, peers: Vec<PeerSpec>) {
        self.peers = peers;
    }
}

pub fn is_self_echo(local: SocketAddr, self_num: NodeNum, from: SocketAddr, bytes: &[u8]) -> bool {
    if from == local {
        return true;
    }
    MeshPacket::decode(bytes)
        .ok()
        .is_some_and(|p| NodeNum::new(p.from) == Some(self_num))
}

fn encode_mesh(frame: &Frame, out: &mut [u8]) -> Option<usize> {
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

fn decode_mesh(bytes: &[u8]) -> Option<Frame> {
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

impl Radio for UdpVirtualRadio {
    type Error = io::Error;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
        let mut buf = [0u8; MAX_MESH_PACKET];
        let Some(n) = encode_mesh(frame, &mut buf) else {
            return Ok(TxReport::udp_only(Leg::Failed));
        };
        let Some(pkt) = buf.get(..n) else {
            return Ok(TxReport::udp_only(Leg::Failed));
        };
        for peer in &self.peers {
            self.sock.send_to(pkt, peer.addr).await?;
        }
        for group in &self.groups {
            self.sock.send_to(pkt, *group).await?;
        }
        Ok(TxReport::udp_only(Leg::Sent))
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        loop {
            let (n, from) = self.sock.recv_from(&mut self.rx).await?;
            let datagram = self.rx.get(..n).unwrap_or(&[]);
            if is_self_echo(self.local, self.self_num, from, datagram) {
                continue;
            }
            if self.groups.is_empty() && !from.ip().is_loopback() {
                continue;
            }
            let Some(frame) = decode_mesh(datagram) else {
                continue;
            };
            let bytes = frame.as_bytes();
            let Some(dst) = self.frame.get_mut(..bytes.len()) else {
                continue;
            };
            if dst.len() != bytes.len() {
                continue;
            }
            dst.copy_from_slice(bytes);
            self.frame_len = bytes.len();
            break;
        }
        let bytes = self.frame.get(..self.frame_len).unwrap_or(&[]);
        Ok(Event::Received {
            bytes,
            signal: Signal::from_snr(self.default_snr),
        })
    }
}

fn multicast_socket(bind: SocketAddr, groups: &[SocketAddr]) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(not(windows))]
    socket.set_reuse_port(true)?;
    socket.bind(&bind.into())?;
    socket.set_nonblocking(true)?;
    let std_sock: std::net::UdpSocket = socket.into();
    for group in groups {
        if let SocketAddr::V4(g) = group {
            std_sock.join_multicast_v4(g.ip(), &Ipv4Addr::UNSPECIFIED)?;
        }
    }
    std_sock.set_multicast_loop_v4(true)?;
    UdpSocket::from_std(std_sock)
}

pub fn write_bind_file(path: &std::path::Path, addr: SocketAddr) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    std::fs::write(&tmp, format!("{addr}\n"))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_wire::{ChannelHash, Destination, Header, Hops, PacketId};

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

    fn mesh_from(num: u32) -> ([u8; MAX_MESH_PACKET], usize) {
        let mut buf = [0u8; MAX_MESH_PACKET];
        let n = encode_mesh(&frame_from(num), &mut buf).expect("encode");
        (buf, n)
    }

    #[test]
    fn self_echo_matches_own_addr_or_node_num() {
        let local: SocketAddr = "127.0.0.1:1".parse().expect("addr");
        let from: SocketAddr = "127.0.0.1:9".parse().expect("from");
        let self_num = NodeNum::new(10).expect("n");
        let (own, on) = mesh_from(10);
        let (other, ot) = mesh_from(11);
        assert!(is_self_echo(
            local,
            self_num,
            local,
            own.get(..on).expect("own")
        ));
        assert!(is_self_echo(
            local,
            self_num,
            from,
            own.get(..on).expect("own")
        ));
        assert!(!is_self_echo(
            local,
            self_num,
            from,
            other.get(..ot).expect("other")
        ));
    }

    #[test]
    fn mesh_round_trip_preserves_lora_frame() {
        let frame = frame_from(10);
        let mut buf = [0u8; MAX_MESH_PACKET];
        let n = encode_mesh(&frame, &mut buf).expect("encode");
        let got = decode_mesh(buf.get(..n).expect("slice")).expect("decode");
        assert_eq!(got, frame);
    }

    #[test]
    fn decoded_only_datagram_is_dropped() {
        let wire = [0x0D, 0x0A, 0x00, 0x00, 0x00, 0x22, 0x03, 0x08, 0x01, 0x12];
        assert!(decode_mesh(&wire).is_none());
    }
}
