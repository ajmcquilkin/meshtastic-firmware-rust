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
}
