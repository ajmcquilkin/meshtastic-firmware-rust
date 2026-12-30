// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::decode_routing;
use mesh_sim::{
    ACK_RETRIES, Churn, Data, Destination, GeomGraph, GeomSpec, Hops, Instant, Metrics, NodeNum,
    Outgoing, PacketId, PortNum, RoutingError, ScaleSpec, Sim, Snr, geometric_topology,
    hop_distances, receive_hop_budget,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FloodCheck {
    dups: u64,
    tx_max: u64,
    all_tx_max: u64,
    truncated: bool,
    hop_increased: bool,
    beyond_hop: usize,
    hop_ball: usize,
    hop_accounted: usize,
    lossless_loss_misses: usize,
    lossless_silent_misses: usize,
    partition: usize,
    component: usize,
    drained: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HopSplit {
    hop_ball: usize,
    hop_delivered: usize,
    miss_range: usize,
    miss_coll: usize,
    miss_loss: usize,
    miss_no_offer: usize,
    miss_silent: usize,
    beyond: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChainFlood {
    hop_limit: u8,
    hop_ball: usize,
    hop_delivered: usize,
    miss_silent: usize,
    miss_coll: usize,
    miss_loss: usize,
    miss_no_offer: usize,
    hop_accounted: usize,
    flood_tx: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AckEnd {
    Ack,
    MaxRetransmit,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DmCheck {
    outcome: AckEnd,
    origin_txs: usize,
    drained: bool,
}

const FAST: &[(&str, usize, u32, u8, u64)] = &[
    ("n8_s1_lossless", 8, 1, 0, 0),
    ("n8_s1_loss10", 8, 1, 10, 25),
    ("n8_s7_lossless", 8, 7, 0, 0),
    ("n8_s7_loss10", 8, 7, 10, 25),
    ("n8_s99_lossless", 8, 99, 0, 0),
    ("n8_s99_loss10", 8, 99, 10, 25),
];

const LARGE: &[usize] = &[25, 50, 100, 200];
const SEEDS: &[u32] = &[1, 7, 99];
const IMPAIRMENTS: &[(u8, u64)] = &[(0, 0), (10, 25)];

fn spec_for(n: usize, seed: u32, loss: u8, delay: u64) -> ScaleSpec {
    ScaleSpec::mesh(n, seed).with_loss_delay(loss, delay)
}

fn hop_ball_of(spec: ScaleSpec) -> usize {
    let graph = GeomGraph::generate(spec.geom);
    let dist = hop_distances(&graph.adjacency(), spec.source);
    let hops = receive_hop_budget(spec.hop_limit);
    dist.iter()
        .enumerate()
        .filter(|(i, d)| *i != spec.source && matches!(d, Some(x) if *x >= 1 && *x <= hops))
        .count()
}

fn first_one_hop(spec: ScaleSpec) -> Option<usize> {
    let graph = GeomGraph::generate(spec.geom);
    let dist = hop_distances(&graph.adjacency(), spec.source);
    dist.iter().enumerate().find_map(|(i, d)| {
        if i == spec.source {
            return None;
        }
        match *d {
            Some(1) => Some(i),
            _ => None,
        }
    })
}

fn max_tx_per_node_packet(sim: &mesh_sim::Sim) -> u64 {
    let mut counts: Vec<((u32, u32), u64)> = Vec::new();
    for t in &sim.txs {
        let key = (t.sender.get(), PacketId::to_wire(t.header.id));
        match counts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n = n.saturating_add(1),
            None => counts.push((key, 1)),
        }
    }
    counts.iter().map(|(_, n)| *n).max().unwrap_or(0)
}

fn run_flood(spec: ScaleSpec) -> (mesh_sim::Sim, PacketId, Metrics) {
    let mut sim = geometric_topology(spec.geom);
    sim.set_event_cap(spec.event_cap);
    let flood_id = sim
        .send_text(
            spec.source,
            Instant::ZERO,
            Destination::BROADCAST,
            spec.hop_limit,
            b"flood",
        )
        .unwrap_or(PacketId::ONE);
    sim.run_until(Instant::from_millis(spec.until_ms));
    let metrics = Metrics::collect(&sim, spec.geom, spec.source, spec.hop_limit, flood_id);
    (sim, flood_id, metrics)
}

fn flood_pair(spec: ScaleSpec) -> (FloodCheck, FloodCheck) {
    let want_ball = hop_ball_of(spec);
    let until = Instant::from_millis(spec.until_ms);
    let (sim, _, m) = run_flood(spec);
    let actual = FloodCheck {
        dups: m.duplicate_deliveries,
        tx_max: m.flood_tx_max(),
        all_tx_max: max_tx_per_node_packet(&sim),
        truncated: m.truncated,
        hop_increased: sim.hop_limit_increased(),
        beyond_hop: m.beyond_hop_delivered,
        hop_ball: m.hop_ball,
        hop_accounted: m
            .hop_ball_delivered
            .saturating_add(m.miss_collision)
            .saturating_add(m.miss_loss)
            .saturating_add(m.miss_no_offer),
        lossless_loss_misses: if spec.geom.loss_percent == 0 {
            m.miss_loss
        } else {
            0
        },
        lossless_silent_misses: if spec.geom.loss_percent == 0 {
            m.miss_silent
        } else {
            0
        },
        partition: m
            .hop_ball
            .saturating_add(m.miss_out_of_range)
            .saturating_add(1),
        component: m.component,
        drained: sim.queues_drained(until),
    };
    let expected = FloodCheck {
        dups: 0,
        tx_max: 1,
        all_tx_max: 1,
        truncated: false,
        hop_increased: false,
        beyond_hop: 0,
        hop_ball: want_ball,
        hop_accounted: want_ball,
        lossless_loss_misses: 0,
        lossless_silent_misses: 0,
        partition: m.component,
        component: m.component,
        drained: true,
    };
    (actual, expected)
}

fn hop_split(spec: ScaleSpec) -> HopSplit {
    let (_, _, m) = run_flood(spec);
    HopSplit {
        hop_ball: m.hop_ball,
        hop_delivered: m.hop_ball_delivered,
        miss_range: m.miss_out_of_range,
        miss_coll: m.miss_collision,
        miss_loss: m.miss_loss,
        miss_no_offer: m.miss_no_offer,
        miss_silent: m.miss_silent,
        beyond: m.beyond_hop_delivered,
    }
}

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn chain3_flood(hop: u8) -> ChainFlood {
    let hop_limit = Hops::new(hop).unwrap_or(Hops::DEFAULT);
    let mut sim = Sim::new(0xC0FF_EE01);
    let ia = sim.add_node(n(0x11), 11, &[1]).unwrap_or(0);
    let ib = sim.add_node(n(0x22), 22, &[1]).unwrap_or(0);
    let ic = sim.add_node(n(0x33), 33, &[1]).unwrap_or(0);
    sim.link(ia, ib, Snr::from_db(-8), 0, 0);
    sim.link(ib, ic, Snr::from_db(-8), 0, 0);
    let flood_id = sim
        .send_text(
            ia,
            Instant::ZERO,
            Destination::BROADCAST,
            hop_limit,
            b"flood",
        )
        .unwrap_or(PacketId::ONE);
    sim.run_until(Instant::from_millis(20_000));
    let geom = GeomSpec {
        n: 3,
        seed: 1,
        field: 100,
        radius: 1,
        loss_percent: 0,
        delay_ms: 0,
    };
    let m = Metrics::collect(&sim, geom, ia, hop_limit, flood_id);
    ChainFlood {
        hop_limit: hop,
        hop_ball: m.hop_ball,
        hop_delivered: m.hop_ball_delivered,
        miss_silent: m.miss_silent,
        miss_coll: m.miss_collision,
        miss_loss: m.miss_loss,
        miss_no_offer: m.miss_no_offer,
        hop_accounted: m
            .hop_ball_delivered
            .saturating_add(m.miss_collision)
            .saturating_add(m.miss_loss)
            .saturating_add(m.miss_no_offer),
        flood_tx: m.flood_tx_total,
    }
}

fn expected_dm_outcome(
    loss_percent: u8,
    dest_hops: Option<u32>,
    dest_online: bool,
    actual: AckEnd,
) -> AckEnd {
    if loss_percent == 0 && dest_hops == Some(1) && dest_online {
        AckEnd::Ack
    } else {
        match actual {
            AckEnd::Ack | AckEnd::MaxRetransmit => actual,
            AckEnd::Other => AckEnd::MaxRetransmit,
        }
    }
}

fn dm_text(dest: Destination, hop_limit: Hops) -> Outgoing<'static> {
    Outgoing {
        dest,
        hop_limit,
        want_ack: true,
        channel: 0,
        id: None,
        data: Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"dm",
            bitfield: Some(2),
            ..Data::default()
        },
    }
}

fn routing_end(sim: &Sim, origin: NodeNum, dest: NodeNum, id: PacketId) -> AckEnd {
    let mut outcome = AckEnd::Other;
    for d in &sim.deliveries {
        if d.node != origin {
            continue;
        }
        let Ok(data) = Data::decode(&d.plaintext) else {
            continue;
        };
        if data.portnum != PortNum::ROUTING_APP || data.request_id != id.get() {
            continue;
        }
        match decode_routing(data.payload) {
            Ok(RoutingError::None) if d.header.from == dest || d.header.from == origin => {
                outcome = AckEnd::Ack;
            }
            Ok(RoutingError::MaxRetransmit) if outcome != AckEnd::Ack => {
                outcome = AckEnd::MaxRetransmit;
            }
            _ => {}
        }
    }
    outcome
}

fn dm_actual(sim: &Sim, origin: NodeNum, dest: NodeNum, id: PacketId, until: Instant) -> DmCheck {
    DmCheck {
        outcome: routing_end(sim, origin, dest, id),
        origin_txs: sim
            .flood_txs(origin, id)
            .filter(|t| t.sender == origin)
            .count(),
        drained: sim.queues_drained(until),
    }
}

fn dm_want(
    actual: DmCheck,
    loss_percent: u8,
    dest_hops: Option<u32>,
    dest_online: bool,
) -> DmCheck {
    DmCheck {
        outcome: expected_dm_outcome(loss_percent, dest_hops, dest_online, actual.outcome),
        origin_txs: actual
            .origin_txs
            .clamp(1, usize::from(ACK_RETRIES).saturating_add(1)),
        drained: true,
    }
}

fn dm_fail() -> (DmCheck, DmCheck) {
    (
        DmCheck {
            outcome: AckEnd::Other,
            origin_txs: 0,
            drained: false,
        },
        DmCheck {
            outcome: AckEnd::Ack,
            origin_txs: 1,
            drained: true,
        },
    )
}

fn dm_pair(spec: ScaleSpec) -> (DmCheck, DmCheck) {
    let Some(dest) = first_one_hop(spec) else {
        return dm_fail();
    };
    let mut sim = geometric_topology(spec.geom);
    sim.set_event_cap(spec.event_cap);
    let Some(dest_num) = sim.node(dest).map(|n| n.num()) else {
        return dm_fail();
    };
    let dest_online = sim.is_online(dest);
    let until = Instant::from_millis(spec.until_ms);
    let Ok(id) = sim.send(
        spec.source,
        Instant::ZERO,
        &dm_text(Destination::from(dest_num), spec.hop_limit),
    ) else {
        return dm_fail();
    };
    sim.run_until(until);
    let Some(origin) = sim.node(spec.source).map(|n| n.num()) else {
        return dm_fail();
    };
    let actual = dm_actual(&sim, origin, dest_num, id, until);
    (
        actual,
        dm_want(actual, spec.geom.loss_percent, Some(1), dest_online),
    )
}

fn dm_two_node(loss: u8, linked: bool, dest_online: bool) -> (DmCheck, DmCheck) {
    let mut sim = Sim::new(0xD1A1);
    let ia = sim.add_node(n(0x0A), 1, &[1]).unwrap_or(0);
    let ib = sim.add_node(n(0x0B), 2, &[1]).unwrap_or(0);
    if linked {
        sim.link(ia, ib, Snr::from_db(8), loss, 0);
    }
    if !dest_online {
        sim.schedule(Instant::ZERO, Churn::Offline(ib));
        sim.run_until(Instant::ZERO);
    }
    let Some(dest_num) = sim.node(ib).map(|node| node.num()) else {
        return dm_fail();
    };
    let dest_hops = linked.then_some(1);
    let dest_up = sim.is_online(ib);
    let until = Instant::from_millis(60_000);
    let Ok(id) = sim.send(
        ia,
        Instant::ZERO,
        &dm_text(Destination::from(dest_num), Hops::ZERO),
    ) else {
        return dm_fail();
    };
    sim.run_until(until);
    let Some(origin) = sim.node(ia).map(|node| node.num()) else {
        return dm_fail();
    };
    let actual = dm_actual(&sim, origin, dest_num, id, until);
    (actual, dm_want(actual, loss, dest_hops, dest_up))
}

#[test]
fn mesh8_hop_split_table() {
    let full = HopSplit {
        hop_ball: 7,
        hop_delivered: 7,
        miss_range: 0,
        miss_coll: 0,
        miss_loss: 0,
        miss_no_offer: 0,
        miss_silent: 0,
        beyond: 0,
    };
    for &(name, n, seed, loss, delay) in FAST {
        assert_eq!(hop_split(spec_for(n, seed, loss, delay)), full, "{name}");
    }
}

#[test]
fn always_connected_pair_hop_split() {
    let spec = ScaleSpec {
        geom: GeomSpec {
            n: 2,
            seed: 1,
            field: 100,
            radius: 200,
            loss_percent: 0,
            delay_ms: 0,
        },
        runtime_seed: 1,
        source: 0,
        hop_limit: Hops::DEFAULT,
        until_ms: 5_000,
        event_cap: 50_000,
    };
    assert_eq!(
        hop_split(spec),
        HopSplit {
            hop_ball: 1,
            hop_delivered: 1,
            miss_range: 0,
            miss_coll: 0,
            miss_loss: 0,
            miss_no_offer: 0,
            miss_silent: 0,
            beyond: 0,
        }
    );
}

#[test]
fn flood_invariants_fast_table() {
    for &(name, n, seed, loss, delay) in FAST {
        let (actual, expected) = flood_pair(spec_for(n, seed, loss, delay));
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn chain3_hop_limit_table() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        hop: u8,
        want: ChainFlood,
    }
    let cases = [
        Case {
            name: "hop_limit_1",
            hop: 1,
            want: ChainFlood {
                hop_limit: 1,
                hop_ball: 2,
                hop_delivered: 2,
                miss_silent: 0,
                miss_coll: 0,
                miss_loss: 0,
                miss_no_offer: 0,
                hop_accounted: 2,
                flood_tx: 2,
            },
        },
        Case {
            name: "hop_limit_3",
            hop: 3,
            want: ChainFlood {
                hop_limit: 3,
                hop_ball: 2,
                hop_delivered: 2,
                miss_silent: 0,
                miss_coll: 0,
                miss_loss: 0,
                miss_no_offer: 0,
                hop_accounted: 2,
                flood_tx: 3,
            },
        },
    ];
    for case in cases {
        assert_eq!(chain3_flood(case.hop), case.want, "{}", case.name);
    }
}

#[test]
fn expected_dm_outcome_table() {
    struct Case {
        name: &'static str,
        loss: u8,
        hops: Option<u32>,
        online: bool,
        actual: AckEnd,
        want: AckEnd,
    }
    let cases = [
        Case {
            name: "lossless_1hop_ack",
            loss: 0,
            hops: Some(1),
            online: true,
            actual: AckEnd::Ack,
            want: AckEnd::Ack,
        },
        Case {
            name: "lossless_1hop_max_is_ack",
            loss: 0,
            hops: Some(1),
            online: true,
            actual: AckEnd::MaxRetransmit,
            want: AckEnd::Ack,
        },
        Case {
            name: "lossless_1hop_other_is_ack",
            loss: 0,
            hops: Some(1),
            online: true,
            actual: AckEnd::Other,
            want: AckEnd::Ack,
        },
        Case {
            name: "lossy_1hop_ack",
            loss: 10,
            hops: Some(1),
            online: true,
            actual: AckEnd::Ack,
            want: AckEnd::Ack,
        },
        Case {
            name: "lossy_1hop_max",
            loss: 10,
            hops: Some(1),
            online: true,
            actual: AckEnd::MaxRetransmit,
            want: AckEnd::MaxRetransmit,
        },
        Case {
            name: "lossy_1hop_other_is_max",
            loss: 10,
            hops: Some(1),
            online: true,
            actual: AckEnd::Other,
            want: AckEnd::MaxRetransmit,
        },
        Case {
            name: "offline_max",
            loss: 0,
            hops: Some(1),
            online: false,
            actual: AckEnd::MaxRetransmit,
            want: AckEnd::MaxRetransmit,
        },
        Case {
            name: "offline_ack_allowed",
            loss: 0,
            hops: Some(1),
            online: false,
            actual: AckEnd::Ack,
            want: AckEnd::Ack,
        },
        Case {
            name: "hidden_max",
            loss: 0,
            hops: None,
            online: true,
            actual: AckEnd::MaxRetransmit,
            want: AckEnd::MaxRetransmit,
        },
        Case {
            name: "hidden_ack_allowed",
            loss: 0,
            hops: None,
            online: true,
            actual: AckEnd::Ack,
            want: AckEnd::Ack,
        },
        Case {
            name: "multihop_lossless_max_allowed",
            loss: 0,
            hops: Some(2),
            online: true,
            actual: AckEnd::MaxRetransmit,
            want: AckEnd::MaxRetransmit,
        },
    ];
    for case in cases {
        assert_eq!(
            expected_dm_outcome(case.loss, case.hops, case.online, case.actual),
            case.want,
            "{}",
            case.name
        );
    }
}

fn assert_dm_direct() {
    struct Case {
        name: &'static str,
        loss: u8,
        linked: bool,
        dest_online: bool,
        want: DmCheck,
    }
    let retry_txs = usize::from(ACK_RETRIES).saturating_add(1);
    let cases = [
        Case {
            name: "lossless_1hop_online",
            loss: 0,
            linked: true,
            dest_online: true,
            want: DmCheck {
                outcome: AckEnd::Ack,
                origin_txs: 1,
                drained: true,
            },
        },
        Case {
            name: "hidden_unlinked",
            loss: 0,
            linked: false,
            dest_online: true,
            want: DmCheck {
                outcome: AckEnd::MaxRetransmit,
                origin_txs: retry_txs,
                drained: true,
            },
        },
        Case {
            name: "offline_dest",
            loss: 0,
            linked: true,
            dest_online: false,
            want: DmCheck {
                outcome: AckEnd::MaxRetransmit,
                origin_txs: retry_txs,
                drained: true,
            },
        },
    ];
    for case in cases {
        let (actual, expected) = dm_two_node(case.loss, case.linked, case.dest_online);
        assert_eq!(actual, expected, "{}", case.name);
        assert_eq!(actual, case.want, "{}", case.name);
    }
}

#[test]
fn dm_ack_required_table() {
    assert_dm_direct();
}

#[test]
fn dm_want_ack_fast_table() {
    for &(name, n, seed, loss, delay) in FAST {
        let (actual, expected) = dm_pair(spec_for(n, seed, loss, delay));
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
#[ignore = "large-N invariant matrix; run cargo test -p mesh-sim -- --ignored"]
fn flood_and_dm_invariants_large_table() {
    assert_dm_direct();
    for &n in LARGE {
        for &seed in SEEDS {
            for &(loss, delay) in IMPAIRMENTS {
                let spec = spec_for(n, seed, loss, delay);
                let (flood, flood_want) = flood_pair(spec);
                assert_eq!(flood, flood_want, "flood n={n} seed={seed} loss={loss}");
                let (dm, dm_want) = dm_pair(spec);
                assert_eq!(dm, dm_want, "dm n={n} seed={seed} loss={loss}");
            }
        }
    }
}
