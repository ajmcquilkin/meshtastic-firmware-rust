use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use mesh_node::{Event, NodeNum, Signal};
use mesh_router::Snr;
use mesh_shell_shared::Radio;
use mesh_wire::{Frame, MAX_FRAME};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::args::PeerSpec;

const ENVELOPE: usize = 1 + MAX_FRAME;

pub struct UdpVirtualRadio {
    sock: UdpSocket,
    peers: Vec<PeerSpec>,
    group: Option<SocketAddr>,
    local: SocketAddr,
    self_num: NodeNum,
    default_snr: Snr,
    rx: [u8; ENVELOPE],
    rx_len: usize,
}

impl UdpVirtualRadio {
    pub async fn bind(
        bind: SocketAddr,
        peers: Vec<PeerSpec>,
        group: Option<SocketAddr>,
        self_num: NodeNum,
        default_snr: Snr,
    ) -> io::Result<Self> {
        let sock = match group {
            Some(g) => multicast_socket(bind, g)?,
            None => UdpSocket::bind(bind).await?,
        };
        let local = sock.local_addr()?;
        Ok(Self {
            sock,
            peers,
            group,
            local,
            self_num,
            default_snr,
            rx: [0; ENVELOPE],
            rx_len: 0,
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
    Frame::parse(bytes)
        .ok()
        .and_then(|f| f.header().ok())
        .is_some_and(|h| h.from == self_num)
}

impl Radio for UdpVirtualRadio {
    type Error = io::Error;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        let bytes = frame.as_bytes();
        let total = 1usize.saturating_add(bytes.len());
        let mut buf = [0u8; ENVELOPE];
        let Some(dst) = buf.get_mut(1..total) else {
            return Ok(());
        };
        if dst.len() != bytes.len() {
            return Ok(());
        }
        dst.copy_from_slice(bytes);
        for peer in &self.peers {
            if let Some(slot) = buf.get_mut(0)
                && let Some(&snr_byte) = peer.snr.quarter_db().to_ne_bytes().first()
            {
                *slot = snr_byte;
            }
            let Some(pkt) = buf.get(..total) else {
                continue;
            };
            self.sock.send_to(pkt, peer.addr).await?;
        }
        if let Some(group) = self.group {
            if let Some(slot) = buf.get_mut(0)
                && let Some(&snr_byte) = self.default_snr.quarter_db().to_ne_bytes().first()
            {
                *slot = snr_byte;
            }
            let Some(pkt) = buf.get(..total) else {
                return Ok(());
            };
            self.sock.send_to(pkt, group).await?;
        }
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        loop {
            let (n, from) = self.sock.recv_from(&mut self.rx).await?;
            if n < 2 {
                continue;
            }
            let payload = self.rx.get(1..n).unwrap_or(&[]);
            if is_self_echo(self.local, self.self_num, from, payload) {
                continue;
            }
            if self.group.is_none() && !from.ip().is_loopback() {
                continue;
            }
            self.rx_len = n;
            break;
        }
        let snr = self
            .rx
            .first()
            .copied()
            .map(|b| Snr::from_quarter_db(i8::from_ne_bytes([b])))
            .unwrap_or(Snr::from_db(0));
        let bytes = self.rx.get(1..self.rx_len).unwrap_or(&[]);
        Ok(Event::Received {
            bytes,
            signal: Signal { snr },
        })
    }
}

fn multicast_socket(bind: SocketAddr, group: SocketAddr) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(not(windows))]
    socket.set_reuse_port(true)?;
    socket.bind(&bind.into())?;
    socket.set_nonblocking(true)?;
    let std_sock: std::net::UdpSocket = socket.into();
    if let SocketAddr::V4(g) = group {
        std_sock.join_multicast_v4(g.ip(), &Ipv4Addr::UNSPECIFIED)?;
        std_sock.set_multicast_loop_v4(true)?;
    }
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

    #[test]
    fn self_echo_matches_own_addr_or_node_num() {
        let local: SocketAddr = "127.0.0.1:1".parse().expect("addr");
        let from: SocketAddr = "127.0.0.1:9".parse().expect("from");
        let self_num = NodeNum::new(10).expect("n");
        let own = frame_from(10);
        let other = frame_from(11);
        assert!(is_self_echo(local, self_num, local, own.as_bytes()));
        assert!(is_self_echo(local, self_num, from, own.as_bytes()));
        assert!(!is_self_echo(local, self_num, from, other.as_bytes()));
    }
}
