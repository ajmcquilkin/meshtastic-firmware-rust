// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::config::FirehoseMode;

pub const OFFLINE_CAP: usize = 32;
pub const HEARD_PAYLOAD_MAX: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addressing {
    ToUs,
    Broadcast,
    Overheard,
    Opaque,
}

impl Addressing {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::ToUs => 0,
            Self::Broadcast => 1,
            Self::Overheard => 2,
            Self::Opaque => 3,
        }
    }

    pub const fn from_u8(n: u8) -> Option<Self> {
        match n {
            0 => Some(Self::ToUs),
            1 => Some(Self::Broadcast),
            2 => Some(Self::Overheard),
            3 => Some(Self::Opaque),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxMeta {
    pub duplicate: bool,
    pub relayed_by_us: bool,
    pub rssi_dbm: i16,
    pub snr_quarter_db: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeardIds {
    pub from: u32,
    pub to: u32,
    pub id: u32,
    pub channel: u8,
    pub hop_limit: u8,
    pub hop_start: u8,
    pub want_ack: bool,
    pub via_mqtt: bool,
    pub next_hop: u8,
    pub relay_node: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeardSlot {
    pub addressing: Addressing,
    pub meta: RxMeta,
    pub decrypted: bool,
    pub from: u32,
    pub to: u32,
    pub id: u32,
    pub channel: u8,
    pub hop_limit: u8,
    pub hop_start: u8,
    pub want_ack: bool,
    pub via_mqtt: bool,
    pub next_hop: u8,
    pub relay_node: u8,
    payload: [u8; HEARD_PAYLOAD_MAX],
    payload_len: u8,
}

impl HeardSlot {
    pub const EMPTY: Self = Self {
        addressing: Addressing::ToUs,
        meta: RxMeta {
            duplicate: false,
            relayed_by_us: false,
            rssi_dbm: 0,
            snr_quarter_db: 0,
        },
        decrypted: false,
        from: 0,
        to: 0,
        id: 0,
        channel: 0,
        hop_limit: 0,
        hop_start: 0,
        want_ack: false,
        via_mqtt: false,
        next_hop: 0,
        relay_node: 0,
        payload: [0; HEARD_PAYLOAD_MAX],
        payload_len: 0,
    };

    pub fn new(
        addressing: Addressing,
        meta: RxMeta,
        decrypted: bool,
        ids: HeardIds,
        payload: &[u8],
    ) -> Option<Self> {
        if payload.len() > HEARD_PAYLOAD_MAX {
            return None;
        }
        let mut buf = [0u8; HEARD_PAYLOAD_MAX];
        let n = payload.len();
        let dst = buf.get_mut(..n)?;
        dst.copy_from_slice(payload);
        Some(Self {
            addressing,
            meta,
            decrypted,
            from: ids.from,
            to: ids.to,
            id: ids.id,
            channel: ids.channel,
            hop_limit: ids.hop_limit,
            hop_start: ids.hop_start,
            want_ack: ids.want_ack,
            via_mqtt: ids.via_mqtt,
            next_hop: ids.next_hop,
            relay_node: ids.relay_node,
            payload: buf,
            payload_len: u8::try_from(n).ok()?,
        })
    }

    pub fn payload(&self) -> &[u8] {
        self.payload
            .get(..usize::from(self.payload_len))
            .unwrap_or(&[])
    }

    pub fn stock(&self) -> bool {
        !self.meta.duplicate && matches!(self.addressing, Addressing::ToUs | Addressing::Broadcast)
    }

    pub fn firehose(&self, mode: FirehoseMode) -> bool {
        mode == FirehoseMode::ALL
            || matches!(self.addressing, Addressing::ToUs | Addressing::Broadcast)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct OfflineFifo {
    slots: [HeardSlot; OFFLINE_CAP],
    head: u8,
    len: u8,
    drops: u32,
}

impl Default for OfflineFifo {
    fn default() -> Self {
        Self::new()
    }
}

impl OfflineFifo {
    pub const fn new() -> Self {
        Self {
            slots: [HeardSlot::EMPTY; OFFLINE_CAP],
            head: 0,
            len: 0,
            drops: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn drops(&self) -> u32 {
        self.drops
    }

    pub fn push(&mut self, slot: HeardSlot) {
        if usize::from(self.len) == OFFLINE_CAP {
            let _ = self.pop();
            self.drops = self.drops.saturating_add(1);
        }
        let idx = (usize::from(self.head) + usize::from(self.len)) % OFFLINE_CAP;
        if let Some(dst) = self.slots.get_mut(idx) {
            *dst = slot;
            self.len = self.len.saturating_add(1);
        }
    }

    pub fn pop(&mut self) -> Option<HeardSlot> {
        if self.len == 0 {
            return None;
        }
        let idx = usize::from(self.head);
        let slot = self.slots.get(idx).copied()?;
        self.head = {
            let next = usize::from(self.head).saturating_add(1) % OFFLINE_CAP;
            u8::try_from(next).unwrap_or(0)
        };
        self.len = self.len.saturating_sub(1);
        Some(slot)
    }

    pub fn take_next(
        &mut self,
        mode: FirehoseMode,
        meshrs: bool,
    ) -> Option<(HeardSlot, bool, bool)> {
        let mut i = 0usize;
        while i < usize::from(self.len) {
            let idx = (usize::from(self.head) + i) % OFFLINE_CAP;
            let slot = self.slots.get(idx).copied()?;
            let stock = slot.stock();
            let firehose = slot.firehose(mode);
            if stock || (meshrs && firehose) {
                self.remove_at(i)?;
                return Some((slot, stock, firehose));
            }
            if meshrs {
                self.remove_at(i)?;
                continue;
            }
            i = i.saturating_add(1);
        }
        None
    }

    fn remove_at(&mut self, logical: usize) -> Option<()> {
        let len = usize::from(self.len);
        if logical >= len {
            return None;
        }
        let mut i = logical;
        while i.saturating_add(1) < len {
            let src = (usize::from(self.head) + i.saturating_add(1)) % OFFLINE_CAP;
            let dst = (usize::from(self.head) + i) % OFFLINE_CAP;
            let val = self.slots.get(src).copied()?;
            if let Some(slot) = self.slots.get_mut(dst) {
                *slot = val;
            }
            i = i.saturating_add(1);
        }
        self.len = self.len.saturating_sub(1);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: u32) -> HeardSlot {
        HeardSlot::new(
            Addressing::Broadcast,
            RxMeta {
                duplicate: false,
                relayed_by_us: false,
                rssi_dbm: -80,
                snr_quarter_db: 12,
            },
            true,
            HeardIds {
                from: 2,
                to: 0xffff_ffff,
                id,
                channel: 8,
                hop_limit: 3,
                hop_start: 3,
                want_ack: false,
                via_mqtt: false,
                next_hop: 0,
                relay_node: 0,
            },
            b"hi",
        )
        .unwrap()
    }

    #[test]
    fn fifo_drop_oldest_and_count() {
        let mut q = OfflineFifo::new();
        for i in 0..OFFLINE_CAP {
            q.push(sample(i as u32));
        }
        assert_eq!(q.len(), OFFLINE_CAP);
        assert_eq!(q.drops(), 0);
        q.push(sample(99));
        assert_eq!(q.len(), OFFLINE_CAP);
        assert_eq!(q.drops(), 1);
        let first = q.pop().unwrap();
        assert_eq!(first.id, 1);
        let mut last = first;
        while let Some(s) = q.pop() {
            last = s;
        }
        assert_eq!(last.id, 99);
        assert!(q.is_empty());
        assert_eq!(q.drops(), 1);
    }

    #[test]
    fn addressing_round_trips_all_variants() {
        struct Case {
            name: &'static str,
            n: u8,
            want: Option<Addressing>,
        }
        let cases = [
            Case {
                name: "to_us",
                n: 0,
                want: Some(Addressing::ToUs),
            },
            Case {
                name: "broadcast",
                n: 1,
                want: Some(Addressing::Broadcast),
            },
            Case {
                name: "overheard",
                n: 2,
                want: Some(Addressing::Overheard),
            },
            Case {
                name: "opaque",
                n: 3,
                want: Some(Addressing::Opaque),
            },
            Case {
                name: "unknown",
                n: 4,
                want: None,
            },
        ];
        for case in cases {
            assert_eq!(
                Addressing::from_u8(case.n),
                case.want,
                "case: {}",
                case.name
            );
            if let Some(addr) = case.want {
                assert_eq!(addr.as_u8(), case.n, "case: {}", case.name);
            }
        }
    }

    #[test]
    fn heard_slot_rejects_oversize_payload() {
        let ids = HeardIds {
            from: 2,
            to: 0xffff_ffff,
            id: 1,
            channel: 8,
            hop_limit: 3,
            hop_start: 3,
            want_ack: false,
            via_mqtt: false,
            next_hop: 0,
            relay_node: 0,
        };
        let meta = RxMeta {
            duplicate: false,
            relayed_by_us: false,
            rssi_dbm: -80,
            snr_quarter_db: 12,
        };
        let too_big = [0u8; HEARD_PAYLOAD_MAX + 1];
        assert_eq!(
            HeardSlot::new(Addressing::Broadcast, meta, true, ids, &too_big),
            None
        );
        let max = [0x5au8; HEARD_PAYLOAD_MAX];
        let slot = HeardSlot::new(Addressing::ToUs, meta, true, ids, &max).expect("max");
        assert_eq!(
            slot,
            HeardSlot::new(Addressing::ToUs, meta, true, ids, &max).expect("max")
        );
        assert_eq!(slot.payload(), max.as_slice());
        assert_eq!(slot.payload().len(), HEARD_PAYLOAD_MAX);
    }

    #[test]
    fn fifo_empty_pop_is_none() {
        let mut q = OfflineFifo::new();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert_eq!(q.drops(), 0);
        assert_eq!(q.pop(), None);
        assert_eq!(q.take_next(FirehoseMode::ALL, true), None);
    }

    #[test]
    fn take_next_drops_non_firehose_when_meshrs() {
        let mut q = OfflineFifo::new();
        let mut overheard = sample(1);
        overheard.addressing = Addressing::Overheard;
        q.push(overheard);
        assert_eq!(q.take_next(FirehoseMode::ADDRESSED, true), None);
        assert!(q.is_empty());
        assert_eq!(q.drops(), 0);
    }

    #[test]
    fn stock_and_firehose_filters() {
        struct Case {
            name: &'static str,
            addressing: Addressing,
            duplicate: bool,
            stock: bool,
            addressed: bool,
            all: bool,
        }
        let cases = [
            Case {
                name: "to_us",
                addressing: Addressing::ToUs,
                duplicate: false,
                stock: true,
                addressed: true,
                all: true,
            },
            Case {
                name: "broadcast",
                addressing: Addressing::Broadcast,
                duplicate: false,
                stock: true,
                addressed: true,
                all: true,
            },
            Case {
                name: "overheard",
                addressing: Addressing::Overheard,
                duplicate: false,
                stock: false,
                addressed: false,
                all: true,
            },
            Case {
                name: "opaque",
                addressing: Addressing::Opaque,
                duplicate: false,
                stock: false,
                addressed: false,
                all: true,
            },
            Case {
                name: "dupe_to_us",
                addressing: Addressing::ToUs,
                duplicate: true,
                stock: false,
                addressed: true,
                all: true,
            },
        ];
        for case in cases {
            let mut slot = sample(1);
            slot.addressing = case.addressing;
            slot.meta.duplicate = case.duplicate;
            assert_eq!(slot.stock(), case.stock, "case: {}", case.name);
            assert_eq!(
                slot.firehose(FirehoseMode::ADDRESSED),
                case.addressed,
                "case: {}",
                case.name
            );
            assert_eq!(
                slot.firehose(FirehoseMode::ALL),
                case.all,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn take_next_keeps_non_stock_until_hello() {
        let mut q = OfflineFifo::new();
        let mut overheard = sample(1);
        overheard.addressing = Addressing::Overheard;
        q.push(overheard);
        q.push(sample(2));
        let (stock, is_stock, _) = q.take_next(FirehoseMode::ADDRESSED, false).unwrap();
        assert!(is_stock);
        assert_eq!(stock.id, 2);
        assert_eq!(q.len(), 1);
        assert!(q.take_next(FirehoseMode::ADDRESSED, false).is_none());
        let (kept, _, firehose) = q.take_next(FirehoseMode::ALL, true).unwrap();
        assert_eq!(kept.id, 1);
        assert!(firehose);
        assert!(q.is_empty());
    }
}
