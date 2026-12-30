// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    ChurnEvent, ChurnOp, EventLogHash, GeomSpec, LoadSchedule, NodeModules, Scenario, ScenarioLink,
    ScenarioNode, Sim, Snr, TrafficEvent, Xy, run_scenario,
};

const PAIR_JSON: &str = include_str!("scenarios/pair.json");
const KITCHEN_JSON: &str = include_str!("scenarios/kitchen-sink.json");

fn kitchen_sink() -> Scenario {
    Scenario {
        nodes: vec![
            ScenarioNode {
                id: 1,
                position: Some(Xy { x: 0, y: 0 }),
                modules: NodeModules {
                    hop_limit: Some(3),
                    tx_enabled: true,
                    neighbor_info_interval_secs: Some(5),
                    position_interval_secs: Some(10),
                    telemetry_interval_secs: Some(30),
                    nodeinfo_interval_secs: Some(15),
                },
            },
            ScenarioNode {
                id: 2,
                position: None,
                modules: NodeModules::default(),
            },
        ],
        links: vec![ScenarioLink {
            src: 0,
            dst: 1,
            snr_db: 8,
            rssi: -80,
            loss_percent: 10,
            delay_ms: 25,
        }],
        churn: vec![
            ChurnEvent {
                at_ms: 1000,
                op: ChurnOp::Offline { node: 1 },
            },
            ChurnEvent {
                at_ms: 2000,
                op: ChurnOp::Online { node: 1 },
            },
            ChurnEvent {
                at_ms: 3000,
                op: ChurnOp::LinkDown { src: 0, dst: 1 },
            },
            ChurnEvent {
                at_ms: 4000,
                op: ChurnOp::LinkUp {
                    src: 1,
                    dst: 0,
                    snr_db: 4,
                    rssi: -90,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            },
            ChurnEvent {
                at_ms: 5000,
                op: ChurnOp::LinkUpdate {
                    src: 1,
                    dst: 0,
                    snr_db: 6,
                    rssi: -70,
                    loss_percent: 5,
                    delay_ms: 10,
                },
            },
        ],
        load: LoadSchedule {
            duration_ms: 20_000,
            events: vec![
                TrafficEvent {
                    at_ms: 0,
                    from: 0,
                    dest: None,
                    hop_limit: 3,
                    next_hop: None,
                    want_ack: false,
                    inject: None,
                    payload: "flood".into(),
                },
                TrafficEvent {
                    at_ms: 1500,
                    from: 0,
                    dest: Some(1),
                    hop_limit: 0,
                    next_hop: None,
                    want_ack: false,
                    inject: None,
                    payload: "dm".into(),
                },
            ],
        },
    }
}

fn pair() -> Scenario {
    Scenario {
        nodes: vec![
            ScenarioNode {
                id: 1,
                position: Some(Xy { x: 0, y: 0 }),
                modules: NodeModules::default(),
            },
            ScenarioNode {
                id: 2,
                position: Some(Xy { x: 10, y: 0 }),
                modules: NodeModules::default(),
            },
        ],
        links: vec![ScenarioLink {
            src: 0,
            dst: 1,
            snr_db: 8,
            rssi: -80,
            loss_percent: 10,
            delay_ms: 0,
        }],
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

fn seeded_flood(seed: u32, n: usize, payload: &str, duration_ms: u64) -> Scenario {
    let mut scenario = Scenario::from_seed(seed, n);
    scenario.load = LoadSchedule {
        duration_ms,
        events: vec![TrafficEvent {
            at_ms: 0,
            from: 0,
            dest: None,
            hop_limit: 3,
            next_hop: None,
            want_ack: false,
            inject: None,
            payload: payload.into(),
        }],
    };
    scenario
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Topo {
    ids: Vec<u32>,
    links: Vec<(usize, usize, Snr, u8, u64)>,
    online: Vec<bool>,
}

fn topo(sim: &Sim) -> Topo {
    let n = sim.node_count();
    let ids = (0..n)
        .map(|i| sim.node(i).map(|node| node.num().get()).unwrap_or(0))
        .collect();
    let mut links = Vec::new();
    for src in 0..n {
        for link in sim.neighbors(src) {
            links.push((src, link.peer, link.snr, link.loss_percent, link.delay_ms));
        }
    }
    let online = (0..n).map(|i| sim.is_online(i)).collect();
    Topo { ids, links, online }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RoundTrip {
    name: &'static str,
    json: Option<&'static str>,
}

#[test]
fn scenario_json_round_trip_equals_value() {
    let cases = [
        RoundTrip {
            name: "empty",
            json: Some("{}"),
        },
        RoundTrip {
            name: "pair",
            json: Some(PAIR_JSON),
        },
        RoundTrip {
            name: "kitchen_sink",
            json: Some(KITCHEN_JSON),
        },
        RoundTrip {
            name: "from_seed_n4",
            json: None,
        },
    ];
    let values = [
        Scenario::default(),
        pair(),
        kitchen_sink(),
        Scenario::from_seed(42, 4),
    ];
    let got: Vec<(&str, Scenario, Scenario, Scenario)> = cases
        .iter()
        .zip(values)
        .map(|(case, want)| {
            let from_file = match case.json {
                Some(json) => Scenario::from_json(json).expect(case.name),
                None => want.clone(),
            };
            let round = Scenario::from_json(&want.to_json().expect(case.name)).expect(case.name);
            (case.name, from_file, round, want)
        })
        .collect();
    let want: Vec<(&str, Scenario, Scenario, Scenario)> = cases
        .iter()
        .zip(got.iter().map(|c| c.3.clone()))
        .map(|(case, want)| (case.name, want.clone(), want.clone(), want))
        .collect();
    assert_eq!(got, want);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RunPin {
    name: &'static str,
    runtime_seed: u32,
    digest: EventLogHash,
}

#[test]
fn same_scenario_runtime_seed_is_bit_identical() {
    let pins = [
        RunPin {
            name: "pair_s1",
            runtime_seed: 1,
            digest: EventLogHash::from_u64(0x8684_cdfe_aa6f_a776),
        },
        RunPin {
            name: "pair_s99",
            runtime_seed: 99,
            digest: EventLogHash::from_u64(0x0db6_a366_fbc2_81f9),
        },
        RunPin {
            name: "kitchen_s7",
            runtime_seed: 7,
            digest: EventLogHash::from_u64(0xe391_14be_23ca_36ff),
        },
        RunPin {
            name: "legacy_n8_deadbeef",
            runtime_seed: 0xDEAD_BEEF,
            digest: EventLogHash::from_u64(0x5945_d863_5c45_8e96),
        },
    ];
    let scenarios = [
        pair(),
        pair(),
        kitchen_sink(),
        seeded_flood(0xDEAD_BEEF, 8, "rnd", 30_000),
    ];
    let got: Vec<(&str, EventLogHash, EventLogHash)> = pins
        .iter()
        .zip(scenarios)
        .map(|(pin, sc)| {
            let once = run_scenario(&sc, pin.runtime_seed)
                .expect(pin.name)
                .event_log_hash();
            let twice = run_scenario(&sc, pin.runtime_seed)
                .expect(pin.name)
                .event_log_hash();
            (pin.name, once, twice)
        })
        .collect();
    let want: Vec<(&str, EventLogHash, EventLogHash)> = pins
        .iter()
        .map(|pin| (pin.name, pin.digest, pin.digest))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn runtime_seed_changes_hash_not_topology() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        seed_a: u32,
        seed_b: u32,
    }
    let cases = [
        Case {
            name: "pair_loss",
            seed_a: 1,
            seed_b: 99,
        },
        Case {
            name: "kitchen",
            seed_a: 7,
            seed_b: 13,
        },
        Case {
            name: "from_seed_n8",
            seed_a: 1,
            seed_b: 7,
        },
    ];
    let scenarios = [pair(), kitchen_sink(), seeded_flood(42, 8, "rnd", 30_000)];
    let got: Vec<(&str, bool, bool, Topo, Topo)> = cases
        .iter()
        .zip(scenarios)
        .map(|(case, sc)| {
            let a = run_scenario(&sc, case.seed_a).expect(case.name);
            let b = run_scenario(&sc, case.seed_b).expect(case.name);
            (
                case.name,
                a.event_log_hash() == b.event_log_hash(),
                topo(&a) == topo(&b),
                topo(&a),
                topo(&b),
            )
        })
        .collect();
    let want: Vec<(&str, bool, bool, Topo, Topo)> = got
        .iter()
        .map(|(name, _, _, t, _)| (*name, false, true, t.clone(), t.clone()))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn from_geom_runtime_seed_matches_legacy_construction() {
    let spec = GeomSpec::legacy(0xDEAD_BEEF, 8);
    let graph = mesh_sim::GeomGraph::generate(spec);
    let from_geom = Sim::from_geom(&graph);
    let from_scenario = Sim::from_scenario(&Scenario::from_graph(&graph), spec.seed);
    assert_eq!(topo(&from_geom), topo(&from_scenario));
}
