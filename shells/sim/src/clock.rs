// SPDX-License-Identifier: MIT OR Apache-2.0
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use mesh_node::Instant;

pub enum Kind {
    Wake(usize),
    TxDone {
        sender: usize,
        bytes: Vec<u8>,
    },
    HeldTx {
        sender: usize,
        bytes: Vec<u8>,
        air: u32,
        header: Option<mesh_node::Header>,
        sender_num: mesh_node::NodeNum,
    },
    Rx {
        node: usize,
        bytes: Vec<u8>,
        snr: mesh_node::Snr,
    },
}

pub struct HeapEvent {
    pub at: Instant,
    seq: u64,
    pub kind: Kind,
}

impl PartialEq for HeapEvent {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.seq == other.seq
    }
}

impl Eq for HeapEvent {}

impl PartialOrd for HeapEvent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapEvent {
    fn cmp(&self, other: &Self) -> Ordering {
        other.at.cmp(&self.at).then(other.seq.cmp(&self.seq))
    }
}

pub struct EventClock {
    heap: BinaryHeap<HeapEvent>,
    seq: u64,
}

impl EventClock {
    pub fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            seq: 0,
        }
    }

    pub fn push(&mut self, at: Instant, kind: Kind) {
        self.seq = self.seq.saturating_add(1);
        self.heap.push(HeapEvent {
            at,
            seq: self.seq,
            kind,
        });
    }

    pub fn pop(&mut self) -> Option<HeapEvent> {
        self.heap.pop()
    }
}

impl Default for EventClock {
    fn default() -> Self {
        Self::new()
    }
}
