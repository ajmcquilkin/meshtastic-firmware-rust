// SPDX-License-Identifier: MIT OR Apache-2.0
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rec {
    pub(crate) from: u32,
    pub(crate) id: u32,
    pub(crate) hop: u8,
    pub(crate) next_hop: u8,
}

pub(crate) struct History<const N: usize> {
    recs: [Rec; N],
    head: usize,
}

impl<const N: usize> History<N> {
    pub(crate) const fn new() -> Self {
        Self {
            recs: [Rec {
                from: 0,
                id: 0,
                hop: 0,
                next_hop: 0,
            }; N],
            head: 0,
        }
    }

    pub(crate) fn find(&self, from: u32, id: u32) -> Option<Rec> {
        self.recs
            .iter()
            .copied()
            .find(|r| r.from == from && r.id == id)
    }

    pub(crate) fn record(&mut self, from: u32, id: u32, hop: u8, next_hop: u8) {
        if let Some(existing) = self.recs.iter_mut().find(|r| r.from == from && r.id == id) {
            if hop > existing.hop {
                existing.hop = hop;
            }
            return;
        }
        if let Some(slot) = self.recs.get_mut(self.head) {
            *slot = Rec {
                from,
                id,
                hop,
                next_hop,
            };
        }
        self.head = match self.head.checked_add(1) {
            Some(h) if h < N => h,
            _ => 0,
        };
    }
}
