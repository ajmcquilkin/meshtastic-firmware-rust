// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_router::Rng;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::invariants::{TickInvariant, run_with_invariants};
use crate::rng::XorShift32;
use crate::scenario::{
    ChurnEvent, ChurnOp, LoadSchedule, NodeModules, Scenario, ScenarioLink, ScenarioNode,
    TrafficEvent, Xy,
};
use crate::{SendError, Sim};

const SNR_DB: [i8; 5] = [-4, 0, 4, 8, 12];
const LOSS_PERCENT: [u8; 3] = [0, 10, 25];
const DELAY_MS: [u64; 3] = [0, 25, 50];
const INTERVAL_SECS: [u32; 4] = [5, 10, 15, 30];
const DURATION_MS: [u64; 4] = [15_000, 20_000, 30_000, 45_000];
const HOP_LIMITS: [u8; 3] = [1, 3, 7];
const RSSI: [i16; 3] = [0, -80, -90];
const SHRINK_DURATIONS: [u64; 9] = [30_000, 20_000, 15_000, 10_000, 5_000, 2_000, 1_000, 500, 0];
const SHRINK_SEEDS: [u32; 4] = [1, 7, 13, 99];
const PR_MAX_NODES: usize = 8;
const SWEEP_MAX_NODES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenSpec {
    pub min_nodes: usize,
    pub max_nodes: usize,
    pub max_churn: usize,
    pub max_traffic: usize,
    pub min_duration_ms: u64,
    pub max_duration_ms: u64,
}

impl GenSpec {
    pub const fn pr() -> Self {
        Self {
            min_nodes: 2,
            max_nodes: PR_MAX_NODES,
            max_churn: 4,
            max_traffic: 2,
            min_duration_ms: 15_000,
            max_duration_ms: 30_000,
        }
    }

    pub const fn sweep() -> Self {
        Self {
            min_nodes: 2,
            max_nodes: SWEEP_MAX_NODES,
            max_churn: 6,
            max_traffic: 3,
            min_duration_ms: 15_000,
            max_duration_ms: 45_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorpusCase {
    pub runtime_seed: u32,
    #[serde(with = "digest_hex")]
    pub digest: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect: Vec<TickInvariant>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    pub scenario: Scenario,
}

fn is_false(v: &bool) -> bool {
    !*v
}

mod digest_hex {
    use super::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        format!("0x{v:016x}").serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let s = String::deserialize(deserializer)?;
        let digits = s.strip_prefix("0x").unwrap_or(s.as_str());
        u64::from_str_radix(digits, 16).map_err(serde::de::Error::custom)
    }
}

impl CorpusCase {
    pub fn capture(scenario: Scenario, runtime_seed: u32) -> Result<Self, SendError> {
        let (sim, violations) = run_with_invariants(&scenario, runtime_seed)?;
        Ok(Self::from_sim(&scenario, runtime_seed, &sim, &violations))
    }

    pub fn from_sim(
        scenario: &Scenario,
        runtime_seed: u32,
        sim: &Sim,
        violations: &[crate::Violation],
    ) -> Self {
        Self {
            runtime_seed,
            digest: sim.event_log_hash().as_u64(),
            expect: protocol_kinds(violations),
            truncated: sim.truncated(),
            scenario: scenario.clone(),
        }
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

pub fn protocol_kinds(violations: &[crate::Violation]) -> Vec<TickInvariant> {
    let mut out = Vec::new();
    for v in violations {
        if v.invariant == TickInvariant::Truncated {
            continue;
        }
        if !out.contains(&v.invariant) {
            out.push(v.invariant);
        }
    }
    out
}

struct GenRng(XorShift32);

impl GenRng {
    fn new(seed: u32) -> Self {
        Self(XorShift32::new(seed))
    }

    fn u32(&mut self) -> u32 {
        self.0.next_u32()
    }

    fn below(&mut self, n: u32) -> u32 {
        if n == 0 { 0 } else { self.u32() % n }
    }

    fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    fn pick_idx(&mut self, len: usize) -> usize {
        let n = u32::try_from(len).unwrap_or(0);
        if n == 0 {
            return 0;
        }
        usize::try_from(self.below(n)).unwrap_or(0)
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        items.get(self.pick_idx(items.len()))
    }

    fn usize_incl(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        let span = hi.saturating_sub(lo).saturating_add(1);
        lo.saturating_add(self.pick_idx(span))
    }
}

fn pick_copy<T: Copy>(rng: &mut GenRng, items: &[T], fallback: T) -> T {
    rng.pick(items).copied().unwrap_or(fallback)
}

fn node_id(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX).saturating_add(2)
}

fn interval(rng: &mut GenRng) -> Option<u32> {
    if rng.chance(35) {
        None
    } else {
        Some(pick_copy(rng, &INTERVAL_SECS, 5))
    }
}

fn gen_modules(rng: &mut GenRng) -> NodeModules {
    let mix = rng.below(6);
    if mix == 0 {
        return NodeModules::default();
    }
    if mix == 1 {
        return NodeModules {
            hop_limit: Some(3),
            tx_enabled: true,
            neighbor_info_interval_secs: Some(5),
            position_interval_secs: None,
            telemetry_interval_secs: None,
            nodeinfo_interval_secs: Some(15),
        };
    }
    if mix == 2 {
        return NodeModules {
            hop_limit: Some(3),
            tx_enabled: true,
            neighbor_info_interval_secs: Some(5),
            position_interval_secs: Some(10),
            telemetry_interval_secs: Some(30),
            nodeinfo_interval_secs: Some(15),
        };
    }
    NodeModules {
        hop_limit: rng.chance(40).then(|| pick_copy(rng, &HOP_LIMITS, 3)),
        tx_enabled: rng.chance(75),
        neighbor_info_interval_secs: interval(rng),
        position_interval_secs: interval(rng),
        telemetry_interval_secs: interval(rng),
        nodeinfo_interval_secs: interval(rng),
    }
}

fn gen_link(rng: &mut GenRng, src: usize, dst: usize) -> ScenarioLink {
    ScenarioLink {
        src,
        dst,
        snr_db: pick_copy(rng, &SNR_DB, 8),
        rssi: pick_copy(rng, &RSSI, 0),
        loss_percent: pick_copy(rng, &LOSS_PERCENT, 0),
        delay_ms: pick_copy(rng, &DELAY_MS, 0),
    }
}

fn has_link(links: &[ScenarioLink], src: usize, dst: usize) -> bool {
    links.iter().any(|l| l.src == src && l.dst == dst)
}

fn gen_links(rng: &mut GenRng, n: usize) -> Vec<ScenarioLink> {
    let mut links = Vec::new();
    if n < 2 {
        return links;
    }
    let max_directed = n.saturating_mul(n.saturating_sub(1));
    let want = rng.usize_incl(1, max_directed.min(n.saturating_mul(3)));
    let mut guard = 0usize;
    while links.len() < want && guard < max_directed.saturating_mul(4) {
        guard = guard.saturating_add(1);
        let src = rng.pick_idx(n);
        let dst = rng.pick_idx(n);
        if src == dst || has_link(&links, src, dst) {
            continue;
        }
        let link = gen_link(rng, src, dst);
        links.push(link);
        if rng.chance(55) && !has_link(&links, dst, src) {
            links.push(gen_link(rng, dst, src));
        }
    }
    if links.is_empty() {
        links.push(gen_link(rng, 0, 1));
    }
    links
}

fn gen_churn(
    rng: &mut GenRng,
    n: usize,
    links: &[ScenarioLink],
    duration_ms: u64,
    max_churn: usize,
) -> Vec<ChurnEvent> {
    if n == 0 || duration_ms == 0 || max_churn == 0 {
        return Vec::new();
    }
    let count = rng.pick_idx(max_churn.saturating_add(1));
    let mut out = Vec::new();
    for _ in 0..count {
        let at_ms = rng.below(u32::try_from(duration_ms).unwrap_or(u32::MAX).max(1));
        let at_ms = u64::from(at_ms);
        let kind = rng.below(5);
        let node = rng.pick_idx(n);
        let src = rng.pick_idx(n);
        let mut dst = rng.pick_idx(n);
        if dst == src {
            dst = src.saturating_add(1) % n;
        }
        if dst == src {
            continue;
        }
        let op = if kind == 0 {
            ChurnOp::Offline { node }
        } else if kind == 1 {
            ChurnOp::Online { node }
        } else if kind == 2 {
            match rng.pick(links).copied() {
                Some(link) => ChurnOp::LinkDown {
                    src: link.src,
                    dst: link.dst,
                },
                None => ChurnOp::LinkDown { src, dst },
            }
        } else if kind == 3 {
            let made = gen_link(rng, src, dst);
            ChurnOp::LinkUp {
                src: made.src,
                dst: made.dst,
                snr_db: made.snr_db,
                rssi: made.rssi,
                loss_percent: made.loss_percent,
                delay_ms: made.delay_ms,
            }
        } else {
            let made = gen_link(rng, src, dst);
            ChurnOp::LinkUpdate {
                src: made.src,
                dst: made.dst,
                snr_db: made.snr_db,
                rssi: made.rssi,
                loss_percent: made.loss_percent,
                delay_ms: made.delay_ms,
            }
        };
        out.push(ChurnEvent { at_ms, op });
    }
    out.sort_by_key(|e| e.at_ms);
    out
}

fn gen_load(rng: &mut GenRng, n: usize, spec: GenSpec) -> LoadSchedule {
    let mut duration_ms = pick_copy(rng, &DURATION_MS, 20_000);
    duration_ms = duration_ms.clamp(spec.min_duration_ms, spec.max_duration_ms);
    let traffic_n = rng.pick_idx(spec.max_traffic.saturating_add(1));
    let mut events = Vec::new();
    for i in 0..traffic_n {
        if n == 0 {
            break;
        }
        let from = rng.pick_idx(n);
        let dest = if rng.chance(40) && n > 1 {
            let mut d = rng.pick_idx(n);
            if d == from {
                d = from.saturating_add(1) % n;
            }
            if d == from { None } else { Some(d) }
        } else {
            None
        };
        let at_ms = if i == 0 {
            0
        } else {
            u64::from(rng.below(u32::try_from(duration_ms.saturating_div(2).max(1)).unwrap_or(1)))
        };
        events.push(TrafficEvent {
            at_ms,
            from,
            dest,
            hop_limit: pick_copy(rng, &HOP_LIMITS, 3),
            next_hop: None,
            payload: if dest.is_some() {
                "dm".into()
            } else {
                "flood".into()
            },
        });
    }
    LoadSchedule {
        duration_ms,
        events,
    }
}

pub fn generate(seed: u32, spec: GenSpec) -> Scenario {
    let mut rng = GenRng::new(seed);
    let min_n = spec.min_nodes.max(1);
    let max_n = spec.max_nodes.max(min_n);
    let n = rng.usize_incl(min_n, max_n);
    let mut nodes = Vec::with_capacity(n);
    for i in 0..n {
        let position = rng.chance(60).then_some(Xy {
            x: node_id(i).saturating_mul(10),
            y: rng.below(40),
        });
        nodes.push(ScenarioNode {
            id: node_id(i),
            position,
            modules: gen_modules(&mut rng),
        });
    }
    let links = gen_links(&mut rng, n);
    let load = gen_load(&mut rng, n, spec);
    let churn = gen_churn(&mut rng, n, &links, load.duration_ms, spec.max_churn);
    Scenario {
        nodes,
        links,
        churn,
        load,
    }
}

fn remap_idx(i: usize, dropped: usize) -> Option<usize> {
    if i == dropped {
        None
    } else if i > dropped {
        Some(i.saturating_sub(1))
    } else {
        Some(i)
    }
}

fn map_op(op: ChurnOp, dropped: usize) -> Option<ChurnOp> {
    match op {
        ChurnOp::Offline { node } => Some(ChurnOp::Offline {
            node: remap_idx(node, dropped)?,
        }),
        ChurnOp::Online { node } => Some(ChurnOp::Online {
            node: remap_idx(node, dropped)?,
        }),
        ChurnOp::LinkUp {
            src,
            dst,
            snr_db,
            rssi,
            loss_percent,
            delay_ms,
        } => Some(ChurnOp::LinkUp {
            src: remap_idx(src, dropped)?,
            dst: remap_idx(dst, dropped)?,
            snr_db,
            rssi,
            loss_percent,
            delay_ms,
        }),
        ChurnOp::LinkDown { src, dst } => Some(ChurnOp::LinkDown {
            src: remap_idx(src, dropped)?,
            dst: remap_idx(dst, dropped)?,
        }),
        ChurnOp::LinkUpdate {
            src,
            dst,
            snr_db,
            rssi,
            loss_percent,
            delay_ms,
        } => Some(ChurnOp::LinkUpdate {
            src: remap_idx(src, dropped)?,
            dst: remap_idx(dst, dropped)?,
            snr_db,
            rssi,
            loss_percent,
            delay_ms,
        }),
    }
}

pub(crate) fn drop_node(scenario: &Scenario, idx: usize) -> Scenario {
    if idx >= scenario.nodes.len() {
        return scenario.clone();
    }
    let nodes: Vec<ScenarioNode> = scenario
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != idx)
        .map(|(_, n)| n.clone())
        .collect();
    let links: Vec<ScenarioLink> = scenario
        .links
        .iter()
        .filter_map(|l| {
            Some(ScenarioLink {
                src: remap_idx(l.src, idx)?,
                dst: remap_idx(l.dst, idx)?,
                snr_db: l.snr_db,
                rssi: l.rssi,
                loss_percent: l.loss_percent,
                delay_ms: l.delay_ms,
            })
        })
        .collect();
    let churn: Vec<ChurnEvent> = scenario
        .churn
        .iter()
        .filter_map(|e| {
            Some(ChurnEvent {
                at_ms: e.at_ms,
                op: map_op(e.op, idx)?,
            })
        })
        .collect();
    let events: Vec<TrafficEvent> = scenario
        .load
        .events
        .iter()
        .filter_map(|e| {
            let dest = match e.dest {
                None => None,
                Some(d) => Some(remap_idx(d, idx)?),
            };
            let next_hop = match e.next_hop {
                None => None,
                Some(n) => Some(remap_idx(n, idx)?),
            };
            Some(TrafficEvent {
                at_ms: e.at_ms,
                from: remap_idx(e.from, idx)?,
                dest,
                hop_limit: e.hop_limit,
                next_hop,
                payload: e.payload.clone(),
            })
        })
        .collect();
    Scenario {
        nodes,
        links,
        churn,
        load: LoadSchedule {
            duration_ms: scenario.load.duration_ms,
            events,
        },
    }
}

fn drop_at<T: Clone>(items: &[T], idx: usize) -> Vec<T> {
    items
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != idx)
        .map(|(_, v)| v.clone())
        .collect()
}

fn clamp_time(scenario: &Scenario, duration_ms: u64) -> Scenario {
    let mut next = scenario.clone();
    next.load.duration_ms = duration_ms;
    next.load.events.retain(|e| e.at_ms <= duration_ms);
    next.churn.retain(|e| e.at_ms <= duration_ms);
    next
}

fn drop_link(scenario: &Scenario, idx: usize) -> Scenario {
    let mut next = scenario.clone();
    next.links = drop_at(&scenario.links, idx);
    next
}

fn drop_churn(scenario: &Scenario, idx: usize) -> Scenario {
    let mut next = scenario.clone();
    next.churn = drop_at(&scenario.churn, idx);
    next
}

fn drop_traffic(scenario: &Scenario, idx: usize) -> Scenario {
    let mut next = scenario.clone();
    next.load.events = drop_at(&scenario.load.events, idx);
    next
}

fn map_modules(scenario: &Scenario, f: impl Fn(NodeModules) -> NodeModules) -> Scenario {
    let mut next = scenario.clone();
    for node in &mut next.nodes {
        node.modules = f(node.modules);
    }
    next
}

fn set_node_modules(scenario: &Scenario, idx: usize, modules: NodeModules) -> Scenario {
    let mut next = scenario.clone();
    if let Some(node) = next.nodes.get_mut(idx) {
        node.modules = modules;
    }
    next
}

fn simplify_link(link: ScenarioLink, field: u8) -> ScenarioLink {
    let mut next = link;
    if field == 0 {
        next.loss_percent = 0;
    } else if field == 1 {
        next.delay_ms = 0;
    } else if field == 2 {
        next.rssi = 0;
    } else {
        next.snr_db = 8;
    }
    next
}

fn still_violates(scenario: &Scenario, runtime_seed: u32, want: &[TickInvariant]) -> bool {
    if want.is_empty() {
        return false;
    }
    match run_with_invariants(scenario, runtime_seed) {
        Ok((_, vs)) => {
            let got = protocol_kinds(&vs);
            want.iter().any(|w| got.contains(w))
        }
        Err(_) => false,
    }
}

pub fn shrink_with<F>(scenario: Scenario, runtime_seed: u32, mut keep: F) -> (Scenario, u32)
where
    F: FnMut(&Scenario, u32) -> bool,
{
    if !keep(&scenario, runtime_seed) {
        return (scenario, runtime_seed);
    }
    let mut cur = scenario;
    let mut seed = runtime_seed;
    loop {
        let mut progressed = false;
        let traffic_n = cur.load.events.len();
        for i in (0..traffic_n).rev() {
            let cand = drop_traffic(&cur, i);
            if cand != cur && keep(&cand, seed) {
                cur = cand;
                progressed = true;
            }
        }
        let churn_n = cur.churn.len();
        for i in (0..churn_n).rev() {
            let cand = drop_churn(&cur, i);
            if cand != cur && keep(&cand, seed) {
                cur = cand;
                progressed = true;
            }
        }
        let link_n = cur.links.len();
        for i in (0..link_n).rev() {
            let cand = drop_link(&cur, i);
            if cand != cur && keep(&cand, seed) {
                cur = cand;
                progressed = true;
            }
        }
        let node_n = cur.nodes.len();
        if node_n > 1 {
            for i in (0..node_n).rev() {
                let cand = drop_node(&cur, i);
                if cand != cur && keep(&cand, seed) {
                    cur = cand;
                    progressed = true;
                    break;
                }
            }
        }
        let d = cur.load.duration_ms;
        let mut dur_cands = vec![d / 2, d.saturating_mul(3) / 4];
        for step in SHRINK_DURATIONS {
            if step < d {
                dur_cands.push(step);
            }
        }
        dur_cands.sort_unstable();
        dur_cands.dedup();
        dur_cands.retain(|ms| *ms < d);
        for ms in dur_cands {
            let cand = clamp_time(&cur, ms);
            if cand != cur && keep(&cand, seed) {
                cur = cand;
                progressed = true;
                break;
            }
        }
        let stripped = [
            map_modules(&cur, |m| NodeModules {
                position_interval_secs: None,
                ..m
            }),
            map_modules(&cur, |m| NodeModules {
                telemetry_interval_secs: None,
                ..m
            }),
            map_modules(&cur, |m| NodeModules {
                nodeinfo_interval_secs: None,
                ..m
            }),
            map_modules(&cur, |m| NodeModules {
                neighbor_info_interval_secs: None,
                ..m
            }),
            map_modules(&cur, |m| NodeModules {
                tx_enabled: false,
                ..m
            }),
            map_modules(&cur, |m| NodeModules {
                hop_limit: None,
                ..m
            }),
            map_modules(&cur, |_| NodeModules::default()),
        ];
        for cand in stripped {
            if cand != cur && keep(&cand, seed) {
                cur = cand;
                progressed = true;
                break;
            }
        }
        let n_nodes = cur.nodes.len();
        for i in 0..n_nodes {
            let Some(node) = cur.nodes.get(i) else {
                continue;
            };
            let m = node.modules;
            let tries = [
                NodeModules {
                    position_interval_secs: None,
                    ..m
                },
                NodeModules {
                    telemetry_interval_secs: None,
                    ..m
                },
                NodeModules {
                    nodeinfo_interval_secs: None,
                    ..m
                },
                NodeModules {
                    neighbor_info_interval_secs: None,
                    ..m
                },
                NodeModules {
                    tx_enabled: false,
                    ..m
                },
                NodeModules {
                    hop_limit: None,
                    ..m
                },
                NodeModules::default(),
            ];
            for modules in tries {
                let cand = set_node_modules(&cur, i, modules);
                if cand != cur && keep(&cand, seed) {
                    cur = cand;
                    progressed = true;
                    break;
                }
            }
        }
        let n_links = cur.links.len();
        for i in 0..n_links {
            let Some(link) = cur.links.get(i).copied() else {
                continue;
            };
            for field in 0..4u8 {
                let mut cand = cur.clone();
                if let Some(slot) = cand.links.get_mut(i) {
                    *slot = simplify_link(link, field);
                }
                if cand != cur && keep(&cand, seed) {
                    cur = cand;
                    progressed = true;
                    break;
                }
            }
        }
        if !progressed {
            break;
        }
    }
    for cand_seed in SHRINK_SEEDS {
        if cand_seed == seed {
            continue;
        }
        if keep(&cur, cand_seed) {
            seed = cand_seed;
            break;
        }
    }
    (cur, seed)
}

pub fn shrink(scenario: Scenario, runtime_seed: u32) -> (Scenario, u32) {
    let want = match run_with_invariants(&scenario, runtime_seed) {
        Ok((_, vs)) => protocol_kinds(&vs),
        Err(_) => return (scenario, runtime_seed),
    };
    if want.is_empty() {
        return (scenario, runtime_seed);
    }
    shrink_with(scenario, runtime_seed, |s, seed| {
        still_violates(s, seed, &want)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn node(id: u32) -> ScenarioNode {
        ScenarioNode {
            id,
            position: None,
            modules: NodeModules::default(),
        }
    }

    #[test]
    fn drop_node_remaps_links_churn_and_traffic() {
        let sc = Scenario {
            nodes: vec![node(1), node(2), node(3)],
            links: vec![link(0, 1), link(1, 2), link(2, 0)],
            churn: vec![
                ChurnEvent {
                    at_ms: 1000,
                    op: ChurnOp::Offline { node: 1 },
                },
                ChurnEvent {
                    at_ms: 2000,
                    op: ChurnOp::LinkDown { src: 2, dst: 0 },
                },
            ],
            load: LoadSchedule {
                duration_ms: 5000,
                events: vec![TrafficEvent {
                    at_ms: 0,
                    from: 1,
                    dest: Some(2),
                    hop_limit: 3,
                    next_hop: None,
                    payload: "dm".into(),
                }],
            },
        };
        let got = drop_node(&sc, 1);
        let want = Scenario {
            nodes: vec![node(1), node(3)],
            links: vec![link(1, 0)],
            churn: vec![ChurnEvent {
                at_ms: 2000,
                op: ChurnOp::LinkDown { src: 1, dst: 0 },
            }],
            load: LoadSchedule {
                duration_ms: 5000,
                events: Vec::new(),
            },
        };
        assert_eq!(got, want);
    }

    #[test]
    fn shrink_with_drops_unused_structure() {
        let sc = Scenario {
            nodes: vec![node(1), node(2), node(3), node(4)],
            links: vec![link(0, 1), link(1, 2), link(2, 3), link(0, 3)],
            churn: vec![
                ChurnEvent {
                    at_ms: 1000,
                    op: ChurnOp::Offline { node: 3 },
                },
                ChurnEvent {
                    at_ms: 2000,
                    op: ChurnOp::Online { node: 3 },
                },
            ],
            load: LoadSchedule {
                duration_ms: 60_000,
                events: vec![TrafficEvent {
                    at_ms: 0,
                    from: 0,
                    dest: None,
                    hop_limit: 3,
                    next_hop: None,
                    payload: "flood".into(),
                }],
            },
        };
        let (got, seed) = shrink_with(sc, 99, |s, _| {
            s.links.iter().any(|l| l.src == 0 && l.dst == 1)
        });
        let want = Scenario {
            nodes: vec![node(1), node(2)],
            links: vec![link(0, 1)],
            churn: Vec::new(),
            load: LoadSchedule::default(),
        };
        assert_eq!((got, seed), (want, 1));
    }

    #[test]
    fn shrink_passing_scenario_is_identity() {
        let sc = generate(7, GenSpec::pr());
        let (got, seed) = shrink(sc.clone(), 1);
        assert_eq!((got, seed), (sc, 1));
    }

    #[test]
    fn generate_is_deterministic_and_round_trips() {
        let a = generate(1, GenSpec::pr());
        let b = generate(1, GenSpec::pr());
        let c = generate(7, GenSpec::pr());
        let json = a.to_json().expect("json");
        let round = Scenario::from_json(&json).expect("parse");
        assert_eq!(a, b);
        assert_eq!(round, a);
        assert_ne!(a, c);
    }
}
