// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    ChannelHash, Churn, Destination, Header, Hops, Instant, LoadSchedule, LoggedTx, MAX_NEIGHBORS,
    NODEINFO_INTERVAL_MS, NodeModules, NodeNum, PacketId, PortNum, RelayByte, Scenario,
    ScenarioLink, ScenarioNode, Sim, Snr, TickInvariant, TrafficEvent, Violation, ViolationDetail,
    max_age_ms, protocol_kinds, run_with_invariants,
};

fn armed() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: Some(10),
        telemetry_interval_secs: Some(30),
        nodeinfo_interval_secs: Some(15),
    }
}

fn ni_only() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: None,
        telemetry_interval_secs: None,
        nodeinfo_interval_secs: Some(5),
    }
}

fn node(id: u32, modules: NodeModules) -> ScenarioNode {
    ScenarioNode {
        id,
        position: None,
        modules,
    }
}

fn link(src: usize, dst: usize) -> ScenarioLink {
    ScenarioLink {
        src,
        dst,
        snr_db: 8,
        rssi: 0,
        loss_percent: 0,
        delay_ms: 0,
    }
}

fn bidir(a: usize, b: usize) -> [ScenarioLink; 2] {
    [link(a, b), link(b, a)]
}

fn line(n: usize, modules: NodeModules, duration_ms: u64) -> Scenario {
    let nodes = (0..n)
        .map(|i| {
            node(
                u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
                modules,
            )
        })
        .collect();
    let mut links = Vec::new();
    for i in 0..n.saturating_sub(1) {
        links.extend(bidir(i, i.saturating_add(1)));
    }
    Scenario {
        nodes,
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms,
            events: Vec::new(),
        },
    }
}

fn complete(n: usize, modules: NodeModules, duration_ms: u64) -> Scenario {
    let nodes = (0..n)
        .map(|i| {
            node(
                u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
                modules,
            )
        })
        .collect();
    let mut links = Vec::new();
    for src in 0..n {
        for dst in 0..n {
            if src != dst {
                links.push(link(src, dst));
            }
        }
    }
    Scenario {
        nodes,
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms,
            events: Vec::new(),
        },
    }
}

fn star(n: usize, modules: NodeModules, duration_ms: u64) -> Scenario {
    let nodes = (0..n)
        .map(|i| {
            node(
                u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
                modules,
            )
        })
        .collect();
    let mut links = Vec::new();
    for leaf in 1..n {
        links.extend(bidir(0, leaf));
    }
    Scenario {
        nodes,
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms,
            events: Vec::new(),
        },
    }
}

const UPLINK_GAP_MS: u64 = 2_000;

fn uplink_star_staggered(n_leaves: usize) -> Scenario {
    let n_nodes = n_leaves.saturating_add(1);
    let nodes = (0..n_nodes)
        .map(|i| {
            node(
                u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
                NodeModules::default(),
            )
        })
        .collect();
    let mut links = Vec::new();
    for leaf in 1..n_nodes {
        links.push(link(leaf, 0));
    }
    let events = (1..=n_leaves)
        .map(|leaf| TrafficEvent {
            at_ms: u64::try_from(leaf)
                .unwrap_or(u64::MAX)
                .saturating_mul(UPLINK_GAP_MS),
            from: leaf,
            dest: None,
            hop_limit: 0,
            next_hop: None,
            want_ack: false,
            inject: None,
            payload: "hi".into(),
        })
        .collect();
    let duration_ms = u64::try_from(n_nodes)
        .unwrap_or(u64::MAX)
        .saturating_mul(UPLINK_GAP_MS);
    Scenario {
        nodes,
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms,
            events,
        },
    }
}

fn leaf_ids(n_leaves: usize) -> Vec<u32> {
    (0..n_leaves)
        .map(|i| u32::try_from(i).unwrap_or(u32::MAX).saturating_add(2))
        .collect()
}

fn cap_kept(n_leaves: usize) -> Vec<u32> {
    let ids = leaf_ids(n_leaves);
    let skip = ids.len().saturating_sub(MAX_NEIGHBORS);
    ids.into_iter().skip(skip).collect()
}

fn neighbor_nums(sim: &Sim) -> Vec<Vec<u32>> {
    (0..sim.node_count())
        .map(|i| {
            let mut nums: Vec<u32> = sim
                .neighbor_table(i)
                .map(|table| table.entries().map(|e| e.num.get()).collect())
                .unwrap_or_default();
            nums.sort_unstable();
            nums
        })
        .collect()
}

fn no_self(neighbors: &[Vec<u32>]) -> bool {
    neighbors.iter().enumerate().all(|(i, nums)| {
        let us = u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1);
        !nums.contains(&us)
    })
}

fn within_cap(neighbors: &[Vec<u32>]) -> bool {
    neighbors.iter().all(|nums| nums.len() <= MAX_NEIGHBORS)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RunSnap {
    violations: Vec<Violation>,
    neighbors: Vec<Vec<u32>>,
    truncated: bool,
}

fn snap(sim: &Sim, violations: Vec<Violation>) -> RunSnap {
    RunSnap {
        violations,
        neighbors: neighbor_nums(sim),
        truncated: sim.truncated(),
    }
}

#[test]
fn compressed_line_and_directed_hold() {
    struct Case {
        name: &'static str,
        scenario: Scenario,
        seed: u32,
        neighbors: Vec<Vec<u32>>,
    }
    let cases = [
        Case {
            name: "line8_s1",
            scenario: line(8, armed(), 60_000),
            seed: 1,
            neighbors: vec![
                vec![2],
                vec![1, 3],
                vec![2, 4],
                vec![3],
                vec![4, 6],
                vec![5, 7],
                vec![6, 8],
                vec![7],
            ],
        },
        Case {
            name: "line8_s7",
            scenario: line(8, armed(), 60_000),
            seed: 7,
            neighbors: vec![
                vec![2],
                vec![3],
                vec![2, 4],
                vec![3, 5],
                vec![4, 6],
                vec![7],
                vec![6, 8],
                vec![7],
            ],
        },
        Case {
            name: "directed_a_to_b",
            scenario: Scenario {
                nodes: vec![node(1, armed()), node(2, armed())],
                links: vec![link(0, 1)],
                churn: Vec::new(),
                load: LoadSchedule {
                    duration_ms: 60_000,
                    events: Vec::new(),
                },
            },
            seed: 1,
            neighbors: vec![vec![], vec![1]],
        },
    ];
    let got: Vec<(&str, RunSnap)> = cases
        .iter()
        .map(|case| {
            let (sim, violations) = run_with_invariants(&case.scenario, case.seed).unwrap();
            (case.name, snap(&sim, violations))
        })
        .collect();
    let want: Vec<(&str, RunSnap)> = cases
        .iter()
        .map(|case| {
            (
                case.name,
                RunSnap {
                    violations: Vec::new(),
                    neighbors: case.neighbors.clone(),
                    truncated: false,
                },
            )
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn cluster8_respects_cap_self_and_rf() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ClusterSnap {
        violations: Vec<Violation>,
        no_self: bool,
        within_cap: bool,
        only_peers: bool,
        truncated: bool,
    }
    let seeds = [1u32, 7, 99];
    let got: Vec<(u32, ClusterSnap)> = seeds
        .iter()
        .map(|seed| {
            let (sim, violations) =
                run_with_invariants(&complete(8, armed(), 60_000), *seed).expect("run");
            let neighbors = neighbor_nums(&sim);
            let only_peers = neighbors.iter().enumerate().all(|(i, nums)| {
                let us = u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1);
                nums.iter().all(|id| *id != us && (1..=8).contains(id))
            });
            (
                *seed,
                ClusterSnap {
                    violations,
                    no_self: no_self(&neighbors),
                    within_cap: within_cap(&neighbors),
                    only_peers,
                    truncated: sim.truncated(),
                },
            )
        })
        .collect();
    let want: Vec<(u32, ClusterSnap)> = seeds
        .iter()
        .map(|seed| {
            (
                *seed,
                ClusterSnap {
                    violations: Vec::new(),
                    no_self: true,
                    within_cap: true,
                    only_peers: true,
                    truncated: false,
                },
            )
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn star12_respects_table_cap_without_self() {
    let (sim, violations) = run_with_invariants(&star(12, armed(), 60_000), 1).expect("run");
    let neighbors = neighbor_nums(&sim);
    let hub = neighbors.first().cloned().unwrap_or_default();
    let leaves: Vec<Vec<u32>> = neighbors.iter().skip(1).cloned().collect();
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct StarSnap {
        violations: Vec<Violation>,
        hub_len_ok: bool,
        hub_in_range: bool,
        hub_has_self: bool,
        leaves: Vec<Vec<u32>>,
        max_len: usize,
        truncated: bool,
    }
    let got = StarSnap {
        violations,
        hub_len_ok: hub.len() <= MAX_NEIGHBORS,
        hub_in_range: hub.iter().all(|id| (2..=12).contains(id)),
        hub_has_self: hub.contains(&1),
        leaves,
        max_len: neighbors.iter().map(Vec::len).max().unwrap_or(0),
        truncated: sim.truncated(),
    };
    let want = StarSnap {
        violations: Vec::new(),
        hub_len_ok: true,
        hub_in_range: true,
        hub_has_self: false,
        leaves: vec![Vec::new(); 11],
        max_len: got.max_len,
        truncated: false,
    };
    assert_eq!(got, want);
    assert!(got.max_len <= MAX_NEIGHBORS);
}

#[test]
fn eleven_direct_peers_cap_at_max_neighbors() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct CapSnap {
        hub_len: usize,
        hub: Vec<u32>,
        table_capacity: bool,
        violations: Vec<Violation>,
        truncated: bool,
    }
    struct Case {
        name: &'static str,
        n_leaves: usize,
    }
    let cases = [
        Case {
            name: "at_cap",
            n_leaves: MAX_NEIGHBORS,
        },
        Case {
            name: "cap_plus_one",
            n_leaves: MAX_NEIGHBORS.saturating_add(1),
        },
    ];
    let got: Vec<(&str, CapSnap)> = cases
        .iter()
        .map(|case| {
            let (sim, violations) =
                run_with_invariants(&uplink_star_staggered(case.n_leaves), 1).expect(case.name);
            let hub = neighbor_nums(&sim).into_iter().next().unwrap_or_default();
            let table_capacity = violations
                .iter()
                .any(|v| v.invariant == TickInvariant::TableCapacity);
            (
                case.name,
                CapSnap {
                    hub_len: hub.len(),
                    hub,
                    table_capacity,
                    violations,
                    truncated: sim.truncated(),
                },
            )
        })
        .collect();
    let want: Vec<(&str, CapSnap)> = cases
        .iter()
        .map(|case| {
            (
                case.name,
                CapSnap {
                    hub_len: MAX_NEIGHBORS,
                    hub: cap_kept(case.n_leaves),
                    table_capacity: false,
                    violations: Vec::new(),
                    truncated: false,
                },
            )
        })
        .collect();
    for (_, snap) in &got {
        assert_eq!(snap.table_capacity, snap.hub_len > MAX_NEIGHBORS);
    }
    assert_eq!(got, want);
}

fn intervals(sim: &Sim) -> Vec<Vec<u32>> {
    (0..sim.node_count())
        .map(|i| {
            sim.neighbor_table(i)
                .map(|table| table.entries().map(|e| e.interval_secs).collect())
                .unwrap_or_default()
        })
        .collect()
}

fn arm_pair() -> Sim {
    Sim::from_scenario(
        &Scenario {
            nodes: vec![node(1, ni_only()), node(2, ni_only())],
            links: vec![link(0, 1), link(1, 0)],
            churn: Vec::new(),
            load: LoadSchedule::default(),
        },
        1,
    )
}

fn wait_ni_intervals(sim: &mut Sim) -> Instant {
    let mut at = Instant::from_millis(35_000);
    loop {
        let _ = sim.run_until_with_invariants(at);
        let ready = intervals(sim)
            .iter()
            .all(|row| !row.is_empty() && row.iter().all(|secs| *secs == 5));
        if ready || at.as_millis() >= 120_000 {
            return at;
        }
        at = at.saturating_add_millis(5_000);
    }
}

#[test]
fn expire_after_unlink_and_offline() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ExpireSnap {
        name: &'static str,
        armed: bool,
        violations: Vec<Violation>,
        neighbors: Vec<Vec<u32>>,
        truncated: bool,
    }
    let got: Vec<ExpireSnap> = ["unlink", "offline"]
        .iter()
        .map(|name| {
            let mut sim = arm_pair();
            let armed_at = wait_ni_intervals(&mut sim);
            let armed = intervals(&sim)
                .iter()
                .all(|row| !row.is_empty() && row.iter().all(|secs| *secs == 5));
            match *name {
                "unlink" => {
                    sim.unlink(0, 1);
                }
                _ => sim.schedule(armed_at, Churn::Offline(1)),
            }
            let bound = max_age_ms(5).saturating_add(5_000);
            let until = armed_at.saturating_add_millis(bound);
            let violations = sim.run_until_with_invariants(until);
            ExpireSnap {
                name,
                armed,
                violations,
                neighbors: neighbor_nums(&sim),
                truncated: sim.truncated(),
            }
        })
        .collect();
    let want = vec![
        ExpireSnap {
            name: "unlink",
            armed: true,
            violations: Vec::new(),
            neighbors: vec![vec![], vec![]],
            truncated: false,
        },
        ExpireSnap {
            name: "offline",
            armed: true,
            violations: Vec::new(),
            neighbors: vec![vec![], vec![1]],
            truncated: false,
        },
    ];
    assert_eq!(got, want);
}

#[test]
fn junk_inject_rx_is_not_a_ghost() {
    let mut sim = Sim::from_scenario(
        &Scenario {
            nodes: vec![node(1, ni_only()), node(2, ni_only())],
            links: Vec::new(),
            churn: Vec::new(),
            load: LoadSchedule::default(),
        },
        1,
    );
    sim.inject_rx(0, Instant::from_millis(1), &[], Snr::from_db(8));
    let got = sim.check_invariants(Instant::from_millis(1));
    assert_eq!(got, Vec::<Violation>::new());
}

fn flood_line() -> Scenario {
    let mut links = Vec::new();
    links.extend(bidir(0, 1));
    links.extend(bidir(1, 2));
    let hop = NodeModules {
        hop_limit: Some(3),
        ..NodeModules::default()
    };
    Scenario {
        nodes: vec![node(1, hop), node(2, hop), node(3, hop)],
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 20_000,
            events: vec![TrafficEvent {
                at_ms: 0,
                from: 0,
                dest: None,
                hop_limit: 3,
                next_hop: None,
                want_ack: false,
                inject: None,
                payload: "ping".into(),
            }],
        },
    }
}

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn inject_tx(sender: u32, origin: u32, id: u32, hop_limit: u8, hop_start: u8) -> LoggedTx {
    LoggedTx {
        at: Instant::from_millis(1),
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

#[test]
fn hop_limit_wire_table() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snap {
        name: &'static str,
        kinds: Vec<TickInvariant>,
        hop_increased: bool,
        hops: Vec<(u32, u8, u8)>,
        violations: Vec<Violation>,
    }
    struct Case {
        name: &'static str,
        inject: Option<(u8, u8)>,
        want: Snap,
    }
    let chain_hops = vec![(1, 3, 3), (2, 2, 3), (3, 1, 3)];
    let cases = [
        Case {
            name: "multi_hop_decrement",
            inject: None,
            want: Snap {
                name: "multi_hop_decrement",
                kinds: Vec::new(),
                hop_increased: false,
                hops: chain_hops.clone(),
                violations: Vec::new(),
            },
        },
        Case {
            name: "over_start",
            inject: Some((4, 3)),
            want: Snap {
                name: "over_start",
                kinds: vec![TickInvariant::HopLimit],
                hop_increased: true,
                hops: {
                    let mut hops = chain_hops;
                    hops.push((2, 4, 3));
                    hops
                },
                violations: vec![Violation {
                    at_ms: 1,
                    node: 2,
                    invariant: TickInvariant::HopLimit,
                    detail: ViolationDetail::HopLimit {
                        packet_id: 9,
                        hop_limit: 4,
                        hop_start: 3,
                        prev_limit: None,
                    },
                }],
            },
        },
    ];
    let got: Vec<Snap> = cases
        .iter()
        .map(|case| {
            let (mut sim, violations) = run_with_invariants(&flood_line(), 1).expect(case.name);
            if let Some((hop_limit, hop_start)) = case.inject {
                sim.txs.push(inject_tx(2, 1, 9, hop_limit, hop_start));
            }
            let hops: Vec<(u32, u8, u8)> = sim
                .txs
                .iter()
                .filter(|t| t.header.from == n(1))
                .map(|t| (t.sender.get(), t.hop_limit, t.hop_start))
                .collect();
            let check: Vec<Violation> = if case.inject.is_some() {
                sim.check_invariants(Instant::from_millis(1))
                    .into_iter()
                    .filter(|v| v.invariant == TickInvariant::HopLimit)
                    .collect()
            } else {
                violations
                    .iter()
                    .filter(|v| v.invariant == TickInvariant::HopLimit)
                    .cloned()
                    .collect()
            };
            Snap {
                name: case.name,
                kinds: protocol_kinds(&check),
                hop_increased: sim.hop_limit_increased(),
                hops,
                violations: check,
            }
        })
        .collect();
    let want: Vec<Snap> = cases.iter().map(|case| case.want.clone()).collect();
    assert_eq!(got, want);
}

fn inject_relay_tx(
    sender: u32,
    origin: u32,
    id: u32,
    hop_limit: u8,
    hop_start: u8,
    relay: Option<u8>,
) -> LoggedTx {
    let mut tx = inject_tx(sender, origin, id, hop_limit, hop_start);
    tx.header.relay_node = relay.and_then(RelayByte::from_wire);
    tx
}

#[test]
fn relay_node_wire_table() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snap {
        name: &'static str,
        kinds: Vec<TickInvariant>,
        stamps: Vec<(u32, u32, u8)>,
        violations: Vec<Violation>,
    }
    struct Case {
        name: &'static str,
        inject: Option<u8>,
        want: Snap,
    }
    let chain_stamps = vec![(1, 1, 1), (2, 1, 2), (3, 1, 3)];
    let cases = [
        Case {
            name: "origin_and_relay_stamp_sender",
            inject: None,
            want: Snap {
                name: "origin_and_relay_stamp_sender",
                kinds: Vec::new(),
                stamps: chain_stamps.clone(),
                violations: Vec::new(),
            },
        },
        Case {
            name: "mismatch_zero",
            inject: Some(0),
            want: Snap {
                name: "mismatch_zero",
                kinds: vec![TickInvariant::RelayNode],
                stamps: {
                    let mut stamps = chain_stamps;
                    stamps.push((2, 1, 0));
                    stamps
                },
                violations: vec![Violation {
                    at_ms: 1,
                    node: 2,
                    invariant: TickInvariant::RelayNode,
                    detail: ViolationDetail::RelayNode {
                        packet_id: 9,
                        hop_start: 3,
                        got: 0,
                        want: 2,
                    },
                }],
            },
        },
    ];
    let got: Vec<Snap> = cases
        .iter()
        .map(|case| {
            let (mut sim, violations) = run_with_invariants(&flood_line(), 1).expect(case.name);
            if let Some(relay) = case.inject {
                sim.txs.push(inject_relay_tx(2, 1, 9, 2, 3, Some(relay)));
            }
            let stamps: Vec<(u32, u32, u8)> = sim
                .txs
                .iter()
                .filter(|t| t.header.from == n(1))
                .map(|t| {
                    (
                        t.sender.get(),
                        t.header.from.get(),
                        RelayByte::to_wire(t.header.relay_node),
                    )
                })
                .collect();
            let check: Vec<Violation> = if case.inject.is_some() {
                sim.check_invariants(Instant::from_millis(1))
                    .into_iter()
                    .filter(|v| v.invariant == TickInvariant::RelayNode)
                    .collect()
            } else {
                violations
                    .iter()
                    .filter(|v| v.invariant == TickInvariant::RelayNode)
                    .cloned()
                    .collect()
            };
            Snap {
                name: case.name,
                kinds: protocol_kinds(&check),
                stamps,
                violations: check,
            }
        })
        .collect();
    let want: Vec<Snap> = cases.iter().map(|case| case.want.clone()).collect();
    assert_eq!(got, want);
}

fn named_y(next_hop: usize) -> Scenario {
    let mut links = Vec::new();
    links.extend(bidir(0, 1));
    links.extend(bidir(0, 2));
    Scenario {
        nodes: vec![
            node(1, NodeModules::default()),
            node(2, NodeModules::default()),
            node(3, NodeModules::default()),
        ],
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 10_000,
            events: vec![TrafficEvent {
                at_ms: 0,
                from: 0,
                dest: None,
                hop_limit: 3,
                next_hop: Some(next_hop),
                want_ack: false,
                inject: None,
                payload: "named".into(),
            }],
        },
    }
}

fn inject_next_hop_tx(sender: u32, origin: u32, id: u32, next_hop: Option<u8>) -> LoggedTx {
    let mut tx = inject_tx(sender, origin, id, 2, 3);
    tx.header.next_hop = next_hop.and_then(RelayByte::from_wire);
    tx
}

#[test]
fn next_hop_wire_table() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snap {
        name: &'static str,
        kinds: Vec<TickInvariant>,
        relays: Vec<u32>,
        violations: Vec<Violation>,
    }
    struct Case {
        name: &'static str,
        inject: Option<u8>,
        want: Snap,
    }
    let named = n(2).relay_byte().get();
    let cases = [
        Case {
            name: "named_b_only",
            inject: None,
            want: Snap {
                name: "named_b_only",
                kinds: Vec::new(),
                relays: vec![2],
                violations: Vec::new(),
            },
        },
        Case {
            name: "bystander_keeps_named",
            inject: Some(named),
            want: Snap {
                name: "bystander_keeps_named",
                kinds: vec![TickInvariant::NextHop],
                relays: vec![2, 3],
                violations: vec![Violation {
                    at_ms: 1,
                    node: 3,
                    invariant: TickInvariant::NextHop,
                    detail: ViolationDetail::NextHop {
                        packet_id: 9,
                        got: named,
                        want: 3,
                    },
                }],
            },
        },
    ];
    let got: Vec<Snap> = cases
        .iter()
        .map(|case| {
            let (mut sim, violations) = run_with_invariants(&named_y(1), 1).expect(case.name);
            if let Some(next_hop) = case.inject {
                sim.txs.push(inject_next_hop_tx(3, 1, 9, Some(next_hop)));
            }
            let mut relays: Vec<u32> = sim
                .txs
                .iter()
                .filter(|t| t.header.from == n(1) && t.sender != n(1))
                .map(|t| t.sender.get())
                .collect();
            relays.sort_unstable();
            relays.dedup();
            let check: Vec<Violation> = if case.inject.is_some() {
                sim.check_invariants(Instant::from_millis(1))
                    .into_iter()
                    .filter(|v| v.invariant == TickInvariant::NextHop)
                    .collect()
            } else {
                violations
                    .iter()
                    .filter(|v| v.invariant == TickInvariant::NextHop)
                    .cloned()
                    .collect()
            };
            Snap {
                name: case.name,
                kinds: protocol_kinds(&check),
                relays,
                violations: check,
            }
        })
        .collect();
    let want: Vec<Snap> = cases.iter().map(|case| case.want.clone()).collect();
    assert_eq!(got, want);
}

fn inject_ni_tx(at_ms: u64, sender: u32, origin: u32, id: u32, dest: Destination) -> LoggedTx {
    let mut tx = inject_tx(sender, origin, id, 3, 3);
    tx.at = Instant::from_millis(at_ms);
    tx.header.to = dest;
    tx.portnum = Some(PortNum::NODEINFO_APP);
    tx
}

#[test]
fn nodeinfo_interval_wire_table() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snap {
        name: &'static str,
        kinds: Vec<TickInvariant>,
        origin_broadcasts: usize,
        violations: Vec<Violation>,
    }
    struct Case {
        name: &'static str,
        scenario: Scenario,
        inject: bool,
        want: Snap,
    }
    let cases = [
        Case {
            name: "legal_periodic",
            scenario: line(2, ni_only(), 20_000),
            inject: false,
            want: Snap {
                name: "legal_periodic",
                kinds: Vec::new(),
                origin_broadcasts: 8,
                violations: Vec::new(),
            },
        },
        Case {
            name: "too_soon_inject",
            scenario: flood_line(),
            inject: true,
            want: Snap {
                name: "too_soon_inject",
                kinds: vec![TickInvariant::NodeInfoInterval],
                origin_broadcasts: 2,
                violations: vec![Violation {
                    at_ms: 1,
                    node: 1,
                    invariant: TickInvariant::NodeInfoInterval,
                    detail: ViolationDetail::NodeInfoInterval {
                        packet_id: 9,
                        prev_ms: 0,
                        gap_ms: 1,
                        interval_ms: NODEINFO_INTERVAL_MS,
                    },
                }],
            },
        },
    ];
    let got: Vec<Snap> = cases
        .iter()
        .map(|case| {
            let (mut sim, violations) = run_with_invariants(&case.scenario, 1).expect(case.name);
            if case.inject {
                sim.txs
                    .push(inject_ni_tx(0, 1, 1, 8, Destination::BROADCAST));
                sim.txs
                    .push(inject_ni_tx(1, 1, 1, 9, Destination::BROADCAST));
            }
            let now = if case.inject {
                Instant::from_millis(1)
            } else {
                Instant::from_millis(case.scenario.load.duration_ms)
            };
            let check: Vec<Violation> = if case.inject {
                sim.check_invariants(now)
                    .into_iter()
                    .filter(|v| v.invariant == TickInvariant::NodeInfoInterval)
                    .collect()
            } else {
                violations
                    .iter()
                    .filter(|v| v.invariant == TickInvariant::NodeInfoInterval)
                    .cloned()
                    .collect()
            };
            let origin_broadcasts = sim
                .txs
                .iter()
                .filter(|t| {
                    t.at <= now
                        && t.portnum == Some(PortNum::NODEINFO_APP)
                        && t.sender == t.header.from
                        && t.header.to.is_broadcast()
                })
                .count();
            Snap {
                name: case.name,
                kinds: protocol_kinds(&check),
                origin_broadcasts,
                violations: check,
            }
        })
        .collect();
    let want: Vec<Snap> = cases.iter().map(|case| case.want.clone()).collect();
    assert_eq!(got, want);
}

#[test]
fn no_panic_checked_runner() {
    let seeds = [1u32, 7, 99];
    let scenarios = [
        ("line8", line(8, armed(), 60_000)),
        ("cluster8", complete(8, armed(), 60_000)),
        ("star12", star(12, armed(), 60_000)),
    ];
    let mut got = Vec::new();
    for (name, sc) in &scenarios {
        for seed in seeds {
            let (_sim, violations) = run_with_invariants(sc, seed).expect(name);
            let protocol = violations
                .iter()
                .all(|v| v.invariant == TickInvariant::Truncated);
            got.push((*name, seed, protocol));
        }
    }
    let want: Vec<(&str, u32, bool)> = scenarios
        .iter()
        .flat_map(|(name, _)| seeds.iter().map(|seed| (*name, *seed, true)))
        .collect();
    assert_eq!(got, want);
}
