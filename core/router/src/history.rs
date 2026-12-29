// SPDX-License-Identifier: MIT OR Apache-2.0
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rec {
    pub from: u32,
    pub id: u32,
    pub hop: u8,
}

pub struct History<const N: usize> {
    recs: [Rec; N],
    head: usize,
}

impl<const N: usize> History<N> {
    pub const fn new() -> Self {
        Self {
            recs: [Rec {
                from: 0,
                id: 0,
                hop: 0,
            }; N],
            head: 0,
        }
    }

    pub fn find(&self, from: u32, id: u32) -> Option<Rec> {
        self.recs
            .iter()
            .copied()
            .find(|r| r.from == from && r.id == id)
    }

    pub fn record(&mut self, from: u32, id: u32, hop: u8) {
        if let Some(existing) = self.recs.iter_mut().find(|r| r.from == from && r.id == id) {
            if hop > existing.hop {
                existing.hop = hop;
            }
            return;
        }
        if let Some(slot) = self.recs.get_mut(self.head) {
            *slot = Rec { from, id, hop };
        }
        self.head = match self.head.checked_add(1) {
            Some(h) if h < N => h,
            _ => 0,
        };
    }
}

pub struct OpaqueSeen {
    recs: [(u32, u32); crate::OPAQUE_SEEN],
    head: usize,
}

impl OpaqueSeen {
    pub const fn new() -> Self {
        Self {
            recs: [(0, 0); crate::OPAQUE_SEEN],
            head: 0,
        }
    }

    pub fn contains(&self, from: u32, id: u32) -> bool {
        self.recs.iter().any(|&(f, i)| f == from && i == id)
    }

    pub fn record(&mut self, from: u32, id: u32) {
        if self.contains(from, id) {
            return;
        }
        if let Some(slot) = self.recs.get_mut(self.head) {
            *slot = (from, id);
        }
        self.head = match self.head.checked_add(1) {
            Some(h) if h < crate::OPAQUE_SEEN => h,
            _ => 0,
        };
    }
}
