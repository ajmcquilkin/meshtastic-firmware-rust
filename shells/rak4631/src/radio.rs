// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address};
use mesh_data::{MAX_MESH_PACKET, MeshPacket};
use mesh_node::{Event, Leg, NodeNum, Signal, TxReport};
use mesh_router::Snr;
use mesh_shell_shared::{Radio, decode_udp_mesh, encode_udp_mesh};
use mesh_wire::Frame;

use crate::logbuf;

pub(crate) const MESH_GROUP: Ipv4Address = Ipv4Address::new(224, 0, 0, 69);
pub(crate) const MESH_GROUP_SCOPED: Ipv4Address = Ipv4Address::new(239, 0, 0, 69);
pub(crate) const MESH_PORT: u16 = 4403;

pub(crate) struct UdpMeshRadio {
    sock: UdpSocket<'static>,
    self_num: NodeNum,
    rx: [u8; MAX_MESH_PACKET],
    frame: [u8; mesh_wire::MAX_FRAME],
    frame_len: usize,
}

impl UdpMeshRadio {
    pub(crate) fn new(sock: UdpSocket<'static>, self_num: NodeNum) -> Self {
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
pub(crate) struct RadioError;

impl Radio for UdpMeshRadio {
    type Error = RadioError;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
        let mut buf = [0u8; MAX_MESH_PACKET];
        let Some(n) = encode_udp_mesh(frame, &mut buf) else {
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
            let Some(frame) = decode_udp_mesh(datagram) else {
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

pub(crate) fn empty_meta() -> [PacketMetadata; 4] {
    [PacketMetadata::EMPTY; 4]
}
