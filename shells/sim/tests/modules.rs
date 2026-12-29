// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    EventLogHash, LoadSchedule, LocSource, ModuleState, NeighborSnap, NodeModules, PortNum,
    SavedPosition, Scenario, ScenarioLink, ScenarioNode, Sim, Xy, run_scenario,
};

const MODULES_JSON: &str = include_str!("scenarios/modules.json");

const MODULE_PORTS: [PortNum; 4] = [
    PortNum::POSITION_APP,
    PortNum::NODEINFO_APP,
    PortNum::TELEMETRY_APP,
    PortNum::NEIGHBORINFO_APP,
];

fn armed() -> NodeModules {
    NodeModules {
        hop_limit: None,
        tx_enabled: true,
        neighbor_info_interval_secs: Some(5),
        position_interval_secs: Some(10),
        telemetry_interval_secs: Some(30),
        nodeinfo_interval_secs: Some(15),
    }
}

fn modules_scenario() -> Scenario {
    Scenario {
        nodes: vec![
            ScenarioNode {
                id: 1,
                position: Some(Xy { x: 0, y: 0 }),
                modules: NodeModules {
                    hop_limit: Some(3),
                    ..armed()
                },
            },
            ScenarioNode {
                id: 2,
                position: Some(Xy { x: 10, y: 0 }),
                modules: armed(),
            },
            ScenarioNode {
                id: 3,
                position: Some(Xy { x: 20, y: 0 }),
                modules: armed(),
            },
        ],
        links: vec![
            ScenarioLink {
                src: 0,
                dst: 1,
                snr_db: 8,
                rssi: 0,
                loss_percent: 0,
                delay_ms: 0,
            },
            ScenarioLink {
                src: 1,
                dst: 0,
                snr_db: 8,
                rssi: 0,
                loss_percent: 0,
                delay_ms: 0,
            },
            ScenarioLink {
                src: 1,
                dst: 2,
                snr_db: 8,
                rssi: 0,
                loss_percent: 0,
                delay_ms: 0,
            },
            ScenarioLink {
                src: 2,
                dst: 1,
                snr_db: 8,
                rssi: 0,
                loss_percent: 0,
                delay_ms: 0,
            },
        ],
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 60_000,
            events: Vec::new(),
        },
    }
}

fn unique_sorted(mut ports: Vec<PortNum>) -> Vec<PortNum> {
    ports.retain(|p| MODULE_PORTS.contains(p));
    ports.sort_by_key(|p| p.as_u32());
    ports.dedup();
    ports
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

fn saved_xy(x: u32, y: u32) -> SavedPosition {
    SavedPosition {
        latitude_i: i32::try_from(x).unwrap_or(i32::MAX).saturating_add(1),
        longitude_i: i32::try_from(y).unwrap_or(i32::MAX).saturating_add(1),
        altitude: None,
        precision_bits: 13,
        location_source: LocSource::MANUAL,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModuleOutcome {
    tx: Vec<PortNum>,
    rx: Vec<PortNum>,
    neighbors: Vec<Vec<u32>>,
    positions: Vec<Option<SavedPosition>>,
    hashes: (EventLogHash, EventLogHash),
}

#[test]
fn scenario_modules_json_round_trip() {
    let want = modules_scenario();
    let from_file = Scenario::from_json(MODULES_JSON).expect("json");
    let round = Scenario::from_json(&want.to_json().expect("ser")).expect("round");
    assert_eq!((from_file, round), (want.clone(), want));
}

#[test]
fn armed_modules_emit_receive_and_fill_neighbor_tables() {
    let pins = [(
        "line3_s1",
        1u32,
        EventLogHash::from_u64(0x9061_f73f_a78d_8f94),
        vec![vec![2], vec![1, 3], vec![2]],
        vec![
            Some(saved_xy(0, 0)),
            Some(saved_xy(10, 0)),
            Some(saved_xy(20, 0)),
        ],
    )];
    let want_ports = MODULE_PORTS.to_vec();
    let got: Vec<(&str, ModuleOutcome)> = pins
        .iter()
        .map(|(name, seed, _, _, _)| {
            let sc = modules_scenario();
            let once = run_scenario(&sc, *seed).expect(name);
            let twice = run_scenario(&sc, *seed).expect(name);
            (
                *name,
                ModuleOutcome {
                    tx: unique_sorted(once.tx_portnums()),
                    rx: unique_sorted(once.rx_portnums()),
                    neighbors: neighbor_nums(&once),
                    positions: (0..once.node_count())
                        .map(|i| once.module_state(i).and_then(|s| s.position))
                        .collect(),
                    hashes: (once.event_log_hash(), twice.event_log_hash()),
                },
            )
        })
        .collect();
    let want: Vec<(&str, ModuleOutcome)> = pins
        .iter()
        .map(|(name, _, digest, neighbors, positions)| {
            (
                *name,
                ModuleOutcome {
                    tx: want_ports.clone(),
                    rx: want_ports.clone(),
                    neighbors: neighbors.clone(),
                    positions: positions.clone(),
                    hashes: (*digest, *digest),
                },
            )
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn module_state_matches_node_neighbors() {
    let sim = run_scenario(&modules_scenario(), 1).expect("run");
    let got: Vec<Option<ModuleState>> =
        (0..sim.node_count()).map(|i| sim.module_state(i)).collect();
    let from_table: Vec<Option<Vec<NeighborSnap>>> = (0..sim.node_count())
        .map(|i| {
            sim.neighbor_table(i).map(|table| {
                table
                    .entries()
                    .map(|e| NeighborSnap {
                        num: e.num.get(),
                        last_heard_ms: e.last_heard.as_millis(),
                        snr_quarter_db: e.snr.quarter_db(),
                        interval_secs: e.interval_secs,
                    })
                    .collect()
            })
        })
        .collect();
    let state_neighbors: Vec<Option<Vec<NeighborSnap>>> = got
        .iter()
        .map(|s| s.as_ref().map(|m| m.neighbors.clone()))
        .collect();
    assert_eq!(state_neighbors, from_table);
    assert!(got.iter().all(|s| s.is_some()));
}
