// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::PortNum;
use mesh_node::{
    AIRTIME_LIMIT_PERCENT, Instant, MAX_NEIGHBORS, NODEINFO_INTERVAL_MS, NeighborEntry, Neighbors,
    max_age_ms,
};
use mesh_router::UTIL_WINDOW_MS;
use mesh_wire::{NodeNum, PacketId, RelayByte};
use serde::{Deserialize, Serialize};

use crate::client::LoggedTx;
use crate::scenario::{LoadSchedule, Scenario};
use crate::{SendError, Sim};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickInvariant {
    GhostNeighbor,
    StaleNeighbor,
    TableCapacity,
    SelfNeighbor,
    AirtimeBudget,
    Truncated,
    HopLimit,
    RelayNode,
    NextHop,
    NodeInfoInterval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViolationDetail {
    NeverHeard {
        neighbor: u32,
        last_heard_ms: u64,
    },
    NeverLinked {
        neighbor: u32,
    },
    Stale {
        neighbor: u32,
        last_heard_ms: u64,
        age_ms: u64,
        max_age_ms: u64,
    },
    Len {
        len: usize,
        cap: usize,
    },
    OwnEcho {
        num: u32,
    },
    TxAir {
        used_ms: u64,
        window_ms: u64,
        percent: u8,
        limit: u8,
    },
    EventCap {
        events: u64,
    },
    HopLimit {
        packet_id: u32,
        hop_limit: u8,
        hop_start: u8,
        prev_limit: Option<u8>,
    },
    RelayNode {
        packet_id: u32,
        hop_start: u8,
        got: u8,
        want: u8,
    },
    NextHop {
        packet_id: u32,
        got: u8,
        want: u8,
    },
    NodeInfoInterval {
        packet_id: u32,
        prev_ms: u64,
        gap_ms: u64,
        interval_ms: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violation {
    pub at_ms: u64,
    pub node: u32,
    pub invariant: TickInvariant,
    pub detail: ViolationDetail,
}

impl Violation {
    fn key(self) -> (u32, TickInvariant, u32) {
        (self.node, self.invariant, detail_peer(self.detail))
    }
}

fn detail_peer(detail: ViolationDetail) -> u32 {
    match detail {
        ViolationDetail::NeverHeard { neighbor, .. }
        | ViolationDetail::NeverLinked { neighbor }
        | ViolationDetail::Stale { neighbor, .. }
        | ViolationDetail::OwnEcho { num: neighbor } => neighbor,
        ViolationDetail::Len { .. }
        | ViolationDetail::TxAir { .. }
        | ViolationDetail::EventCap { .. } => 0,
        ViolationDetail::HopLimit { packet_id, .. }
        | ViolationDetail::RelayNode { packet_id, .. }
        | ViolationDetail::NextHop { packet_id, .. }
        | ViolationDetail::NodeInfoInterval { packet_id, .. } => packet_id,
    }
}

pub(crate) fn merge_unique(dst: &mut Vec<Violation>, extra: Vec<Violation>) {
    for v in extra {
        if dst.iter().any(|old| old.key() == v.key()) {
            continue;
        }
        dst.push(v);
    }
}

/// Stock 2.7.26 `FloodingRouter.cpp:22` relays and `airtime.cpp:134` US
/// `isTxAllowedAirUtil` are ungated. `AIRTIME_LIMIT_PERCENT` is `Node::send`.
fn is_gated_originate(tx: &LoggedTx) -> bool {
    if tx.sender != tx.header.from {
        return false;
    }
    !matches!(
        tx.portnum,
        Some(
            PortNum::NODEINFO_APP
                | PortNum::POSITION_APP
                | PortNum::TELEMETRY_APP
                | PortNum::NEIGHBORINFO_APP
                | PortNum::ROUTING_APP
        )
    )
}

pub(crate) fn tx_used_ms(txs: &[LoggedTx], sender: NodeNum, now: Instant) -> u64 {
    let now_ms = now.as_millis();
    let start = now_ms.saturating_sub(UTIL_WINDOW_MS);
    let mut used = 0u64;
    for tx in txs {
        if tx.sender != sender || !is_gated_originate(tx) {
            continue;
        }
        let tx_start = tx.at.as_millis();
        let tx_end = tx_start.saturating_add(u64::from(tx.airtime_ms));
        let lo = tx_start.max(start);
        let hi = tx_end.min(now_ms);
        if hi > lo {
            used = used.saturating_add(hi.saturating_sub(lo));
        }
    }
    used
}

pub(crate) fn tx_percent(used_ms: u64) -> u8 {
    let pct = used_ms.saturating_mul(100) / UTIL_WINDOW_MS;
    u8::try_from(pct.min(100)).unwrap_or(100)
}

fn stale_of(entry: NeighborEntry, now: Instant) -> Option<(u64, u64)> {
    let age = now.as_millis().saturating_sub(entry.last_heard.as_millis());
    let max = max_age_ms(entry.interval_secs);
    (age > max).then_some((age, max))
}

struct NodeView<'a> {
    now: Instant,
    num: NodeNum,
    online: bool,
    table: &'a Neighbors,
    nums: &'a [NodeNum],
    last_rf: &'a [Option<Instant>],
    ever_from: &'a [bool],
    rf_up: &'a [bool],
    last_expired: Option<Instant>,
    tx_used_ms: u64,
    check_stale: bool,
}

fn check_node(view: NodeView<'_>) -> Vec<Violation> {
    let at_ms = view.now.as_millis();
    let node = view.num.get();
    let mut out = Vec::new();
    if view.table.len() > MAX_NEIGHBORS {
        out.push(Violation {
            at_ms,
            node,
            invariant: TickInvariant::TableCapacity,
            detail: ViolationDetail::Len {
                len: view.table.len(),
                cap: MAX_NEIGHBORS,
            },
        });
    }
    let expired_now = view.last_expired == Some(view.now);
    for entry in view.table.entries() {
        if entry.num == view.num {
            out.push(Violation {
                at_ms,
                node,
                invariant: TickInvariant::SelfNeighbor,
                detail: ViolationDetail::OwnEcho { num: node },
            });
            continue;
        }
        if !view.online {
            continue;
        }
        let neighbor = entry.num.get();
        let idx = view.nums.iter().position(|n| *n == entry.num);
        let heard = idx.and_then(|i| view.last_rf.get(i).copied().flatten());
        if heard.is_none() {
            out.push(Violation {
                at_ms,
                node,
                invariant: TickInvariant::GhostNeighbor,
                detail: ViolationDetail::NeverHeard {
                    neighbor,
                    last_heard_ms: entry.last_heard.as_millis(),
                },
            });
            continue;
        }
        let linked = idx
            .and_then(|i| view.ever_from.get(i).copied())
            .unwrap_or(false);
        if !linked {
            out.push(Violation {
                at_ms,
                node,
                invariant: TickInvariant::GhostNeighbor,
                detail: ViolationDetail::NeverLinked { neighbor },
            });
        }
        let up = idx
            .and_then(|i| view.rf_up.get(i).copied())
            .unwrap_or(false);
        if view.check_stale
            && !up
            && expired_now
            && let Some((age_ms, max_age_ms)) = stale_of(entry, view.now)
        {
            out.push(Violation {
                at_ms,
                node,
                invariant: TickInvariant::StaleNeighbor,
                detail: ViolationDetail::Stale {
                    neighbor,
                    last_heard_ms: entry.last_heard.as_millis(),
                    age_ms,
                    max_age_ms,
                },
            });
        }
    }
    let percent = tx_percent(view.tx_used_ms);
    if percent >= AIRTIME_LIMIT_PERCENT {
        out.push(Violation {
            at_ms,
            node,
            invariant: TickInvariant::AirtimeBudget,
            detail: ViolationDetail::TxAir {
                used_ms: view.tx_used_ms,
                window_ms: UTIL_WINDOW_MS,
                percent,
                limit: AIRTIME_LIMIT_PERCENT,
            },
        });
    }
    out
}

fn hop_limit_violations(txs: &[LoggedTx], now: Instant) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut origin_limit: Vec<(u32, u8)> = Vec::new();
    for tx in txs {
        if tx.at > now {
            continue;
        }
        let packet_id = PacketId::to_wire(tx.header.id);
        let prev = origin_limit
            .iter()
            .find(|(id, _)| *id == packet_id)
            .map(|(_, limit)| *limit);
        let over_start = tx.hop_limit > tx.hop_start;
        let increased = packet_id != 0 && prev.is_some_and(|p| tx.hop_limit > p);
        if over_start || increased {
            out.push(Violation {
                at_ms: tx.at.as_millis(),
                node: tx.sender.get(),
                invariant: TickInvariant::HopLimit,
                detail: ViolationDetail::HopLimit {
                    packet_id,
                    hop_limit: tx.hop_limit,
                    hop_start: tx.hop_start,
                    prev_limit: prev,
                },
            });
        }
        if packet_id == 0 || prev.is_some() {
            continue;
        }
        origin_limit.push((packet_id, tx.hop_limit));
    }
    out
}

fn relay_node_violations(txs: &[LoggedTx], now: Instant) -> Vec<Violation> {
    let mut out = Vec::new();
    for tx in txs {
        if tx.at > now {
            continue;
        }
        if tx.hop_start == 0 {
            continue;
        }
        let want = tx.sender.relay_byte();
        if tx.header.relay_node == Some(want) {
            continue;
        }
        out.push(Violation {
            at_ms: tx.at.as_millis(),
            node: tx.sender.get(),
            invariant: TickInvariant::RelayNode,
            detail: ViolationDetail::RelayNode {
                packet_id: PacketId::to_wire(tx.header.id),
                hop_start: tx.hop_start,
                got: RelayByte::to_wire(tx.header.relay_node),
                want: want.get(),
            },
        });
    }
    out
}

fn interval_ms_for(num: NodeNum, nums: &[NodeNum], intervals: &[u64]) -> u64 {
    let Some(i) = nums.iter().position(|n| *n == num) else {
        return NODEINFO_INTERVAL_MS;
    };
    match intervals.get(i).copied() {
        Some(0) | None => NODEINFO_INTERVAL_MS,
        Some(ms) => ms,
    }
}

fn nodeinfo_interval_violations(
    txs: &[LoggedTx],
    now: Instant,
    nums: &[NodeNum],
    intervals: &[u64],
) -> Vec<Violation> {
    let mut last: Vec<(NodeNum, u64, u32)> = Vec::new();
    let mut out = Vec::new();
    for tx in txs {
        if tx.at > now {
            continue;
        }
        if tx.portnum != Some(PortNum::NODEINFO_APP) {
            continue;
        }
        if tx.sender != tx.header.from {
            continue;
        }
        if !tx.header.to.is_broadcast() {
            continue;
        }
        let at_ms = tx.at.as_millis();
        let interval_ms = interval_ms_for(tx.sender, nums, intervals);
        let Some((_, prev_ms, count)) = last.iter_mut().find(|(n, _, _)| *n == tx.sender) else {
            last.push((tx.sender, at_ms, 1));
            continue;
        };
        *count = count.saturating_add(1);
        let max_ok = 1u32.saturating_add(u32::try_from(at_ms / interval_ms).unwrap_or(u32::MAX));
        let gap_ms = at_ms.saturating_sub(*prev_ms);
        if *count > max_ok {
            out.push(Violation {
                at_ms,
                node: tx.sender.get(),
                invariant: TickInvariant::NodeInfoInterval,
                detail: ViolationDetail::NodeInfoInterval {
                    packet_id: PacketId::to_wire(tx.header.id),
                    prev_ms: *prev_ms,
                    gap_ms,
                    interval_ms,
                },
            });
        }
        *prev_ms = at_ms;
    }
    out
}

fn next_hop_violations(txs: &[LoggedTx], now: Instant) -> Vec<Violation> {
    let mut out = Vec::new();
    for tx in txs {
        if tx.at > now {
            continue;
        }
        let Some(nh) = tx.header.next_hop else {
            continue;
        };
        if tx.sender == tx.header.from {
            continue;
        }
        let want = tx.sender.relay_byte();
        if nh == want {
            continue;
        }
        out.push(Violation {
            at_ms: tx.at.as_millis(),
            node: tx.sender.get(),
            invariant: TickInvariant::NextHop,
            detail: ViolationDetail::NextHop {
                packet_id: PacketId::to_wire(tx.header.id),
                got: nh.get(),
                want: want.get(),
            },
        });
    }
    out
}

impl Sim {
    pub fn check_invariants(&self, now: Instant) -> Vec<Violation> {
        self.check_invariants_inner(now, true)
    }

    pub(crate) fn check_invariants_inner(&self, now: Instant, check_stale: bool) -> Vec<Violation> {
        let nums: Vec<NodeNum> = self.nodes.iter().map(|n| n.num()).collect();
        let mut out = hop_limit_violations(&self.txs, now);
        out.extend(relay_node_violations(&self.txs, now));
        out.extend(next_hop_violations(&self.txs, now));
        out.extend(nodeinfo_interval_violations(
            &self.txs,
            now,
            &nums,
            &self.nodeinfo_interval_ms,
        ));
        if self.truncated {
            out.push(Violation {
                at_ms: now.as_millis(),
                node: 0,
                invariant: TickInvariant::Truncated,
                detail: ViolationDetail::EventCap {
                    events: self.events,
                },
            });
        }
        for (i, node) in self.nodes.iter().enumerate() {
            let Some(last_rf) = self.rf_last.get(i).map(Vec::as_slice) else {
                continue;
            };
            let mut ever_from = vec![false; nums.len()];
            let mut rf_up = vec![false; nums.len()];
            for (src, (ever, up)) in ever_from.iter_mut().zip(rf_up.iter_mut()).enumerate() {
                *ever = self
                    .ever_link
                    .get(src)
                    .and_then(|row| row.get(i))
                    .copied()
                    .unwrap_or(false);
                *up = self.is_online(src) && self.radio.are_neighbors(src, i);
            }
            let used = tx_used_ms(&self.txs, node.num(), now);
            let extra = check_node(NodeView {
                now,
                num: node.num(),
                online: self.is_online(i),
                table: node.neighbors(),
                nums: &nums,
                last_rf,
                ever_from: &ever_from,
                rf_up: &rf_up,
                last_expired: self.last_expired.get(i).copied().flatten(),
                tx_used_ms: used,
                check_stale,
            });
            out.extend(extra);
        }
        out
    }
}

pub fn run_with_invariants(
    scenario: &Scenario,
    runtime_seed: u32,
) -> Result<(Sim, Vec<Violation>), SendError> {
    let mut sim = Sim::from_scenario(scenario, runtime_seed);
    let violations = sim.apply_load_with_invariants(&scenario.load)?;
    Ok((sim, violations))
}

impl Sim {
    pub fn apply_load_with_invariants(
        &mut self,
        load: &LoadSchedule,
    ) -> Result<Vec<Violation>, SendError> {
        let mut events = load.events.clone();
        events.sort_by_key(|e| e.at_ms);
        let mut violations = Vec::new();
        for event in &events {
            let at = Instant::from_millis(event.at_ms);
            if at > Instant::ZERO {
                merge_unique(&mut violations, self.run_until_with_invariants(at));
            }
            self.apply_traffic(event, at)?;
        }
        merge_unique(
            &mut violations,
            self.run_until_with_invariants(Instant::from_millis(load.duration_ms)),
        );
        Ok(violations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_data::PortNum;
    use mesh_node::{NEIGHBOR_MAX_AGE_MS, NeighborHear, Snr};
    use mesh_wire::{ChannelHash, Destination, Header, Hops, PacketId, RelayByte};

    fn n(v: u32) -> NodeNum {
        NodeNum::new(v).expect("node")
    }

    fn hops(v: u8) -> Hops {
        Hops::new(v).expect("hops")
    }

    fn direct(from: u32, us: u32) -> NeighborHear {
        NeighborHear {
            from: n(from),
            us: n(us),
            hop_start: hops(3),
            hop_limit: hops(3),
            relay_node: Some(n(from).relay_byte()),
            via_mqtt: false,
            has_bitfield: true,
            snr: Snr::from_quarter_db(8),
        }
    }

    struct NodeCase {
        name: &'static str,
        from: u32,
        online: bool,
        last_rf: Option<u64>,
        ever: bool,
        up: bool,
        expire_now: bool,
        now_ms: u64,
        used_ms: u64,
        want: Vec<Violation>,
    }

    #[test]
    fn check_node_table() {
        let air_limit_ms = UTIL_WINDOW_MS * u64::from(AIRTIME_LIMIT_PERCENT) / 100;
        let cases: [NodeCase; 8] = [
            NodeCase {
                name: "clean_direct",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: true,
                up: true,
                expire_now: true,
                now_ms: 5,
                used_ms: 0,
                want: Vec::new(),
            },
            NodeCase {
                name: "never_heard",
                from: 2,
                online: true,
                last_rf: None,
                ever: true,
                up: true,
                expire_now: true,
                now_ms: 5,
                used_ms: 0,
                want: vec![Violation {
                    at_ms: 5,
                    node: 1,
                    invariant: TickInvariant::GhostNeighbor,
                    detail: ViolationDetail::NeverHeard {
                        neighbor: 2,
                        last_heard_ms: 0,
                    },
                }],
            },
            NodeCase {
                name: "never_linked",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: false,
                up: false,
                expire_now: true,
                now_ms: 5,
                used_ms: 0,
                want: vec![Violation {
                    at_ms: 5,
                    node: 1,
                    invariant: TickInvariant::GhostNeighbor,
                    detail: ViolationDetail::NeverLinked { neighbor: 2 },
                }],
            },
            NodeCase {
                name: "stale_after_expire_tick",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: true,
                up: false,
                expire_now: true,
                now_ms: NEIGHBOR_MAX_AGE_MS + 1,
                used_ms: 0,
                want: vec![Violation {
                    at_ms: NEIGHBOR_MAX_AGE_MS + 1,
                    node: 1,
                    invariant: TickInvariant::StaleNeighbor,
                    detail: ViolationDetail::Stale {
                        neighbor: 2,
                        last_heard_ms: 0,
                        age_ms: NEIGHBOR_MAX_AGE_MS + 1,
                        max_age_ms: NEIGHBOR_MAX_AGE_MS,
                    },
                }],
            },
            NodeCase {
                name: "stale_waits_for_tick",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: true,
                up: false,
                expire_now: false,
                now_ms: NEIGHBOR_MAX_AGE_MS + 1,
                used_ms: 0,
                want: Vec::new(),
            },
            NodeCase {
                name: "live_link_silence_is_not_zombie",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: true,
                up: true,
                expire_now: true,
                now_ms: NEIGHBOR_MAX_AGE_MS + 1,
                used_ms: 0,
                want: Vec::new(),
            },
            NodeCase {
                name: "offline_skips_ghost_and_stale",
                from: 2,
                online: false,
                last_rf: None,
                ever: false,
                up: false,
                expire_now: true,
                now_ms: NEIGHBOR_MAX_AGE_MS + 1,
                used_ms: 0,
                want: Vec::new(),
            },
            NodeCase {
                name: "airtime_at_limit",
                from: 2,
                online: true,
                last_rf: Some(0),
                ever: true,
                up: true,
                expire_now: true,
                now_ms: 5,
                used_ms: air_limit_ms,
                want: vec![Violation {
                    at_ms: 5,
                    node: 1,
                    invariant: TickInvariant::AirtimeBudget,
                    detail: ViolationDetail::TxAir {
                        used_ms: air_limit_ms,
                        window_ms: UTIL_WINDOW_MS,
                        percent: AIRTIME_LIMIT_PERCENT,
                        limit: AIRTIME_LIMIT_PERCENT,
                    },
                }],
            },
        ];
        let got: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| {
                let mut table = Neighbors::new();
                let _ = table.hear(Instant::ZERO, direct(case.from, 1));
                let nums = [n(1), n(case.from)];
                let last_rf = [None, case.last_rf.map(Instant::from_millis)];
                let ever_from = [false, case.ever];
                let rf_up = [false, case.up];
                let now = Instant::from_millis(case.now_ms);
                let last_expired = case.expire_now.then_some(now);
                (
                    case.name,
                    check_node(NodeView {
                        now,
                        num: n(1),
                        online: case.online,
                        table: &table,
                        nums: &nums,
                        last_rf: &last_rf,
                        ever_from: &ever_from,
                        rf_up: &rf_up,
                        last_expired,
                        tx_used_ms: case.used_ms,
                        check_stale: true,
                    }),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| (case.name, case.want.clone()))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn self_neighbor_is_flagged() {
        let mut t = Neighbors::new();
        let _ = t.hear(Instant::ZERO, direct(9, 1));
        let nums = [n(1), n(9)];
        let got = check_node(NodeView {
            now: Instant::from_millis(1),
            num: n(9),
            online: true,
            table: &t,
            nums: &nums,
            last_rf: &[None, Some(Instant::ZERO)],
            ever_from: &[false, true],
            rf_up: &[false, true],
            last_expired: Some(Instant::from_millis(1)),
            tx_used_ms: 0,
            check_stale: true,
        });
        assert_eq!(
            got,
            vec![Violation {
                at_ms: 1,
                node: 9,
                invariant: TickInvariant::SelfNeighbor,
                detail: ViolationDetail::OwnEcho { num: 9 },
            }]
        );
    }

    #[test]
    fn tx_percent_table() {
        let cases = [
            (0u64, 0u8),
            (UTIL_WINDOW_MS / 10, 10u8),
            (UTIL_WINDOW_MS, 100u8),
        ];
        let got: Vec<(u64, u8)> = cases
            .iter()
            .map(|(used, _)| (*used, tx_percent(*used)))
            .collect();
        assert_eq!(got, cases);
    }

    fn used_tx(
        at_ms: u64,
        sender: u32,
        origin: u32,
        airtime_ms: u32,
        portnum: Option<PortNum>,
    ) -> LoggedTx {
        LoggedTx {
            at: Instant::from_millis(at_ms),
            sender: n(sender),
            header: Header {
                to: Destination::BROADCAST,
                from: n(origin),
                id: PacketId::new(1),
                hop_limit: Hops::from_bits(3),
                hop_start: Hops::from_bits(3),
                want_ack: false,
                via_mqtt: false,
                channel: ChannelHash::new(8),
                next_hop: None,
                relay_node: None,
            },
            hop_limit: 3,
            hop_start: 3,
            airtime_ms,
            portnum,
        }
    }

    #[test]
    fn gated_tx_used_ms_table() {
        struct Case {
            name: &'static str,
            txs: Vec<LoggedTx>,
            sender: u32,
            now_ms: u64,
            want: u64,
        }
        let now_ms = UTIL_WINDOW_MS;
        let cases = [
            Case {
                name: "text_originate_counts",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::TEXT_MESSAGE_APP))],
                sender: 1,
                now_ms,
                want: 1_000,
            },
            Case {
                name: "unknown_port_originate_counts",
                txs: vec![used_tx(0, 1, 1, 1_000, None)],
                sender: 1,
                now_ms,
                want: 1_000,
            },
            Case {
                name: "nodeinfo_originate_skipped",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::NODEINFO_APP))],
                sender: 1,
                now_ms,
                want: 0,
            },
            Case {
                name: "neighborinfo_originate_skipped",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::NEIGHBORINFO_APP))],
                sender: 1,
                now_ms,
                want: 0,
            },
            Case {
                name: "telemetry_originate_skipped",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::TELEMETRY_APP))],
                sender: 1,
                now_ms,
                want: 0,
            },
            Case {
                name: "position_originate_skipped",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::POSITION_APP))],
                sender: 1,
                now_ms,
                want: 0,
            },
            Case {
                name: "routing_ack_originate_skipped",
                txs: vec![used_tx(0, 1, 1, 1_000, Some(PortNum::ROUTING_APP))],
                sender: 1,
                now_ms,
                want: 0,
            },
            Case {
                name: "text_relay_skipped",
                txs: vec![used_tx(0, 2, 1, 1_000, Some(PortNum::TEXT_MESSAGE_APP))],
                sender: 2,
                now_ms,
                want: 0,
            },
            Case {
                name: "nodeinfo_relay_skipped",
                txs: vec![used_tx(0, 2, 1, 1_000, Some(PortNum::NODEINFO_APP))],
                sender: 2,
                now_ms,
                want: 0,
            },
            Case {
                name: "mix_counts_gated_text_only",
                txs: vec![
                    used_tx(0, 1, 1, 500, Some(PortNum::TEXT_MESSAGE_APP)),
                    used_tx(10, 1, 1, 700, Some(PortNum::NODEINFO_APP)),
                    used_tx(20, 1, 3, 900, Some(PortNum::TEXT_MESSAGE_APP)),
                ],
                sender: 1,
                now_ms,
                want: 500,
            },
        ];
        let got: Vec<(&str, u64)> = cases
            .iter()
            .map(|case| {
                (
                    case.name,
                    tx_used_ms(&case.txs, n(case.sender), Instant::from_millis(case.now_ms)),
                )
            })
            .collect();
        let want: Vec<(&str, u64)> = cases.iter().map(|case| (case.name, case.want)).collect();
        assert_eq!(got, want);
    }

    fn logged_tx(
        at_ms: u64,
        sender: u32,
        origin: u32,
        id: u32,
        hop_limit: u8,
        hop_start: u8,
    ) -> LoggedTx {
        LoggedTx {
            at: Instant::from_millis(at_ms),
            sender: n(sender),
            header: Header {
                to: Destination::BROADCAST,
                from: n(origin),
                id: PacketId::new(id),
                hop_limit: Hops::from_bits(hop_limit),
                hop_start: Hops::from_bits(hop_start),
                want_ack: false,
                via_mqtt: false,
                channel: ChannelHash::new(8),
                next_hop: None,
                relay_node: None,
            },
            hop_limit,
            hop_start,
            airtime_ms: 1,
            portnum: None,
        }
    }

    fn hop_violation(
        at_ms: u64,
        node: u32,
        packet_id: u32,
        hop_limit: u8,
        hop_start: u8,
        prev_limit: Option<u8>,
    ) -> Violation {
        Violation {
            at_ms,
            node,
            invariant: TickInvariant::HopLimit,
            detail: ViolationDetail::HopLimit {
                packet_id,
                hop_limit,
                hop_start,
                prev_limit,
            },
        }
    }

    #[test]
    fn hop_limit_table() {
        struct Case {
            name: &'static str,
            now_ms: u64,
            txs: Vec<LoggedTx>,
            want: Vec<Violation>,
        }
        let cases = [
            Case {
                name: "origin_equal",
                now_ms: 1,
                txs: vec![logged_tx(0, 1, 1, 7, 3, 3)],
                want: Vec::new(),
            },
            Case {
                name: "multi_hop_decrement",
                now_ms: 30,
                txs: vec![
                    logged_tx(0, 1, 1, 7, 3, 3),
                    logged_tx(10, 2, 1, 7, 2, 3),
                    logged_tx(20, 3, 1, 7, 1, 3),
                ],
                want: Vec::new(),
            },
            Case {
                name: "over_start",
                now_ms: 1,
                txs: vec![logged_tx(0, 1, 1, 7, 4, 3)],
                want: vec![hop_violation(0, 1, 7, 4, 3, None)],
            },
            Case {
                name: "relay_increases",
                now_ms: 20,
                txs: vec![logged_tx(0, 1, 1, 7, 3, 3), logged_tx(10, 2, 1, 7, 4, 3)],
                want: vec![hop_violation(10, 2, 7, 4, 3, Some(3))],
            },
            Case {
                name: "increase_under_start",
                now_ms: 20,
                txs: vec![logged_tx(0, 1, 1, 7, 3, 7), logged_tx(10, 2, 1, 7, 4, 7)],
                want: vec![hop_violation(10, 2, 7, 4, 7, Some(3))],
            },
            Case {
                name: "origin_retry_not_increase",
                now_ms: 30,
                txs: vec![
                    logged_tx(0, 1, 1, 7, 3, 3),
                    logged_tx(10, 2, 1, 7, 2, 3),
                    logged_tx(20, 1, 1, 7, 3, 3),
                ],
                want: Vec::new(),
            },
            Case {
                name: "future_tx_ignored",
                now_ms: 5,
                txs: vec![logged_tx(10, 1, 1, 7, 4, 3)],
                want: Vec::new(),
            },
        ];
        let got: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| {
                (
                    case.name,
                    hop_limit_violations(&case.txs, Instant::from_millis(case.now_ms)),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| (case.name, case.want.clone()))
            .collect();
        assert_eq!(got, want);
    }

    fn logged_relay_tx(
        at_ms: u64,
        sender: u32,
        origin: u32,
        id: u32,
        hop_limit: u8,
        hop_start: u8,
        relay: Option<u8>,
    ) -> LoggedTx {
        let mut tx = logged_tx(at_ms, sender, origin, id, hop_limit, hop_start);
        tx.header.relay_node = relay.and_then(RelayByte::from_wire);
        tx
    }

    fn relay_violation(
        at_ms: u64,
        node: u32,
        packet_id: u32,
        hop_start: u8,
        got: u8,
        want: u8,
    ) -> Violation {
        Violation {
            at_ms,
            node,
            invariant: TickInvariant::RelayNode,
            detail: ViolationDetail::RelayNode {
                packet_id,
                hop_start,
                got,
                want,
            },
        }
    }

    #[test]
    fn relay_node_table() {
        struct Case {
            name: &'static str,
            now_ms: u64,
            txs: Vec<LoggedTx>,
            want: Vec<Violation>,
        }
        let origin = n(1).relay_byte().get();
        let relay = n(2).relay_byte().get();
        let other = n(9).relay_byte().get();
        let cases = [
            Case {
                name: "origin_stamps_self",
                now_ms: 1,
                txs: vec![logged_relay_tx(0, 1, 1, 7, 3, 3, Some(origin))],
                want: Vec::new(),
            },
            Case {
                name: "relay_stamps_self",
                now_ms: 20,
                txs: vec![
                    logged_relay_tx(0, 1, 1, 7, 3, 3, Some(origin)),
                    logged_relay_tx(10, 2, 1, 7, 2, 3, Some(relay)),
                ],
                want: Vec::new(),
            },
            Case {
                name: "hop_start_zero_skipped",
                now_ms: 1,
                txs: vec![logged_relay_tx(0, 1, 1, 7, 0, 0, None)],
                want: Vec::new(),
            },
            Case {
                name: "hop_start_zero_even_if_stamped",
                now_ms: 1,
                txs: vec![logged_relay_tx(0, 1, 1, 7, 0, 0, Some(origin))],
                want: Vec::new(),
            },
            Case {
                name: "mismatch_zero",
                now_ms: 1,
                txs: vec![logged_relay_tx(0, 2, 1, 7, 2, 3, None)],
                want: vec![relay_violation(0, 2, 7, 3, 0, relay)],
            },
            Case {
                name: "mismatch_other",
                now_ms: 20,
                txs: vec![
                    logged_relay_tx(0, 1, 1, 7, 3, 3, Some(origin)),
                    logged_relay_tx(10, 2, 1, 7, 2, 3, Some(other)),
                ],
                want: vec![relay_violation(10, 2, 7, 3, other, relay)],
            },
            Case {
                name: "future_tx_ignored",
                now_ms: 5,
                txs: vec![logged_relay_tx(10, 2, 1, 7, 2, 3, None)],
                want: Vec::new(),
            },
        ];
        let got: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| {
                (
                    case.name,
                    relay_node_violations(&case.txs, Instant::from_millis(case.now_ms)),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| (case.name, case.want.clone()))
            .collect();
        assert_eq!(got, want);
    }

    fn logged_next_hop_tx(
        at_ms: u64,
        sender: u32,
        origin: u32,
        id: u32,
        next_hop: Option<u8>,
    ) -> LoggedTx {
        let mut tx = logged_tx(at_ms, sender, origin, id, 2, 3);
        tx.header.next_hop = next_hop.and_then(RelayByte::from_wire);
        tx
    }

    fn next_hop_violation(at_ms: u64, node: u32, packet_id: u32, got: u8, want: u8) -> Violation {
        Violation {
            at_ms,
            node,
            invariant: TickInvariant::NextHop,
            detail: ViolationDetail::NextHop {
                packet_id,
                got,
                want,
            },
        }
    }

    #[test]
    fn next_hop_table() {
        struct Case {
            name: &'static str,
            now_ms: u64,
            txs: Vec<LoggedTx>,
            want: Vec<Violation>,
        }
        let named = n(2).relay_byte().get();
        let bystander = n(3).relay_byte().get();
        let cases = [
            Case {
                name: "origin_may_name",
                now_ms: 1,
                txs: vec![logged_next_hop_tx(0, 1, 1, 7, Some(named))],
                want: Vec::new(),
            },
            Case {
                name: "named_rewrites_to_flood",
                now_ms: 20,
                txs: vec![
                    logged_next_hop_tx(0, 1, 1, 7, Some(named)),
                    logged_next_hop_tx(10, 2, 1, 7, None),
                ],
                want: Vec::new(),
            },
            Case {
                name: "named_keeps_self",
                now_ms: 20,
                txs: vec![
                    logged_next_hop_tx(0, 1, 1, 7, Some(named)),
                    logged_next_hop_tx(10, 2, 1, 7, Some(named)),
                ],
                want: Vec::new(),
            },
            Case {
                name: "bystander_keeps_named",
                now_ms: 20,
                txs: vec![
                    logged_next_hop_tx(0, 1, 1, 7, Some(named)),
                    logged_next_hop_tx(10, 3, 1, 7, Some(named)),
                ],
                want: vec![next_hop_violation(10, 3, 7, named, bystander)],
            },
            Case {
                name: "flood_relays_unset",
                now_ms: 20,
                txs: vec![
                    logged_next_hop_tx(0, 1, 1, 7, None),
                    logged_next_hop_tx(10, 3, 1, 7, None),
                ],
                want: Vec::new(),
            },
            Case {
                name: "future_tx_ignored",
                now_ms: 5,
                txs: vec![logged_next_hop_tx(10, 3, 1, 7, Some(named))],
                want: Vec::new(),
            },
        ];
        let got: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| {
                (
                    case.name,
                    next_hop_violations(&case.txs, Instant::from_millis(case.now_ms)),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| (case.name, case.want.clone()))
            .collect();
        assert_eq!(got, want);
    }

    fn logged_ni_tx(
        at_ms: u64,
        sender: u32,
        origin: u32,
        id: u32,
        dest: Destination,
        portnum: Option<PortNum>,
    ) -> LoggedTx {
        let mut tx = logged_tx(at_ms, sender, origin, id, 3, 3);
        tx.header.to = dest;
        tx.portnum = portnum;
        tx
    }

    fn ni_violation(
        at_ms: u64,
        node: u32,
        packet_id: u32,
        prev_ms: u64,
        gap_ms: u64,
        interval_ms: u64,
    ) -> Violation {
        Violation {
            at_ms,
            node,
            invariant: TickInvariant::NodeInfoInterval,
            detail: ViolationDetail::NodeInfoInterval {
                packet_id,
                prev_ms,
                gap_ms,
                interval_ms,
            },
        }
    }

    #[test]
    fn nodeinfo_interval_table() {
        struct Case {
            name: &'static str,
            now_ms: u64,
            nums: Vec<u32>,
            intervals: Vec<u64>,
            txs: Vec<LoggedTx>,
            want: Vec<Violation>,
        }
        let ni = Some(PortNum::NODEINFO_APP);
        let bcast = Destination::BROADCAST;
        let uni = Destination::from(n(2));
        let interval = 15_000;
        let cases = [
            Case {
                name: "boot_only",
                now_ms: 1,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![logged_ni_tx(0, 1, 1, 7, bcast, ni)],
                want: Vec::new(),
            },
            Case {
                name: "periodic_at_interval",
                now_ms: interval,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(interval, 1, 1, 8, bcast, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "periodic_after_interval",
                now_ms: interval.saturating_add(1),
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(interval.saturating_add(1), 1, 1, 8, bcast, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "too_soon",
                now_ms: interval,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(interval.saturating_sub(1), 1, 1, 8, bcast, ni),
                ],
                want: vec![ni_violation(
                    interval.saturating_sub(1),
                    1,
                    8,
                    0,
                    interval.saturating_sub(1),
                    interval,
                )],
            },
            Case {
                name: "unknown_unicast_skipped",
                now_ms: 200,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(100, 1, 1, 8, uni, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "unicast_does_not_reset_gap",
                now_ms: interval,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(100, 1, 1, 8, uni, ni),
                    logged_ni_tx(interval, 1, 1, 9, bcast, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "relay_not_counted",
                now_ms: 20,
                nums: vec![1, 2],
                intervals: vec![interval, interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(10, 2, 1, 7, bcast, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "other_port_skipped",
                now_ms: 20,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(10, 1, 1, 8, bcast, Some(PortNum::POSITION_APP)),
                ],
                want: Vec::new(),
            },
            Case {
                name: "future_tx_ignored",
                now_ms: 5,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(10, 1, 1, 8, bcast, ni),
                ],
                want: Vec::new(),
            },
            Case {
                name: "missing_portnum_skipped",
                now_ms: 20,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(10, 1, 1, 8, bcast, None),
                ],
                want: Vec::new(),
            },
            Case {
                name: "default_interval",
                now_ms: NODEINFO_INTERVAL_MS,
                nums: vec![1],
                intervals: vec![],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(NODEINFO_INTERVAL_MS.saturating_sub(1), 1, 1, 8, bcast, ni),
                ],
                want: vec![ni_violation(
                    NODEINFO_INTERVAL_MS.saturating_sub(1),
                    1,
                    8,
                    0,
                    NODEINFO_INTERVAL_MS.saturating_sub(1),
                    NODEINFO_INTERVAL_MS,
                )],
            },
            Case {
                name: "per_node_intervals",
                now_ms: 20_000,
                nums: vec![1, 2],
                intervals: vec![15_000, 5_000],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(0, 2, 2, 8, bcast, ni),
                    logged_ni_tx(5_000, 2, 2, 9, bcast, ni),
                    logged_ni_tx(14_999, 1, 1, 10, bcast, ni),
                ],
                want: vec![ni_violation(14_999, 1, 10, 0, 14_999, 15_000)],
            },
            Case {
                name: "every_tick",
                now_ms: 3,
                nums: vec![1],
                intervals: vec![interval],
                txs: vec![
                    logged_ni_tx(0, 1, 1, 7, bcast, ni),
                    logged_ni_tx(1, 1, 1, 8, bcast, ni),
                    logged_ni_tx(2, 1, 1, 9, bcast, ni),
                ],
                want: vec![
                    ni_violation(1, 1, 8, 0, 1, interval),
                    ni_violation(2, 1, 9, 1, 1, interval),
                ],
            },
        ];
        let got: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| {
                let nums: Vec<NodeNum> = case.nums.iter().copied().map(n).collect();
                (
                    case.name,
                    nodeinfo_interval_violations(
                        &case.txs,
                        Instant::from_millis(case.now_ms),
                        &nums,
                        &case.intervals,
                    ),
                )
            })
            .collect();
        let want: Vec<(&str, Vec<Violation>)> = cases
            .iter()
            .map(|case| (case.name, case.want.clone()))
            .collect();
        assert_eq!(got, want);
    }
}
