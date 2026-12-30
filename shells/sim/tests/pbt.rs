// SPDX-License-Identifier: MIT OR Apache-2.0
use std::fs;
use std::path::PathBuf;

use mesh_sim::{
    ChurnEvent, ChurnOp, CorpusCase, GenSpec, HarshClass, LoadSchedule, NodeModules, Recipe,
    Scenario, ScenarioLink, ScenarioNode, TickInvariant, TrafficEvent, Xy, generate,
    generate_with_recipe, protocol_kinds, run_with_invariants, shrink,
};

const PR_GEN_SEEDS: [u32; 4] = [1, 7, 13, 19];
const PR_RUNTIME_SEED: u32 = 1;
const SWEEP_RUNTIME_SEEDS: [u32; 3] = [1, 7, 99];

fn indices_ok(scenario: &Scenario) -> bool {
    let n = scenario.nodes.len();
    let mut ids = Vec::new();
    for node in &scenario.nodes {
        if node.id == 0 || ids.contains(&node.id) {
            return false;
        }
        ids.push(node.id);
    }
    let in_range = |i: usize| i < n;
    for link in &scenario.links {
        if link.src == link.dst || !in_range(link.src) || !in_range(link.dst) {
            return false;
        }
    }
    for event in &scenario.churn {
        let ok = match event.op {
            ChurnOp::Offline { node } | ChurnOp::Online { node } => in_range(node),
            ChurnOp::LinkUp { src, dst, .. }
            | ChurnOp::LinkDown { src, dst }
            | ChurnOp::LinkUpdate { src, dst, .. } => src != dst && in_range(src) && in_range(dst),
        };
        if !ok {
            return false;
        }
    }
    for event in &scenario.load.events {
        if !in_range(event.from) {
            return false;
        }
        if let Some(dest) = event.dest {
            let dest_id = scenario.nodes.get(dest).map(|n| n.id).unwrap_or(0);
            if !in_range(dest) || dest == event.from || dest_id == 1 {
                return false;
            }
        }
        if let Some(next) = event.next_hop
            && !in_range(next)
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mix {
    directed: bool,
    churn: bool,
    modules: bool,
    loss: bool,
    delay: bool,
    traffic: bool,
}

fn mix_of(scenario: &Scenario) -> Mix {
    let mut reverse = std::collections::BTreeSet::new();
    for link in &scenario.links {
        reverse.insert((link.dst, link.src));
    }
    let directed = scenario
        .links
        .iter()
        .any(|l| !reverse.contains(&(l.src, l.dst)));
    Mix {
        directed,
        churn: !scenario.churn.is_empty(),
        modules: scenario.nodes.iter().any(|n| n.modules.needs_boot()),
        loss: scenario.links.iter().any(|l| l.loss_percent > 0)
            || scenario.churn.iter().any(|e| match e.op {
                ChurnOp::LinkUp { loss_percent, .. } | ChurnOp::LinkUpdate { loss_percent, .. } => {
                    loss_percent > 0
                }
                _ => false,
            }),
        delay: scenario.links.iter().any(|l| l.delay_ms > 0),
        traffic: !scenario.load.events.is_empty(),
    }
}

#[test]
fn generated_scenarios_are_valid_diverse_and_stable() {
    let seeds: [u32; 16] = [1, 7, 13, 19, 27, 31, 37, 43, 49, 53, 61, 67, 73, 79, 87, 97];
    let got: Vec<(u32, bool, bool, Scenario)> = seeds
        .iter()
        .map(|seed| {
            let a = generate(*seed, GenSpec::pr());
            let b = generate(*seed, GenSpec::pr());
            let json = a.to_json().expect("json");
            let round = Scenario::from_json(&json).expect("parse");
            (*seed, indices_ok(&a) && a == b && a == round, a != b, a)
        })
        .collect();
    let random: Vec<Scenario> = seeds
        .iter()
        .map(|seed| generate_with_recipe(*seed, GenSpec::pr(), Recipe::Random))
        .collect();
    let flags = Mix {
        directed: random.iter().any(|s| mix_of(s).directed),
        churn: random.iter().any(|s| mix_of(s).churn),
        modules: random.iter().any(|s| mix_of(s).modules),
        loss: random.iter().any(|s| mix_of(s).loss),
        delay: random.iter().any(|s| mix_of(s).delay),
        traffic: random.iter().any(|s| mix_of(s).traffic),
    };
    let want_rows: Vec<(u32, bool, bool, Scenario)> = got
        .iter()
        .map(|(seed, _, _, sc)| (*seed, true, false, sc.clone()))
        .collect();
    assert_eq!(got, want_rows);
    assert_eq!(
        flags,
        Mix {
            directed: true,
            churn: true,
            modules: true,
            loss: true,
            delay: true,
            traffic: true,
        }
    );
}

#[test]
fn generate_with_recipe_covers_harsh_classes() {
    let got = Recipe::ALL
        .iter()
        .fold(HarshClass::default(), |acc, recipe| {
            let spec = if *recipe == Recipe::Star {
                GenSpec::sweep()
            } else {
                GenSpec::pr()
            };
            let sc = generate_with_recipe(1, spec, *recipe);
            let class = HarshClass::detect(&sc);
            HarshClass {
                star_over_cap: acc.star_over_cap || class.star_over_cap,
                named_next_hop: acc.named_next_hop || class.named_next_hop,
                want_ack_1hop: acc.want_ack_1hop || class.want_ack_1hop,
                expire_window: acc.expire_window || class.expire_window,
                partition_heal: acc.partition_heal || class.partition_heal,
                asymmetric: acc.asymmetric || class.asymmetric,
                adversarial: acc.adversarial || class.adversarial,
                no_gps: acc.no_gps || class.no_gps,
                hop1_chain: acc.hop1_chain || class.hop1_chain,
            }
        });
    assert_eq!(
        got,
        HarshClass {
            star_over_cap: true,
            named_next_hop: true,
            want_ack_1hop: true,
            expire_window: true,
            partition_heal: true,
            asymmetric: true,
            adversarial: true,
            no_gps: true,
            hop1_chain: true,
        }
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SweepRow {
    gen_seed: u32,
    runtime_seed: u32,
    kinds: Vec<TickInvariant>,
}

fn protocol_row(gen_seed: u32, runtime_seed: u32, spec: GenSpec) -> Option<SweepRow> {
    let scenario = generate(gen_seed, spec);
    let (_, vs) = run_with_invariants(&scenario, runtime_seed).ok()?;
    Some(SweepRow {
        gen_seed,
        runtime_seed,
        kinds: protocol_kinds(&vs),
    })
}

#[test]
fn pr_generated_budget_holds_invariants() {
    let got: Vec<SweepRow> = PR_GEN_SEEDS
        .iter()
        .map(|seed| protocol_row(*seed, PR_RUNTIME_SEED, GenSpec::pr()).unwrap())
        .collect();
    let want: Vec<SweepRow> = PR_GEN_SEEDS
        .iter()
        .map(|seed| SweepRow {
            gen_seed: *seed,
            runtime_seed: PR_RUNTIME_SEED,
            kinds: Vec::new(),
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
#[ignore]
fn sweep_generated_invariants() {
    let gen_seeds: Vec<u32> = (0..50).map(|i| i * 2 + 1).collect();
    let mut got = Vec::new();
    for gen_seed in &gen_seeds {
        let scenario = generate(*gen_seed, GenSpec::sweep());
        for runtime_seed in SWEEP_RUNTIME_SEEDS {
            let kinds = protocol_kinds(
                &run_with_invariants(&scenario, runtime_seed)
                    .expect("sweep run")
                    .1,
            );
            if !kinds.is_empty() {
                let (shrunk, shrunk_seed) = shrink(scenario.clone(), runtime_seed);
                got.push((
                    SweepRow {
                        gen_seed: *gen_seed,
                        runtime_seed,
                        kinds: kinds.clone(),
                    },
                    CorpusCase::capture(shrunk, shrunk_seed).ok().map(|c| {
                        (
                            c.runtime_seed,
                            c.expect.clone(),
                            c.scenario.nodes.len(),
                            c.scenario.links.len(),
                            c.scenario.churn.len(),
                            c.scenario.load.duration_ms,
                        )
                    }),
                ));
            }
        }
    }
    assert_eq!(
        got,
        Vec::<(
            SweepRow,
            Option<(u32, Vec<TickInvariant>, usize, usize, usize, u64)>
        )>::new()
    );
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

fn node(id: u32, modules: NodeModules, x: u32) -> ScenarioNode {
    ScenarioNode {
        id,
        position: Some(Xy { x, y: 0 }),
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

fn bidir(a: usize, b: usize) -> [ScenarioLink; 2] {
    [link(a, b, 8, 0, 0), link(b, a, 8, 0, 0)]
}

fn line4_modules() -> Scenario {
    let mut links = Vec::new();
    for i in 0..3 {
        links.extend(bidir(i, i + 1));
    }
    Scenario {
        nodes: (0..4)
            .map(|i: u32| node(i.saturating_add(1), armed(), i.saturating_mul(10)))
            .collect(),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 30_000,
            events: Vec::new(),
        },
    }
}

fn directed_loss() -> Scenario {
    Scenario {
        nodes: vec![node(1, armed(), 0), node(2, armed(), 10)],
        links: vec![link(0, 1, 8, 10, 25)],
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
                payload: "flood".into(),
            }],
        },
    }
}

fn churn_line() -> Scenario {
    let mut links = Vec::new();
    links.extend(bidir(0, 1));
    links.extend(bidir(1, 2));
    Scenario {
        nodes: vec![
            node(1, armed(), 0),
            node(2, armed(), 10),
            node(3, armed(), 20),
        ],
        links,
        churn: vec![
            ChurnEvent {
                at_ms: 20_000,
                op: ChurnOp::LinkDown { src: 1, dst: 2 },
            },
            ChurnEvent {
                at_ms: 20_000,
                op: ChurnOp::LinkDown { src: 2, dst: 1 },
            },
            ChurnEvent {
                at_ms: 25_000,
                op: ChurnOp::Offline { node: 2 },
            },
        ],
        load: LoadSchedule {
            duration_ms: 40_000,
            events: Vec::new(),
        },
    }
}

fn star_asym() -> Scenario {
    let mut links = Vec::new();
    for leaf in 1..6 {
        links.push(link(0, leaf, 8, 0, 0));
    }
    Scenario {
        nodes: (0..6)
            .map(|i: u32| node(i.saturating_add(1), armed(), i.saturating_mul(10)))
            .collect(),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 30_000,
            events: Vec::new(),
        },
    }
}

fn idle_pair() -> Scenario {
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
        links: vec![link(0, 1, 8, 10, 0), link(1, 0, 8, 10, 0)],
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

fn curated_corpus() -> [(&'static str, Scenario, u32); 6] {
    [
        ("line4-modules.json", line4_modules(), 1),
        ("directed-loss.json", directed_loss(), 7),
        ("churn-line.json", churn_line(), 1),
        ("star-asym.json", star_asym(), 1),
        ("idle-pair.json", idle_pair(), 1),
        ("generated-s1.json", generate(1, GenSpec::pr()), 1),
    ]
}

#[test]
fn curated_builders_hold_invariants() {
    let got: Vec<(&str, Vec<TickInvariant>, bool)> = curated_corpus()
        .iter()
        .map(|(name, sc, seed)| {
            let (sim, vs) = run_with_invariants(sc, *seed).expect(name);
            (*name, protocol_kinds(&vs), sim.truncated())
        })
        .collect();
    let want: Vec<(&str, Vec<TickInvariant>, bool)> = curated_corpus()
        .iter()
        .map(|(name, _, _)| (*name, Vec::new(), false))
        .collect();
    assert_eq!(got, want);
}

#[test]
#[ignore]
fn emit_corpus_files() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    fs::create_dir_all(&dir).expect("corpus dir");
    for (name, scenario, seed) in curated_corpus() {
        let case = CorpusCase::capture(scenario, seed).expect(name);
        let json = case.to_json_pretty().expect(name);
        fs::write(dir.join(name), format!("{json}\n")).expect(name);
    }
}
