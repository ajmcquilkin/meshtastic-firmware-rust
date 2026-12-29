// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::NodeNum;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeRecord {
    pub num: NodeNum,
}

pub trait NodeStore {
    fn records(&self) -> impl Iterator<Item = &NodeRecord>;
    /// Returns the record for `num`, inserting an empty one if needed.
    fn record_mut(&mut self, num: NodeNum) -> &mut NodeRecord;
    fn get(&self, num: NodeNum) -> Option<&NodeRecord>;
}

/// Fixed-capacity RAM node table. Full inserts overwrite slot 0.
pub struct RamNodeStore<const N: usize> {
    slots: [Option<NodeRecord>; N],
    fallback: NodeRecord,
}

impl<const N: usize> RamNodeStore<N> {
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            fallback: NodeRecord { num: NodeNum::ONE },
        }
    }
}

impl<const N: usize> Default for RamNodeStore<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> NodeStore for RamNodeStore<N> {
    fn records(&self) -> impl Iterator<Item = &NodeRecord> {
        self.slots.iter().filter_map(Option::as_ref)
    }

    fn record_mut(&mut self, num: NodeNum) -> &mut NodeRecord {
        let mut found = None;
        let mut empty = None;
        for (i, slot) in self.slots.iter().enumerate() {
            match slot {
                Some(rec) if rec.num == num => {
                    found = Some(i);
                    break;
                }
                None if empty.is_none() => empty = Some(i),
                _ => {}
            }
        }
        let idx = found.or(empty).unwrap_or(0);
        if found.is_none()
            && let Some(slot) = self.slots.get_mut(idx)
        {
            *slot = Some(NodeRecord { num });
        }
        match self.slots.get_mut(idx) {
            Some(Some(rec)) => rec,
            _ => &mut self.fallback,
        }
    }

    fn get(&self, num: NodeNum) -> Option<&NodeRecord> {
        self.slots
            .iter()
            .filter_map(Option::as_ref)
            .find(|r| r.num == num)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slot {
        rec: NodeRecord,
    }

    impl NodeStore for Slot {
        fn records(&self) -> impl Iterator<Item = &NodeRecord> {
            core::iter::once(&self.rec)
        }

        fn record_mut(&mut self, num: NodeNum) -> &mut NodeRecord {
            self.rec.num = num;
            &mut self.rec
        }

        fn get(&self, num: NodeNum) -> Option<&NodeRecord> {
            if self.rec.num == num {
                Some(&self.rec)
            } else {
                None
            }
        }
    }

    #[test]
    fn record_mut_inserts_and_get_finds_it() {
        let num = NodeNum::new(7).expect("node");
        let other = NodeNum::new(8).expect("node");
        let mut store = Slot {
            rec: NodeRecord { num },
        };
        assert_eq!(store.get(num).map(|r| r.num), Some(num));
        assert_eq!(store.get(other), None);
        let rec = store.record_mut(other);
        rec.num = other;
        assert_eq!(store.get(other).map(|r| r.num), Some(other));
        assert_eq!(store.records().count(), 1);
    }

    #[test]
    fn ram_store_inserts_and_evicts_when_full() {
        let a = NodeNum::new(2).expect("a");
        let b = NodeNum::new(3).expect("b");
        let c = NodeNum::new(4).expect("c");
        let mut store = RamNodeStore::<2>::new();
        store.record_mut(a).num = a;
        store.record_mut(b).num = b;
        assert_eq!(store.get(a).map(|r| r.num), Some(a));
        store.record_mut(c).num = c;
        assert_eq!(store.get(c).map(|r| r.num), Some(c));
        assert_eq!(store.records().count(), 2);
    }
}
