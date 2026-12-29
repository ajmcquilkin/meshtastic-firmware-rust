// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use mesh_data::{ClientPacket, Data, HeardIds, HeardSlot, PortNum, RxMeta};
use mesh_node::{ClassifiedRx, Delivery, Outgoing, PacketId, SendError};
use mesh_shell_shared::{ClientInterface, NodeSettings};
use mesh_wire::{Destination, Hops};

use crate::logbuf;
use crate::persist;

pub(crate) const PACKET_MAX: usize = mesh_data::MAX_PAYLOAD;

#[derive(Clone, Copy)]
pub(crate) struct PacketOut {
    dest: Destination,
    hop_limit: Hops,
    want_ack: bool,
    channel: u8,
    id: Option<PacketId>,
    portnum: PortNum,
    buf: [u8; PACKET_MAX],
    len: u8,
    request_id: u32,
    bitfield: Option<u32>,
}

impl PacketOut {
    pub(crate) fn from_client(pkt: ClientPacket<'_>, max_hops: Hops) -> Option<Self> {
        if pkt.data.payload.len() > PACKET_MAX {
            return None;
        }
        let dest = Destination::from_u32(pkt.to);
        let requested = u8::try_from(pkt.hop_limit).ok().and_then(Hops::new);
        let hop_limit = match requested {
            Some(h) if h.as_u8() > max_hops.as_u8() => max_hops,
            Some(h) if h.as_u8() > 0 => h,
            _ => max_hops,
        };
        let channel = u8::try_from(pkt.channel).ok()?;
        let mut buf = [0u8; PACKET_MAX];
        let dst = buf.get_mut(..pkt.data.payload.len())?;
        dst.copy_from_slice(pkt.data.payload);
        let len = u8::try_from(pkt.data.payload.len()).ok()?;
        Some(Self {
            dest,
            hop_limit,
            want_ack: pkt.want_ack,
            channel,
            id: PacketId::from_wire(pkt.id),
            portnum: pkt.data.portnum,
            buf,
            len,
            request_id: pkt.data.request_id,
            bitfield: pkt.data.bitfield,
        })
    }

    fn payload(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

pub(crate) static SEND: Channel<CriticalSectionRawMutex, PacketOut, 2> = Channel::new();

pub(crate) struct ChannelClient {
    current: PacketOut,
}

impl ChannelClient {
    pub(crate) fn new() -> Self {
        Self {
            current: PacketOut {
                dest: Destination::BROADCAST,
                hop_limit: Hops::DEFAULT,
                want_ack: false,
                channel: 0,
                id: None,
                portnum: PortNum::TEXT_MESSAGE_APP,
                buf: [0; PACKET_MAX],
                len: 0,
                request_id: 0,
                bitfield: Some(0),
            },
        }
    }
}

impl ClientInterface for ChannelClient {
    async fn next_request(&mut self) -> Outgoing<'_> {
        self.current = SEND.receive().await;
        Outgoing {
            dest: self.current.dest,
            hop_limit: self.current.hop_limit,
            want_ack: self.current.want_ack,
            channel: self.current.channel,
            id: self.current.id,
            data: Data {
                portnum: self.current.portnum,
                payload: self.current.payload(),
                request_id: self.current.request_id,
                bitfield: self.current.bitfield,
                ..Data::default()
            },
        }
    }

    fn on_request_result(&mut self, result: Result<PacketId, SendError>) {
        match result {
            Ok(id) => {
                logbuf::log_u32(b"sent id=", id.get());
                if let Some(slot) = echo_slot(&self.current, id, crate::board::node_num().get()) {
                    crate::heard::push(slot);
                }
            }
            Err(SendError::QueueFull) => logbuf::log(b"send_error QueueFull"),
            Err(SendError::PayloadTooLong) => logbuf::log(b"send_error PayloadTooLong"),
            Err(SendError::Dest) => logbuf::log(b"send_error Dest"),
            Err(SendError::Crypto) => logbuf::log(b"send_error Crypto"),
            Err(SendError::Airtime) => logbuf::log(b"send_error Airtime"),
        }
    }

    fn deliver(&mut self, _delivery: Delivery<'_>) {}

    fn hear(&mut self, rx: ClassifiedRx<'_>) {
        if let Some(slot) = rx.to_slot() {
            crate::heard::push(slot);
        }
    }

    fn node_config(&self) -> Option<NodeSettings> {
        let cfg = persist::live();
        let hop = Hops::new(cfg.lora.hop_limit).unwrap_or(Hops::DEFAULT);
        Some(NodeSettings {
            max_hop_limit: hop,
            owner: cfg.owner,
            tx_enabled: cfg.lora.tx_enabled,
            neighbor_info: cfg.neighbor_info,
            telemetry: cfg.telemetry,
            position: cfg.position,
        })
    }
}

fn echo_slot(pkt: &PacketOut, id: PacketId, from: u32) -> Option<HeardSlot> {
    let mut encoded = [0u8; PACKET_MAX];
    let data = Data {
        portnum: pkt.portnum,
        payload: pkt.payload(),
        request_id: pkt.request_id,
        bitfield: pkt.bitfield,
        ..Data::default()
    };
    let n = data.encode(&mut encoded).ok()?;
    HeardSlot::new(
        mesh_data::Addressing::ToUs,
        RxMeta {
            duplicate: false,
            relayed_by_us: false,
            rssi_dbm: 0,
            snr_quarter_db: 0,
        },
        true,
        HeardIds {
            from,
            to: pkt.dest.as_u32(),
            id: id.get(),
            channel: pkt.channel,
            hop_limit: pkt.hop_limit.as_u8(),
            hop_start: pkt.hop_limit.as_u8(),
            want_ack: pkt.want_ack,
            via_mqtt: false,
            next_hop: 0,
            relay_node: 0,
        },
        encoded.get(..n)?,
    )
}
