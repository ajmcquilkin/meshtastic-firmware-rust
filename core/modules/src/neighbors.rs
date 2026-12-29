// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_router::{Instant, Snr};
use mesh_wire::{Hops, NodeNum, RelayByte};

use crate::table::NodeTable;

/// Stock 2.7.26 `NeighborInfoModule.h:3` `MAX_NUM_NEIGHBORS`.
pub const MAX_NEIGHBORS: usize = 10;

/// Stock 2.7.26 `Default.h:29` `default_neighbor_info_broadcast_secs` (`6 * 60 * 60`).
pub const NEIGHBOR_INTERVAL_SECS: u32 = 21_600;

/// Stock 2.7.26 `NeighborInfoModule.cpp:95` `now - last_rx_time > interval * 2`.
pub const NEIGHBOR_MAX_AGE_MS: u64 = (NEIGHBOR_INTERVAL_SECS as u64).saturating_mul(2_000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Neighbor {
    pub snr: Snr,
    pub interval_secs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeighborEntry {
    pub num: NodeNum,
    pub last_heard: Instant,
    pub snr: Snr,
    pub interval_secs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeighborHear {
    pub from: NodeNum,
    pub us: NodeNum,
    pub hop_start: Hops,
    pub hop_limit: Hops,
    pub relay_node: Option<RelayByte>,
    pub via_mqtt: bool,
    pub has_bitfield: bool,
    pub snr: Snr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Neighbors<const N: usize = MAX_NEIGHBORS> {
    table: NodeTable<Neighbor, N>,
}

impl<const N: usize> Neighbors<N> {
    pub const fn new() -> Self {
        Self {
            table: NodeTable::new(),
        }
    }

    pub fn hear(&mut self, now: Instant, pkt: NeighborHear) -> Option<NeighborEntry> {
        let num = neighbor_num(pkt, |relay| self.unique_relay(relay))?;
        if num == pkt.us {
            return None;
        }
        let interval_secs = self.table.get(num).map(|n| n.interval_secs).unwrap_or(0);
        self.upsert(now, num, pkt.snr, interval_secs)
    }

    pub fn hear_info(
        &mut self,
        now: Instant,
        original: NodeNum,
        last_sent_by: Option<NodeNum>,
        us: NodeNum,
        snr: Snr,
        interval_secs: u32,
    ) -> Option<NeighborEntry> {
        let num = last_sent_by.unwrap_or(us);
        if num == us {
            return None;
        }
        let stored = self.table.get(num).map(|n| n.interval_secs).unwrap_or(0);
        let interval_secs = if original == num && interval_secs != 0 {
            interval_secs
        } else {
            stored
        };
        self.upsert(now, num, snr, interval_secs)
    }

    pub fn expire(&mut self, now: Instant) {
        self.table.expire_where(|heard, value| {
            now.as_millis().saturating_sub(heard.as_millis()) > max_age_ms(value.interval_secs)
        });
    }

    pub fn get(&self, num: NodeNum) -> Option<NeighborEntry> {
        let value = self.table.get(num)?;
        Some(NeighborEntry {
            num,
            last_heard: self.table.last_heard(num)?,
            snr: value.snr,
            interval_secs: value.interval_secs,
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = NeighborEntry> {
        self.table.entries().filter_map(|(num, heard, value)| {
            heard.map(|last_heard| NeighborEntry {
                num,
                last_heard,
                snr: value.snr,
                interval_secs: value.interval_secs,
            })
        })
    }

    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    fn upsert(
        &mut self,
        now: Instant,
        num: NodeNum,
        snr: Snr,
        interval_secs: u32,
    ) -> Option<NeighborEntry> {
        let _ = self.table.hear(num, now, Neighbor { snr, interval_secs });
        Some(NeighborEntry {
            num,
            last_heard: now,
            snr,
            interval_secs,
        })
    }

    fn unique_relay(&self, relay: RelayByte) -> Option<NodeNum> {
        let mut found = None;
        for (num, _, _) in self.table.entries() {
            if num.relay_byte() != relay {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(num);
        }
        found
    }
}

impl<const N: usize> Default for Neighbors<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub const fn max_age_ms(interval_secs: u32) -> u64 {
    let secs = if interval_secs == 0 {
        NEIGHBOR_INTERVAL_SECS
    } else {
        interval_secs
    };
    (secs as u64).saturating_mul(2_000)
}

fn hops_away(hop_start: Hops, hop_limit: Hops, has_bitfield: bool) -> Option<u8> {
    let start = hop_start.as_u8();
    let limit = hop_limit.as_u8();
    if start == 0 && !has_bitfield {
        return None;
    }
    start.checked_sub(limit)
}

fn neighbor_num(
    pkt: NeighborHear,
    unique_relay: impl Fn(RelayByte) -> Option<NodeNum>,
) -> Option<NodeNum> {
    // Stock 2.7.26 `NeighborInfoModule.h:68` `wantPacket`: skip MQTT.
    if pkt.via_mqtt {
        return None;
    }
    // Stock 2.7.26 `NodeDB.cpp:1675` `getHopsAway`; `NeighborInfoModule.cpp:173`.
    match hops_away(pkt.hop_start, pkt.hop_limit, pkt.has_bitfield)? {
        0 => Some(pkt.from),
        _ => unique_relay(pkt.relay_node?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Snap {
        num: u32,
        heard: u64,
        snr: i8,
    }

    fn n(v: u32) -> NodeNum {
        NodeNum::new(v).expect("node")
    }

    fn hops(v: u8) -> Hops {
        Hops::new(v).expect("hops")
    }

    #[derive(Clone, Copy)]
    enum Op {
        Hear { from: u32, at: u64, snr: i8 },
        Expire { now: u64 },
    }

    fn packed<const N: usize>(t: &Neighbors<N>) -> [Option<Snap>; N] {
        let mut out = [None; N];
        for (dst, e) in out.iter_mut().zip(t.entries()) {
            *dst = Some(Snap {
                num: e.num.get(),
                heard: e.last_heard.as_millis(),
                snr: e.snr.quarter_db(),
            });
        }
        out
    }

    fn direct(from: u32, snr: i8) -> NeighborHear {
        NeighborHear {
            from: n(from),
            us: n(2),
            hop_start: hops(3),
            hop_limit: hops(3),
            relay_node: Some(n(from).relay_byte()),
            via_mqtt: false,
            has_bitfield: true,
            snr: Snr::from_quarter_db(snr),
        }
    }

    fn multi(from: u32, relay: u32, snr: i8) -> NeighborHear {
        NeighborHear {
            from: n(from),
            us: n(2),
            hop_start: hops(3),
            hop_limit: hops(2),
            relay_node: Some(n(relay).relay_byte()),
            via_mqtt: false,
            has_bitfield: true,
            snr: Snr::from_quarter_db(snr),
        }
    }

    fn entry(num: u32, heard: u64, snr: i8) -> NeighborEntry {
        NeighborEntry {
            num: n(num),
            last_heard: Instant::from_millis(heard),
            snr: Snr::from_quarter_db(snr),
            interval_secs: 0,
        }
    }

    fn snap(num: u32, heard: u64, snr: i8) -> Snap {
        Snap { num, heard, snr }
    }

    #[test]
    fn hear_filters_and_updates() {
        struct Case {
            name: &'static str,
            prior: &'static [(u32, u64, i8)],
            pkt: NeighborHear,
            at: u64,
            want: Option<NeighborEntry>,
            table: [Option<Snap>; 3],
        }
        let mut mqtt = direct(9, 4);
        mqtt.via_mqtt = true;
        let mut self_pkt = direct(2, 4);
        self_pkt.from = n(2);
        let mut legacy = direct(9, 4);
        legacy.hop_start = Hops::ZERO;
        legacy.hop_limit = Hops::ZERO;
        legacy.has_bitfield = false;
        let mut hop0 = direct(9, 4);
        hop0.hop_start = Hops::ZERO;
        hop0.hop_limit = Hops::ZERO;
        hop0.relay_node = None;
        let mut inverted = direct(9, 4);
        inverted.hop_start = hops(1);
        inverted.hop_limit = hops(3);
        let cases = [
            Case {
                name: "direct_records_from",
                prior: &[],
                pkt: direct(9, 8),
                at: 10,
                want: Some(entry(9, 10, 8)),
                table: [Some(snap(9, 10, 8)), None, None],
            },
            Case {
                name: "multi_hop_skips_originator",
                prior: &[],
                pkt: multi(9, 11, 8),
                at: 10,
                want: None,
                table: [None, None, None],
            },
            Case {
                name: "relay_node_updates_existing",
                prior: &[(11, 1, 4)],
                pkt: multi(9, 11, 12),
                at: 20,
                want: Some(entry(11, 20, 12)),
                table: [Some(snap(11, 20, 12)), None, None],
            },
            Case {
                name: "ambiguous_relay_byte_skips",
                prior: &[(0x10A, 1, 4), (0x20A, 2, 4)],
                pkt: multi(9, 0x10A, 12),
                at: 20,
                want: None,
                table: [Some(snap(0x10A, 1, 4)), Some(snap(0x20A, 2, 4)), None],
            },
            Case {
                name: "snr_and_last_heard_update",
                prior: &[(9, 1, 4)],
                pkt: direct(9, 16),
                at: 40,
                want: Some(entry(9, 40, 16)),
                table: [Some(snap(9, 40, 16)), None, None],
            },
            Case {
                name: "mqtt_skipped",
                prior: &[],
                pkt: mqtt,
                at: 10,
                want: None,
                table: [None, None, None],
            },
            Case {
                name: "self_skipped",
                prior: &[],
                pkt: self_pkt,
                at: 10,
                want: None,
                table: [None, None, None],
            },
            Case {
                name: "legacy_hop_start_zero_skipped",
                prior: &[],
                pkt: legacy,
                at: 10,
                want: None,
                table: [None, None, None],
            },
            Case {
                name: "hop_start_zero_with_bitfield_is_direct",
                prior: &[],
                pkt: hop0,
                at: 10,
                want: Some(entry(9, 10, 4)),
                table: [Some(snap(9, 10, 4)), None, None],
            },
            Case {
                name: "hop_start_below_limit_skipped",
                prior: &[],
                pkt: inverted,
                at: 10,
                want: None,
                table: [None, None, None],
            },
        ];
        for case in cases {
            let mut t = Neighbors::<3>::new();
            for (num, at, snr) in case.prior {
                assert_eq!(
                    t.hear(Instant::from_millis(*at), direct(*num, *snr)),
                    Some(entry(*num, *at, *snr)),
                    "prior {}",
                    case.name
                );
            }
            assert_eq!(
                t.hear(Instant::from_millis(case.at), case.pkt),
                case.want,
                "{}",
                case.name
            );
            assert_eq!(packed(&t), case.table, "{}", case.name);
            if let Some(want) = case.want {
                assert_eq!(t.get(want.num), Some(want), "get {}", case.name);
            }
        }
    }

    #[test]
    fn expire_and_evict() {
        struct Case {
            name: &'static str,
            ops: &'static [Op],
            want: [Option<Snap>; 2],
        }
        let cases = [
            Case {
                name: "expire_keeps_exact_max_age",
                ops: &[
                    Op::Hear {
                        from: 9,
                        at: 0,
                        snr: 4,
                    },
                    Op::Expire {
                        now: NEIGHBOR_MAX_AGE_MS,
                    },
                ],
                want: [Some(snap(9, 0, 4)), None],
            },
            Case {
                name: "expire_drops_older_than_max_age",
                ops: &[
                    Op::Hear {
                        from: 9,
                        at: 0,
                        snr: 4,
                    },
                    Op::Hear {
                        from: 11,
                        at: 1,
                        snr: 8,
                    },
                    Op::Expire {
                        now: NEIGHBOR_MAX_AGE_MS + 1,
                    },
                ],
                want: [Some(snap(11, 1, 8)), None],
            },
            Case {
                name: "full_evicts_oldest_heard",
                ops: &[
                    Op::Hear {
                        from: 9,
                        at: 30,
                        snr: 1,
                    },
                    Op::Hear {
                        from: 11,
                        at: 10,
                        snr: 2,
                    },
                    Op::Hear {
                        from: 13,
                        at: 50,
                        snr: 3,
                    },
                ],
                want: [Some(snap(9, 30, 1)), Some(snap(13, 50, 3))],
            },
        ];
        for case in cases {
            let mut t = Neighbors::<2>::new();
            for op in case.ops {
                match *op {
                    Op::Hear { from, at, snr } => {
                        let _ = t.hear(Instant::from_millis(at), direct(from, snr));
                    }
                    Op::Expire { now } => t.expire(Instant::from_millis(now)),
                }
            }
            assert_eq!(packed(&t), case.want, "{}", case.name);
        }
    }

    #[test]
    fn capacity_is_stock_ten_and_evicts_when_full() {
        assert_eq!(MAX_NEIGHBORS, 10);
        assert_eq!(NEIGHBOR_INTERVAL_SECS, 21_600);
        assert_eq!(NEIGHBOR_MAX_AGE_MS, 43_200_000);
        let mut t = Neighbors::<MAX_NEIGHBORS>::new();
        assert!(t.is_empty());
        for i in 0..MAX_NEIGHBORS {
            let num = 3u32.saturating_add(u32::try_from(i).expect("i"));
            let _ = t.hear(
                Instant::from_millis(u64::try_from(i).expect("t")),
                direct(num, 1),
            );
        }
        assert_eq!(t.len(), MAX_NEIGHBORS);
        let eleventh = 3u32.saturating_add(u32::try_from(MAX_NEIGHBORS).expect("n"));
        assert_eq!(
            t.hear(Instant::from_millis(100), direct(eleventh, 9)),
            Some(entry(eleventh, 100, 9))
        );
        assert_eq!(t.len(), MAX_NEIGHBORS);
        assert_eq!(t.get(n(3)), None);
        assert_eq!(t.get(n(eleventh)), Some(entry(eleventh, 100, 9)));
        assert_eq!(Neighbors::<2>::default().len(), 0);
    }

    #[test]
    fn hear_info_interval_and_self_skip() {
        struct Case {
            name: &'static str,
            last_sent_by: Option<u32>,
            original: u32,
            interval: u32,
            want: Option<NeighborEntry>,
        }
        let cases = [
            Case {
                name: "last_sent_by_records",
                last_sent_by: Some(11),
                original: 9,
                interval: 21_600,
                want: Some(NeighborEntry {
                    num: n(11),
                    last_heard: Instant::from_millis(5),
                    snr: Snr::from_quarter_db(8),
                    interval_secs: 0,
                }),
            },
            Case {
                name: "original_sender_stores_interval",
                last_sent_by: Some(9),
                original: 9,
                interval: 3_600,
                want: Some(NeighborEntry {
                    num: n(9),
                    last_heard: Instant::from_millis(5),
                    snr: Snr::from_quarter_db(8),
                    interval_secs: 3_600,
                }),
            },
            Case {
                name: "self_skipped",
                last_sent_by: None,
                original: 9,
                interval: 21_600,
                want: None,
            },
        ];
        for case in cases {
            let mut t = Neighbors::<3>::new();
            assert_eq!(
                t.hear_info(
                    Instant::from_millis(5),
                    n(case.original),
                    case.last_sent_by.map(n),
                    n(2),
                    Snr::from_quarter_db(8),
                    case.interval,
                ),
                case.want,
                "{}",
                case.name
            );
        }
        let mut t = Neighbors::<2>::new();
        let _ = t.hear_info(
            Instant::ZERO,
            n(9),
            Some(n(9)),
            n(2),
            Snr::from_quarter_db(4),
            10,
        );
        t.expire(Instant::from_millis(20_001));
        assert_eq!(t.get(n(9)), None);
        assert_eq!(max_age_ms(0), NEIGHBOR_MAX_AGE_MS);
        assert_eq!(max_age_ms(10), 20_000);
    }
}
