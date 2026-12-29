// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_router::Instant;
use mesh_wire::NodeNum;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot<V> {
    num: NodeNum,
    last_heard: Option<Instant>,
    value: V,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeTable<V, const N: usize> {
    slots: [Option<Slot<V>>; N],
}

impl<V: Copy, const N: usize> NodeTable<V, N> {
    pub const fn new() -> Self {
        Self { slots: [None; N] }
    }

    pub fn get(&self, num: NodeNum) -> Option<&V> {
        self.slots
            .iter()
            .filter_map(Option::as_ref)
            .find(|s| s.num == num)
            .map(|s| &s.value)
    }

    pub fn get_mut(&mut self, num: NodeNum) -> Option<&mut V> {
        self.slots
            .iter_mut()
            .filter_map(Option::as_mut)
            .find(|s| s.num == num)
            .map(|s| &mut s.value)
    }

    pub fn get_or_insert(&mut self, num: NodeNum, init: V) -> Option<&mut V> {
        self.slot_mut(num, init).map(|s| &mut s.value)
    }

    pub fn hear(&mut self, num: NodeNum, now: Instant, value: V) -> Option<&mut V> {
        let slot = self.slot_mut(num, value)?;
        slot.last_heard = Some(now);
        slot.value = value;
        Some(&mut slot.value)
    }

    pub fn last_heard(&self, num: NodeNum) -> Option<Instant> {
        self.slots
            .iter()
            .filter_map(Option::as_ref)
            .find(|s| s.num == num)
            .and_then(|s| s.last_heard)
    }

    pub fn expire(&mut self, now: Instant, max_age_ms: u64) {
        for slot in self.slots.iter_mut() {
            let stale = slot.as_ref().is_some_and(|s| {
                s.last_heard.is_some_and(|heard| {
                    now.as_millis().saturating_sub(heard.as_millis()) > max_age_ms
                })
            });
            if stale {
                *slot = None;
            }
        }
    }

    pub fn expire_where(&mut self, mut stale: impl FnMut(Instant, &V) -> bool) {
        for slot in self.slots.iter_mut() {
            let drop = slot
                .as_ref()
                .is_some_and(|s| s.last_heard.is_some_and(|heard| stale(heard, &s.value)));
            if drop {
                *slot = None;
            }
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref().map(|s| &s.value))
    }

    pub fn entries(&self) -> impl Iterator<Item = (NodeNum, Option<Instant>, &V)> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref().map(|s| (s.num, s.last_heard, &s.value)))
    }

    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn slot_mut(&mut self, num: NodeNum, init: V) -> Option<&mut Slot<V>> {
        let idx = self.slot_index(num)?;
        let occupied = self
            .slots
            .get(idx)
            .and_then(Option::as_ref)
            .is_some_and(|s| s.num == num);
        if !occupied && let Some(slot) = self.slots.get_mut(idx) {
            *slot = Some(Slot {
                num,
                last_heard: None,
                value: init,
            });
        }
        match self.slots.get_mut(idx) {
            Some(Some(slot)) => Some(slot),
            _ => None,
        }
    }

    fn slot_index(&self, num: NodeNum) -> Option<usize> {
        let mut found = None;
        let mut empty = None;
        let mut oldest = None;
        let mut oldest_key = u64::MAX;
        for (i, slot) in self.slots.iter().enumerate() {
            match slot {
                Some(s) if s.num == num => {
                    found = Some(i);
                    break;
                }
                None => {
                    if empty.is_none() {
                        empty = Some(i);
                    }
                }
                Some(s) => {
                    let key = match s.last_heard {
                        None => 0,
                        Some(t) => t.as_millis().saturating_add(1),
                    };
                    if oldest.is_none() || key < oldest_key {
                        oldest = Some(i);
                        oldest_key = key;
                    }
                }
            }
        }
        found.or(empty).or(oldest)
    }
}

impl<V: Copy, const N: usize> Default for NodeTable<V, N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Snap {
        num: u32,
        heard: Option<u64>,
        val: u8,
    }

    fn n(v: u32) -> NodeNum {
        NodeNum::new(v).expect("node")
    }

    fn snap<const N: usize>(t: &NodeTable<u8, N>) -> [Option<Snap>; N] {
        let mut out = [None; N];
        for (dst, src) in out.iter_mut().zip(t.slots.iter()) {
            *dst = src.map(|s| Snap {
                num: s.num.get(),
                heard: s.last_heard.map(Instant::as_millis),
                val: s.value,
            });
        }
        out
    }

    #[derive(Clone, Copy)]
    enum Op {
        Insert { num: u32, val: u8 },
        Hear { num: u32, val: u8, at: u64 },
        Expire { now: u64, max_age_ms: u64 },
    }

    #[test]
    fn node_table_ops() {
        struct Case {
            name: &'static str,
            ops: &'static [Op],
            want: [Option<Snap>; 2],
        }
        let a = Snap {
            num: 2,
            heard: None,
            val: 1,
        };
        let b = Snap {
            num: 3,
            heard: None,
            val: 2,
        };
        let cases = [
            Case {
                name: "insert_then_get",
                ops: &[Op::Insert { num: 2, val: 1 }],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: None,
                        val: 1,
                    }),
                    None,
                ],
            },
            Case {
                name: "second_fills_empty_slot",
                ops: &[Op::Insert { num: 2, val: 1 }, Op::Insert { num: 3, val: 2 }],
                want: [Some(a), Some(b)],
            },
            Case {
                name: "reinsert_keeps_value_and_slot",
                ops: &[Op::Insert { num: 2, val: 1 }, Op::Insert { num: 2, val: 9 }],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: None,
                        val: 1,
                    }),
                    None,
                ],
            },
            Case {
                name: "full_without_hear_evicts_slot_0",
                ops: &[
                    Op::Insert { num: 2, val: 1 },
                    Op::Insert { num: 3, val: 2 },
                    Op::Insert { num: 4, val: 3 },
                ],
                want: [
                    Some(Snap {
                        num: 4,
                        heard: None,
                        val: 3,
                    }),
                    Some(b),
                ],
            },
            Case {
                name: "hear_sets_last_heard_and_value",
                ops: &[Op::Hear {
                    num: 2,
                    val: 7,
                    at: 10,
                }],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: Some(10),
                        val: 7,
                    }),
                    None,
                ],
            },
            Case {
                name: "hear_updates_existing",
                ops: &[
                    Op::Hear {
                        num: 2,
                        val: 1,
                        at: 10,
                    },
                    Op::Hear {
                        num: 2,
                        val: 8,
                        at: 40,
                    },
                ],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: Some(40),
                        val: 8,
                    }),
                    None,
                ],
            },
            Case {
                name: "full_evicts_oldest_heard",
                ops: &[
                    Op::Hear {
                        num: 2,
                        val: 1,
                        at: 30,
                    },
                    Op::Hear {
                        num: 3,
                        val: 2,
                        at: 10,
                    },
                    Op::Hear {
                        num: 4,
                        val: 3,
                        at: 50,
                    },
                ],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: Some(30),
                        val: 1,
                    }),
                    Some(Snap {
                        num: 4,
                        heard: Some(50),
                        val: 3,
                    }),
                ],
            },
            Case {
                name: "unheard_evicts_before_heard",
                ops: &[
                    Op::Hear {
                        num: 2,
                        val: 1,
                        at: 5,
                    },
                    Op::Insert { num: 3, val: 2 },
                    Op::Insert { num: 4, val: 3 },
                ],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: Some(5),
                        val: 1,
                    }),
                    Some(Snap {
                        num: 4,
                        heard: None,
                        val: 3,
                    }),
                ],
            },
            Case {
                name: "expire_drops_older_than_max_age",
                ops: &[
                    Op::Hear {
                        num: 2,
                        val: 1,
                        at: 0,
                    },
                    Op::Hear {
                        num: 3,
                        val: 2,
                        at: 100,
                    },
                    Op::Expire {
                        now: 100,
                        max_age_ms: 50,
                    },
                ],
                want: [
                    None,
                    Some(Snap {
                        num: 3,
                        heard: Some(100),
                        val: 2,
                    }),
                ],
            },
            Case {
                name: "expire_keeps_exact_max_age",
                ops: &[
                    Op::Hear {
                        num: 2,
                        val: 1,
                        at: 50,
                    },
                    Op::Expire {
                        now: 100,
                        max_age_ms: 50,
                    },
                ],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: Some(50),
                        val: 1,
                    }),
                    None,
                ],
            },
            Case {
                name: "expire_keeps_never_heard",
                ops: &[
                    Op::Insert { num: 2, val: 1 },
                    Op::Expire {
                        now: 1_000,
                        max_age_ms: 1,
                    },
                ],
                want: [
                    Some(Snap {
                        num: 2,
                        heard: None,
                        val: 1,
                    }),
                    None,
                ],
            },
        ];
        for case in cases {
            let mut t = NodeTable::<u8, 2>::new();
            for op in case.ops {
                match *op {
                    Op::Insert { num, val } => {
                        let _ = t.get_or_insert(n(num), val);
                    }
                    Op::Hear { num, val, at } => {
                        let _ = t.hear(n(num), Instant::from_millis(at), val);
                    }
                    Op::Expire { now, max_age_ms } => {
                        t.expire(Instant::from_millis(now), max_age_ms);
                    }
                }
            }
            assert_eq!(snap(&t), case.want, "{}", case.name);
        }
    }

    #[test]
    fn get_missing_and_len() {
        let mut t = NodeTable::<u8, 2>::new();
        assert_eq!(t.get(n(2)), None);
        assert_eq!(t.last_heard(n(2)), None);
        assert_eq!(t.len(), 0);
        assert!(t.is_empty());
        assert_eq!(t.get_or_insert(n(2), 5), Some(&mut 5));
        assert_eq!(t.get(n(2)), Some(&5));
        assert_eq!(t.last_heard(n(2)), None);
        assert_eq!(t.len(), 1);
        assert!(!t.is_empty());
        assert_eq!(
            snap(&t),
            [
                Some(Snap {
                    num: 2,
                    heard: None,
                    val: 5,
                }),
                None,
            ]
        );
        let _ = t.hear(n(2), Instant::from_millis(9), 6);
        assert_eq!(t.last_heard(n(2)), Some(Instant::from_millis(9)));
        assert_eq!(t.get(n(2)), Some(&6));
        assert_eq!(NodeTable::<u8, 2>::default().len(), 0);
        assert!(NodeTable::<u8, 2>::default().is_empty());
    }
}
