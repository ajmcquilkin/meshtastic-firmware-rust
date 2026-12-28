use std::io;
use std::net::SocketAddr;

use mesh_driver::Radio;
use mesh_node::{Event, Signal};
use mesh_router::Snr;
use mesh_wire::{Frame, MAX_FRAME};
use tokio::net::UdpSocket;

use crate::args::PeerSpec;

const ENVELOPE: usize = 1 + MAX_FRAME;

pub struct UdpVirtualRadio {
    sock: UdpSocket,
    peers: Vec<PeerSpec>,
    rx: [u8; ENVELOPE],
    rx_len: usize,
}

impl UdpVirtualRadio {
    pub fn new(sock: UdpSocket, peers: Vec<PeerSpec>) -> Self {
        Self {
            sock,
            peers,
            rx: [0; ENVELOPE],
            rx_len: 0,
        }
    }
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
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        loop {
            let (n, from) = self.sock.recv_from(&mut self.rx).await?;
            if !from.ip().is_loopback() {
                continue;
            }
            if n < 2 {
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

pub fn write_bind_file(path: &std::path::Path, addr: SocketAddr) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    std::fs::write(&tmp, format!("{addr}\n"))?;
    std::fs::rename(&tmp, path)
}
