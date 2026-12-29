// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use mesh_data::{Data, PortNum};
use mesh_node::{ClassifiedRx, Delivery, Outgoing, PacketId, SendError};
use mesh_shell_shared::ClientInterface;
use mesh_wire::{Destination, Hops};

use crate::logbuf;

pub const TEXT_MAX: usize = mesh_data::MAX_PAYLOAD;

#[derive(Clone, Copy)]
pub struct TextOut {
    buf: [u8; TEXT_MAX],
    len: u8,
}

impl TextOut {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > TEXT_MAX {
            return None;
        }
        let mut buf = [0u8; TEXT_MAX];
        let dst = buf.get_mut(..bytes.len())?;
        dst.copy_from_slice(bytes);
        let len = u8::try_from(bytes.len()).ok()?;
        Some(Self { buf, len })
    }

    fn as_slice(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

pub static SEND: Channel<CriticalSectionRawMutex, TextOut, 2> = Channel::new();

pub struct ChannelClient {
    hop_limit: Hops,
    current: TextOut,
}

impl ChannelClient {
    pub fn new(hop_limit: Hops) -> Self {
        Self {
            hop_limit,
            current: TextOut {
                buf: [0; TEXT_MAX],
                len: 0,
            },
        }
    }
}

impl ClientInterface for ChannelClient {
    async fn next_request(&mut self) -> Outgoing<'_> {
        self.current = SEND.receive().await;
        Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: self.hop_limit,
            want_ack: false,
            payload: self.current.as_slice(),
        }
    }

    fn on_request_result(&mut self, result: Result<PacketId, SendError>) {
        match result {
            Ok(id) => logbuf::log_u32(b"sent id=", id.get()),
            Err(SendError::QueueFull) => logbuf::log(b"send_error QueueFull"),
            Err(SendError::PayloadTooLong) => logbuf::log(b"send_error PayloadTooLong"),
            Err(SendError::Dest) => logbuf::log(b"send_error Dest"),
            Err(SendError::Crypto) => logbuf::log(b"send_error Crypto"),
        }
    }

    fn deliver(&mut self, delivery: Delivery<'_>) {
        let from = delivery.header.from.get();
        let text = Data::decode(delivery.plaintext)
            .ok()
            .filter(|d| d.portnum == PortNum::TEXT_MESSAGE_APP)
            .map(|d| d.payload);
        let Some(text) = text else {
            return;
        };
        logbuf::log_rx(from, text);
    }

    fn hear(&mut self, rx: ClassifiedRx<'_>) {
        if let Some(slot) = rx.to_slot() {
            crate::heard::push(slot);
        }
    }
}
