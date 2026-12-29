// SPDX-License-Identifier: MIT OR Apache-2.0
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use mesh_node::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Churn {
    Offline(usize),
    Online(usize),
    LinkDirected {
        src: usize,
        dst: usize,
        snr: mesh_node::Snr,
        loss_percent: u8,
        delay_ms: u64,
    },
    UnlinkDirected {
        src: usize,
        dst: usize,
    },
    Link {
        a: usize,
        b: usize,
        snr: mesh_node::Snr,
        loss_percent: u8,
        delay_ms: u64,
    },
    Unlink {
        a: usize,
        b: usize,
    },
}

pub enum Kind {
    Wake(usize),
    TxDone {
        sender: usize,
        bytes: Vec<u8>,
    },
    Rx {
        node: usize,
        from: usize,
        bytes: Vec<u8>,
        snr: mesh_node::Snr,
    },
    Churn(Churn),
}

/// Total order is `(at, seq)` only. Kind and node are not in `Ord`; same-ms events follow push order.
pub struct HeapEvent {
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
