// SPDX-License-Identifier: MIT OR Apache-2.0
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use mesh_node::Instant;

pub(crate) enum Kind {
    Wake(usize),
    TxDone {
        sender: usize,
        bytes: Vec<u8>,
    },
    Rx {
        node: usize,
        bytes: Vec<u8>,
        snr: mesh_node::Snr,
    },
}

/// Total order is `(at, seq)` only. Kind and node are not in `Ord`; same-ms events follow push order.
pub(crate) struct HeapEvent {
    pub at: Instant,
    pub seq: u64,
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

pub(crate) struct EventClock {
    heap: BinaryHeap<HeapEvent>,
    seq: u64,
}

impl EventClock {
    pub(crate) fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            seq: 0,
        }
    }

    pub(crate) fn push(&mut self, at: Instant, kind: Kind) {
        self.seq = self.seq.saturating_add(1);
        self.heap.push(HeapEvent {
            at,
            seq: self.seq,
            kind,
        });
    }

    pub(crate) fn pop(&mut self) -> Option<HeapEvent> {
        self.heap.pop()
    }
}

impl Default for EventClock {
    fn default() -> Self {
        Self::new()
    }
}
