// SPDX-License-Identifier: MIT OR Apache-2.0
use std::fs;
use std::path::PathBuf;

use mesh_sim::{
    BREAK_SEEDS_FULL, COMPARE_SEEDS, ChurnEvent, ChurnOp, Destination, GeomSpec, Hops, Instant,
    LoadSchedule, MAX_NEIGHBORS, NodeModules, Scenario, ScenarioLink, ScenarioNode, SendError, Sim,
    TickInvariant, TrafficEvent, Xy, max_age_ms, protocol_kinds, run_with_invariants,
};

const SAMPLE_DIR: &str = "tests/scenarios";
const PR_NI50_SEEDS: [u32; 1] = [1];
const AIRTIME_SAMPLE: &str = "airtime-load.json";
const AIRTIME_PAYLOAD: &str = "airtime-load-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";

fn sample_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(SAMPLE_DIR)
        .join(name)
}

fn load_sample(name: &str) -> Option<Scenario> {
    let json = fs::read_to_string(sample_path(name)).ok()?;
    Scenario::from_json(&json).ok()
}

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

fn frequent() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: Some(5),
        telemetry_interval_secs: Some(5),
        nodeinfo_interval_secs: Some(5),
    }
}

fn ni_focus() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: None,
        telemetry_interval_secs: None,
        nodeinfo_interval_secs: Some(5),
    }
}

fn expire_modules() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: None,
        telemetry_interval_secs: None,
        nodeinfo_interval_secs: None,
    }
}

fn node(id: u32, modules: NodeModules, x: u32, y: u32) -> ScenarioNode {
    ScenarioNode {
        id,
        position: Some(Xy { x, y }),
        modules,
    }
}

fn link(src: usize, dst: usize, snr_db: i8, loss_percent: u8, delay_ms: u64) -> ScenarioLink {
    ScenarioLink {
        src,
        dst,
        snr_db,
        rssi: 0,
        loss_percent,
        delay_ms,
    }
}

fn bidir(a: usize, b: usize, snr_db: i8) -> [ScenarioLink; 2] {
    [link(a, b, snr_db, 0, 0), link(b, a, snr_db, 0, 0)]
}

fn id_at(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1)
}

fn nodes(n: usize, modules: NodeModules, stride: u32) -> Vec<ScenarioNode> {
    (0..n)
        .map(|i| node(id_at(i), modules, id_at(i).saturating_mul(stride), 0))
        .collect()
}

fn line_links(n: usize, snr_db: i8) -> Vec<ScenarioLink> {
    let mut links = Vec::new();
    for i in 0..n.saturating_sub(1) {
        links.extend(bidir(i, i.saturating_add(1), snr_db));
    }
    links
}

fn complete_links(n: usize, snr_db: i8) -> Vec<ScenarioLink> {
    let mut links = Vec::new();
    for src in 0..n {
        for dst in 0..n {
            if src != dst {
                links.push(link(src, dst, snr_db, 0, 0));
            }
        }
    }
    links
}

fn flood(at_ms: u64, from: usize, payload: &str) -> TrafficEvent {
    flood_hops(at_ms, from, 3, payload)
}

fn flood_hops(at_ms: u64, from: usize, hop_limit: u8, payload: &str) -> TrafficEvent {
    TrafficEvent {
        at_ms,
        from,
        dest: None,
        hop_limit,
        next_hop: None,
        want_ack: false,
        inject: None,
        payload: payload.into(),
    }
}

fn airtime_modules() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        ..NodeModules::default()
    }
}

fn airtime_events() -> Vec<TrafficEvent> {
    let mut events = Vec::new();
    let mut t = 0u64;
    let mut from = 0usize;
    while t < 60_000 {
        events.push(flood_hops(t, from, 0, AIRTIME_PAYLOAD));
        t = t.saturating_add(2_250);
        from = usize::from(from == 0);
    }
    events
}

fn airtime_load() -> Scenario {
    Scenario {
        nodes: nodes(2, airtime_modules(), 5),
        links: complete_links(2, 8),
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 60_000,
            events: airtime_events(),
        },
    }
}

fn named(at_ms: u64, from: usize, next_hop: usize, payload: &str) -> TrafficEvent {
    TrafficEvent {
        at_ms,
        from,
        dest: None,
        hop_limit: 3,
        next_hop: Some(next_hop),
        want_ack: false,
        inject: None,
        payload: payload.into(),
    }
}

fn line() -> Scenario {
    Scenario {
        nodes: nodes(8, armed(), 10),
        links: line_links(8, 8),
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 60_000,
            events: Vec::new(),
        },
    }
}

fn dense() -> Scenario {
    Scenario {
        nodes: nodes(8, armed(), 5),
        links: complete_links(8, 8),
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 60_000,
            events: vec![flood(0, 0, "a"), flood(2_000, 3, "b"), flood(4_000, 7, "c")],
        },
    }
}

fn sf() -> Scenario {
    let coords = [
        (50, 95),
        (15, 88),
        (85, 88),
        (8, 12),
        (18, 10),
        (12, 22),
        (22, 18),
        (78, 12),
        (88, 10),
        (82, 22),
        (92, 18),
        (35, 50),
        (65, 52),
    ];
    let nodes: Vec<ScenarioNode> = coords
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| node(id_at(i), armed(), x, y))
        .collect();
    let mut links = Vec::new();
    for (a, b) in [(0usize, 1usize), (0, 2), (1, 2)] {
        links.extend(bidir(a, b, 12));
    }
    for src in 3usize..7 {
        for dst in (src.saturating_add(1))..7 {
            links.extend(bidir(src, dst, 8));
        }
    }
    for src in 7usize..11 {
        for dst in (src.saturating_add(1))..11 {
            links.extend(bidir(src, dst, 8));
        }
    }
    for v in 3..7 {
        links.push(link(0, v, 8, 0, 0));
        links.push(link(v, 0, 4, 0, 0));
        links.push(link(1, v, 8, 0, 0));
        links.push(link(v, 1, 4, 0, 0));
    }
    for v in 7..11 {
        links.push(link(0, v, 8, 0, 0));
        links.push(link(v, 0, 4, 0, 0));
        links.push(link(2, v, 8, 0, 0));
        links.push(link(v, 2, 4, 0, 0));
    }
    links.extend(bidir(1, 11, 4));
    links.push(link(0, 11, 8, 0, 0));
    links.push(link(2, 12, 8, 0, 0));
    links.push(link(12, 2, 0, 10, 25));
    links.push(link(11, 12, 4, 0, 0));
    Scenario {
        nodes,
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 60_000,
            events: Vec::new(),
        },
    }
}

fn churn() -> Scenario {
    Scenario {
        nodes: nodes(8, armed(), 10),
        links: line_links(8, 8),
        churn: vec![
            ChurnEvent {
                at_ms: 40_000,
                op: ChurnOp::LinkDown { src: 3, dst: 4 },
            },
            ChurnEvent {
                at_ms: 40_000,
                op: ChurnOp::LinkDown { src: 4, dst: 3 },
            },
            ChurnEvent {
                at_ms: 45_000,
                op: ChurnOp::Offline { node: 7 },
            },
            ChurnEvent {
                at_ms: 65_000,
                op: ChurnOp::LinkUp {
                    src: 3,
                    dst: 4,
                    snr_db: 8,
                    rssi: 0,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            },
            ChurnEvent {
                at_ms: 65_000,
                op: ChurnOp::LinkUp {
                    src: 4,
                    dst: 3,
                    snr_db: 8,
                    rssi: 0,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            },
            ChurnEvent {
                at_ms: 70_000,
                op: ChurnOp::Online { node: 7 },
            },
        ],
        load: LoadSchedule {
            duration_ms: 90_000,
            events: Vec::new(),
        },
    }
}

fn churn_expire() -> Scenario {
    let modules = expire_modules();
    let interval_secs = modules.neighbor_info_interval_secs.unwrap_or(0);
    let unlink_ms: u64 = 50_000;
    let duration_ms = unlink_ms.saturating_add(max_age_ms(interval_secs).saturating_add(5_000));
    Scenario {
        nodes: nodes(2, modules, 10),
        links: line_links(2, 8),
        churn: vec![
            ChurnEvent {
                at_ms: unlink_ms,
                op: ChurnOp::LinkDown { src: 0, dst: 1 },
            },
            ChurnEvent {
                at_ms: unlink_ms,
                op: ChurnOp::LinkDown { src: 1, dst: 0 },
            },
            ChurnEvent {
                at_ms: unlink_ms,
                op: ChurnOp::Offline { node: 1 },
            },
        ],
        load: LoadSchedule {
            duration_ms,
            events: Vec::new(),
        },
    }
}

fn arm_mesh(n: usize, modules: NodeModules, duration_ms: u64) -> Scenario {
    let mut scenario = Scenario::from_geom_spec(GeomSpec::mesh(n, 1, 6));
    for node in &mut scenario.nodes {
        node.modules = modules;
    }
    scenario.load.duration_ms = duration_ms;
    scenario
}

fn ni25() -> Scenario {
    arm_mesh(25, ni_focus(), 60_000)
}

fn ni50() -> Scenario {
    arm_mesh(50, ni_focus(), 60_000)
}

fn nodeinfo_frequent() -> Scenario {
    Scenario {
        nodes: nodes(8, frequent(), 10),
        links: line_links(8, 8),
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 45_000,
            events: vec![
                flood(0, 0, "a"),
                flood(8_000, 3, "b"),
                flood(16_000, 7, "c"),
            ],
        },
    }
}

fn named_next_hop() -> Scenario {
    let mut links = Vec::new();
    links.extend(bidir(0, 1, 8));
    links.extend(bidir(0, 2, 8));
    Scenario {
        nodes: vec![
            node(1, NodeModules::default(), 0, 0),
            node(2, NodeModules::default(), 10, 0),
            node(3, NodeModules::default(), 20, 0),
        ],
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 10_000,
            events: vec![named(0, 0, 1, "named")],
        },
    }
}

fn named_y(next_hop: Option<usize>) -> Scenario {
    let mut scenario = named_next_hop();
    if let Some(event) = scenario.load.events.first_mut() {
        event.next_hop = next_hop;
    }
    scenario
}

fn samples() -> [(&'static str, Scenario); 10] {
    [
        ("line.json", line()),
        ("dense.json", dense()),
        ("sf.json", sf()),
        ("churn.json", churn()),
        ("churn-expire.json", churn_expire()),
        ("ni25.json", ni25()),
        ("ni50.json", ni50()),
        ("nodeinfo-frequent.json", nodeinfo_frequent()),
        ("named-next-hop.json", named_next_hop()),
        (AIRTIME_SAMPLE, airtime_load()),
    ]
}

fn pr_seeds(name: &str) -> &'static [u32] {
    if name == "ni50.json" {
        &PR_NI50_SEEDS
    } else {
        &COMPARE_SEEDS
    }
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
        let us = id_at(i);
        !nums.contains(&us)
    })
}

fn within_cap(neighbors: &[Vec<u32>]) -> bool {
    neighbors.iter().all(|nums| nums.len() <= MAX_NEIGHBORS)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MeshSnap {
    name: &'static str,
    seed: u32,
    kinds: Vec<TickInvariant>,
    no_self: bool,
    within_cap: bool,
    neighbors: Option<Vec<Vec<u32>>>,
    next_hop_relays: Vec<u32>,
}

fn pin_expire_neighbors(name: &str) -> bool {
    name == "churn-expire.json"
}

fn want_expire_neighbors(name: &str) -> Option<Vec<Vec<u32>>> {
    pin_expire_neighbors(name).then_some(vec![vec![], vec![1]])
}

fn origin_relays(sim: &Sim, origin: u32) -> Vec<u32> {
    let mut senders: Vec<u32> = sim
        .txs
        .iter()
        .filter(|t| t.header.from.get() == origin && t.sender.get() != origin)
        .map(|t| t.sender.get())
        .collect();
    senders.sort_unstable();
    senders.dedup();
    senders
}

fn next_hop_relays(sim: &Sim, scenario: &Scenario) -> Vec<u32> {
    let mut senders = Vec::new();
    for event in &scenario.load.events {
        let Some(_) = event.next_hop else {
            continue;
        };
        let Some(origin) = scenario.nodes.get(event.from).map(|n| n.id) else {
            continue;
        };
        senders.extend(origin_relays(sim, origin));
    }
    senders.sort_unstable();
    senders.dedup();
    senders
}

fn mesh_snap(name: &'static str, seed: u32, scenario: &Scenario) -> Option<MeshSnap> {
    let (sim, violations) = run_with_invariants(scenario, seed).ok()?;
    let neighbors = neighbor_nums(&sim);
    Some(MeshSnap {
        name,
        seed,
        kinds: protocol_kinds(&violations),
        no_self: no_self(&neighbors),
        within_cap: within_cap(&neighbors),
        neighbors: pin_expire_neighbors(name).then_some(neighbors),
        next_hop_relays: next_hop_relays(&sim, scenario),
    })
}

fn want_relays(name: &str) -> Vec<u32> {
    if name == "named-next-hop.json" {
        vec![2]
    } else {
        Vec::new()
    }
}

fn want_kinds(name: &str, seed: u32) -> Vec<TickInvariant> {
    match (name, seed) {
        ("ni25.json", 7 | 99 | 256) => vec![TickInvariant::AirtimeBudget],
        _ => Vec::new(),
    }
}

fn want_snap(name: &'static str, seed: u32) -> MeshSnap {
    MeshSnap {
        name,
        seed,
        kinds: want_kinds(name, seed),
        no_self: true,
        within_cap: true,
        neighbors: want_expire_neighbors(name),
        next_hop_relays: want_relays(name),
    }
}

#[test]
fn named_next_hop_only_named_relays() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snap {
        name: &'static str,
        relays: Vec<u32>,
        kinds: Vec<TickInvariant>,
    }
    struct Case {
        name: &'static str,
        next_hop: Option<usize>,
        want: Snap,
    }
    let cases = [
        Case {
            name: "flood",
            next_hop: None,
            want: Snap {
                name: "flood",
                relays: vec![2, 3],
                kinds: Vec::new(),
            },
        },
        Case {
            name: "named_b",
            next_hop: Some(1),
            want: Snap {
                name: "named_b",
                relays: vec![2],
                kinds: Vec::new(),
            },
        },
        Case {
            name: "named_c",
            next_hop: Some(2),
            want: Snap {
                name: "named_c",
                relays: vec![3],
                kinds: Vec::new(),
            },
        },
    ];
    let got: Vec<Snap> = cases
        .iter()
        .map(|case| {
            let (sim, violations) =
                run_with_invariants(&named_y(case.next_hop), 1).expect(case.name);
            Snap {
                name: case.name,
                relays: origin_relays(&sim, 1),
                kinds: protocol_kinds(&violations),
            }
        })
        .collect();
    let want: Vec<Snap> = cases.iter().map(|case| case.want.clone()).collect();
    assert_eq!(got, want);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GateSnap {
    seed: u32,
    sent: u32,
    airtime: u32,
    queue_full: u32,
}

fn airtime_load_gate(seed: u32) -> GateSnap {
    let scenario = airtime_load();
    let mut sim = Sim::from_scenario(&scenario, seed);
    let mut events = scenario.load.events.clone();
    events.sort_by_key(|e| e.at_ms);
    let mut sent = 0u32;
    let mut airtime = 0u32;
    let mut queue_full = 0u32;
    for event in &events {
        let at = Instant::from_millis(event.at_ms);
        if at > Instant::ZERO {
            sim.run_until(at);
        }
        let hop_limit = Hops::new(event.hop_limit).unwrap_or(Hops::DEFAULT);
        match sim.send_text(
            event.from,
            at,
            Destination::BROADCAST,
            hop_limit,
            event.payload.as_bytes(),
        ) {
            Ok(_) => sent = sent.saturating_add(1),
            Err(SendError::Airtime) => airtime = airtime.saturating_add(1),
            Err(SendError::QueueFull) => queue_full = queue_full.saturating_add(1),
            Err(_) => {}
        }
    }
    GateSnap {
        seed,
        sent,
        airtime,
        queue_full,
    }
}

#[test]
fn airtime_load_stays_under_budget() {
    let scenario = airtime_load();
    let got: Vec<MeshSnap> = COMPARE_SEEDS
        .iter()
        .map(|seed| mesh_snap(AIRTIME_SAMPLE, *seed, &scenario).unwrap())
        .collect();
    let want: Vec<MeshSnap> = COMPARE_SEEDS
        .iter()
        .map(|seed| want_snap(AIRTIME_SAMPLE, *seed))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn airtime_load_hits_originate_gate() {
    let got: Vec<GateSnap> = COMPARE_SEEDS
        .iter()
        .copied()
        .map(airtime_load_gate)
        .collect();
    let want = [
        GateSnap {
            seed: 1,
            sent: 13,
            airtime: 14,
            queue_full: 0,
        },
        GateSnap {
            seed: 7,
            sent: 13,
            airtime: 14,
            queue_full: 0,
        },
        GateSnap {
            seed: 99,
            sent: 14,
            airtime: 13,
            queue_full: 0,
        },
    ];
    assert_eq!(got, want);
}

#[test]
fn sample_json_matches_builders() {
    let got: Vec<(&str, Scenario)> = samples()
        .iter()
        .map(|(name, _)| (*name, load_sample(name).unwrap()))
        .collect();
    let want: Vec<(&str, Scenario)> = samples().into_iter().collect();
    assert_eq!(got, want);
}

#[test]
fn pr_sample_meshes_hold_invariants() {
    let got: Vec<MeshSnap> = samples()
        .iter()
        .flat_map(|(name, scenario)| {
            pr_seeds(name)
                .iter()
                .map(|seed| mesh_snap(name, *seed, scenario).unwrap())
        })
        .collect();
    let want: Vec<MeshSnap> = samples()
        .iter()
        .flat_map(|(name, _)| pr_seeds(name).iter().map(|seed| want_snap(name, *seed)))
        .collect();
    assert_eq!(got, want);
}

#[test]
#[ignore]
fn nightly_sample_meshes_hold_invariants() {
    let got: Vec<MeshSnap> = samples()
        .iter()
        .flat_map(|(name, scenario)| {
            BREAK_SEEDS_FULL
                .iter()
                .map(|seed| mesh_snap(name, *seed, scenario).unwrap())
        })
        .collect();
    let want: Vec<MeshSnap> = samples()
        .iter()
        .flat_map(|(name, _)| BREAK_SEEDS_FULL.iter().map(|seed| want_snap(name, *seed)))
        .collect();
    assert_eq!(got, want);
}

#[test]
#[ignore]
fn emit_sample_files() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(SAMPLE_DIR);
    fs::create_dir_all(&dir).expect("sample dir");
    for (name, scenario) in samples() {
        let json = scenario.to_json_pretty().expect(name);
        fs::write(sample_path(name), format!("{json}\n")).expect(name);
    }
}
