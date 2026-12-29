// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::{Data, PortNum};
use mesh_node::{Header, Instant, NodeNum};
use mesh_wire::{Frame, PacketId};

use crate::radio::DropReason;

#[derive(Clone, Debug)]
pub struct LoggedDelivery {
    pub at: Instant,
    pub node: NodeNum,
    pub header: Header,
    pub plaintext: Vec<u8>,
    pub portnum: Option<PortNum>,
}

#[derive(Clone, Debug)]
pub struct LoggedTx {
    pub at: Instant,
    pub sender: NodeNum,
    pub header: Header,
    pub airtime_ms: u32,
    pub portnum: Option<PortNum>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoggedDrop {
    pub sender: NodeNum,
    pub from: NodeNum,
    pub peer: NodeNum,
    pub packet_id: Option<PacketId>,
    pub reason: DropReason,
}

pub fn decode_text(plaintext: &[u8]) -> Option<&[u8]> {
    let data = Data::decode(plaintext).ok()?;
    if data.portnum != PortNum::TEXT_MESSAGE_APP {
        return None;
    }
    Some(data.payload)
}

pub fn parse_frame(bytes: &[u8]) -> Option<Frame> {
    Frame::parse(bytes).ok()
}
