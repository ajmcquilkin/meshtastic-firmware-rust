// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::{Data, PortNum};
use mesh_node::{Header, Instant, NodeNum};
use mesh_wire::{Frame, PacketId};

use crate::radio::DropReason;

/// meshtastic/firmware `PacketHeader` flags byte (offset 12): hop_limit 0..2, hop_start 5..7.
const FLAGS_OFFSET: usize = 12;
const HOP_LIMIT_MASK: u8 = 0x07;
const HOP_START_SHIFT: u8 = 5;

pub(crate) fn hops_from_flags(bytes: &[u8]) -> Option<(u8, u8)> {
    let flags = *bytes.get(FLAGS_OFFSET)?;
    Some((flags & HOP_LIMIT_MASK, flags >> HOP_START_SHIFT))
}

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
    pub hop_limit: u8,
    pub hop_start: u8,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hops_from_flags_table() {
        struct Case {
            name: &'static str,
            hop_limit: u8,
            hop_start: u8,
            len: usize,
            want: Option<(u8, u8)>,
        }
        let cases = [
            Case {
                name: "empty",
                hop_limit: 0,
                hop_start: 0,
                len: 0,
                want: None,
            },
            Case {
                name: "twelve",
                hop_limit: 3,
                hop_start: 3,
                len: 12,
                want: None,
            },
            Case {
                name: "equal_default",
                hop_limit: 3,
                hop_start: 3,
                len: 13,
                want: Some((3, 3)),
            },
            Case {
                name: "over_start",
                hop_limit: 4,
                hop_start: 3,
                len: 13,
                want: Some((4, 3)),
            },
            Case {
                name: "max",
                hop_limit: 7,
                hop_start: 7,
                len: 16,
                want: Some((7, 7)),
            },
        ];
        let got: Vec<(&str, Option<(u8, u8)>)> = cases
            .iter()
            .map(|case| {
                let mut bytes = [0u8; 16];
                if let Some(slot) = bytes.get_mut(12) {
                    *slot = case.hop_limit | (case.hop_start << 5);
                }
                (
                    case.name,
                    hops_from_flags(bytes.get(..case.len).unwrap_or(&[])),
                )
            })
            .collect();
        let want: Vec<(&str, Option<(u8, u8)>)> =
            cases.iter().map(|case| (case.name, case.want)).collect();
        assert_eq!(got, want);
    }
}
