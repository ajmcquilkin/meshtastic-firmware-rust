// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::NodeNum;

use mesh_modules::NodeTable;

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

pub struct RamNodeStore<const N: usize> {
    table: NodeTable<NodeRecord, N>,
    fallback: NodeRecord,
}

impl<const N: usize> RamNodeStore<N> {
    pub const fn new() -> Self {
        Self {
            table: NodeTable::new(),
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
        self.table.values()
    }

    fn record_mut(&mut self, num: NodeNum) -> &mut NodeRecord {
        if self.table.get_or_insert(num, NodeRecord { num }).is_none() {
            return &mut self.fallback;
        }
        match self.table.get_mut(num) {
            Some(rec) => rec,
            None => &mut self.fallback,
        }
    }

    fn get(&self, num: NodeNum) -> Option<&NodeRecord> {
        self.table.get(num)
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
        assert_eq!(
            [
                store.get(a).map(|r| r.num),
                store.get(b).map(|r| r.num),
                store.get(c).map(|r| r.num)
            ],
            [None, Some(b), Some(c)]
        );
        assert_eq!(store.records().count(), 2);
    }
}
