// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::Frame;

use crate::{Instant, Priority, Snr, TX_QUEUE};

#[derive(Clone, Copy)]
pub(crate) struct TxSlot {
    pub(crate) frame: Frame,
    pub(crate) from: u32,
    pub(crate) id: u32,
    pub(crate) hop_limit: u8,
    pub(crate) priority: Priority,
    pub(crate) cancel_after: u8,
    pub(crate) heard: u8,
    pub(crate) is_relay: bool,
    pub(crate) never_cancel: bool,
    pub(crate) snr: Snr,
    pub(crate) seq: u16,
    pub(crate) on_air: bool,
    pub(crate) tx_after: Instant,
}

pub(crate) struct TxQueue {
    slots: [Option<TxSlot>; TX_QUEUE],
    next_seq: u16,
}

impl TxQueue {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [None; TX_QUEUE],
            next_seq: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    pub(crate) fn contains(&self, from: u32, id: u32) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|s| s.from == from && s.id == id)
    }

    pub(crate) fn on_air(&self) -> bool {
        self.slots.iter().flatten().any(|s| s.on_air)
    }

    pub(crate) fn push(&mut self, mut slot: TxSlot) -> Result<(), ()> {
        let dest = self.slots.iter_mut().find(|s| s.is_none()).ok_or(())?;
        slot.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        *dest = Some(slot);
        Ok(())
    }

    pub(crate) fn best_waiting(&self) -> Option<&TxSlot> {
        self.best_waiting_index()
            .and_then(|i| self.slots.get(i).and_then(|s| s.as_ref()))
    }

    pub(crate) fn take_due(&mut self, now: Instant) -> Option<&Frame> {
        if self.on_air() {
            return None;
        }
        let idx = self.best_waiting_index()?;
        let slot = self.slots.get_mut(idx).and_then(|s| s.as_mut())?;
        if now < slot.tx_after {
            return None;
        }
        slot.on_air = true;
        Some(&slot.frame)
    }

    pub(crate) fn finish_on_air(&mut self) -> Option<TxSlot> {
        let idx = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|slot| slot.on_air))?;
        self.slots.get_mut(idx).and_then(Option::take)
    }

    pub(crate) fn release_on_air(&mut self) -> Option<&mut TxSlot> {
        let idx = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|slot| slot.on_air))?;
        let slot = self.slots.get_mut(idx).and_then(|s| s.as_mut())?;
        slot.on_air = false;
        Some(slot)
    }

    pub(crate) fn best_waiting_mut(&mut self) -> Option<&mut TxSlot> {
        let idx = self.best_waiting_index()?;
        self.slots.get_mut(idx).and_then(|s| s.as_mut())
    }

    pub(crate) fn note_dupe(&mut self, from: u32, id: u32) -> bool {
        let mut remove = None;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let Some(s) = slot else {
                continue;
            };
            if s.from != from || s.id != id {
                continue;
            }
            if s.on_air || s.never_cancel {
                continue;
            }
            s.heard = s.heard.saturating_add(1);
            if s.heard >= s.cancel_after {
                remove = Some(i);
            }
        }
        if let Some(i) = remove
            && let Some(slot) = self.slots.get_mut(i)
        {
            *slot = None;
            return true;
        }
        false
    }

    pub(crate) fn replace_if_higher_hops(
        &mut self,
        from: u32,
        id: u32,
        frame: Frame,
        hop: u8,
    ) -> bool {
        for slot in self.slots.iter_mut() {
            let Some(s) = slot else {
                continue;
            };
            if s.from != from || s.id != id || s.on_air {
                continue;
            }
            if hop > s.hop_limit {
                s.frame = frame;
                s.hop_limit = hop;
                return true;
            }
        }
        false
    }

    fn best_waiting_index(&self) -> Option<usize> {
        let mut best: Option<(usize, Priority, bool, u16)> = None;
        for (i, slot) in self.slots.iter().enumerate() {
            let Some(s) = slot else {
                continue;
            };
            if s.on_air {
                continue;
            }
            let better = match best {
                None => true,
                Some((_, pri, relay, seq)) => {
                    s.priority > pri
                        || (s.priority == pri && s.is_relay && !relay)
                        || (s.priority == pri && s.is_relay == relay && s.seq < seq)
                }
            };
            if better {
                best = Some((i, s.priority, s.is_relay, s.seq));
            }
        }
        best.map(|(i, _, _, _)| i)
    }
}
