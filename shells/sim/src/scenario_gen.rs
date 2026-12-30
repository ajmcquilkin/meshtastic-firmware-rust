// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::NEIGHBORINFO_START_DELAY_MS;
use mesh_router::Rng;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::invariants::{TickInvariant, run_with_invariants};
use crate::rng::XorShift32;
use crate::scenario::{
    ChurnEvent, ChurnOp, InjectKind, LoadSchedule, NodeModules, Scenario, ScenarioLink,
    ScenarioNode, TrafficEvent, Xy,
};
use crate::{MAX_NEIGHBORS, SendError, Sim, max_age_ms};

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
const STAR_GAP_MS: u64 = 200;
const EXPIRE_INTERVAL_SECS: u32 = 5;
const EXPIRE_UNLINK_MS: u64 = NEIGHBORINFO_START_DELAY_MS.saturating_add(20_000);
const EXPIRE_SLACK_MS: u64 = 5_000;
const INJECT_KINDS: [InjectKind; 5] = [
    InjectKind::Empty,
    InjectKind::ShortHeader,
    InjectKind::JunkHeader,
    InjectKind::TruncatedPayload,
    InjectKind::HopLimitGtStart,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenSpec {
    pub min_nodes: usize,
    pub max_nodes: usize,
    pub max_churn: usize,
    pub max_traffic: usize,
    pub min_duration_ms: u64,
    pub max_duration_ms: u64,
    pub harsh: bool,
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
            harsh: true,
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
            harsh: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipe {
    Random,
    Star,
    NamedNextHop,
    WantAckDm,
    Expire,
    Partition,
    Asymmetric,
    Adversarial,
    NoGpsClock,
    Hop1Chain,
}

impl Recipe {
    pub const ALL: [Self; 10] = [
        Self::Random,
        Self::Star,
        Self::NamedNextHop,
        Self::WantAckDm,
        Self::Expire,
        Self::Partition,
        Self::Asymmetric,
        Self::Adversarial,
        Self::NoGpsClock,
        Self::Hop1Chain,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HarshClass {
    pub star_over_cap: bool,
    pub named_next_hop: bool,
    pub want_ack_1hop: bool,
    pub expire_window: bool,
    pub partition_heal: bool,
    pub asymmetric: bool,
    pub adversarial: bool,
    pub no_gps: bool,
    pub hop1_chain: bool,
}

impl HarshClass {
    pub fn detect(scenario: &Scenario) -> Self {
        Self {
            star_over_cap: star_over_cap(scenario),
            named_next_hop: named_next_hop(scenario),
            want_ack_1hop: want_ack_1hop(scenario),
            expire_window: expire_window(scenario),
            partition_heal: partition_heal(scenario),
            asymmetric: asymmetric(scenario),
            adversarial: adversarial(scenario),
            no_gps: no_gps(scenario),
            hop1_chain: hop1_chain(scenario),
        }
    }

    pub fn shrink_keep(self) -> Self {
        Self {
            star_over_cap: self.star_over_cap,
            named_next_hop: self.named_next_hop,
            want_ack_1hop: self.want_ack_1hop,
            expire_window: self.expire_window,
            partition_heal: self.partition_heal,
            adversarial: self.adversarial,
            asymmetric: false,
            no_gps: false,
            hop1_chain: false,
        }
    }

    pub fn holds(self, scenario: &Scenario) -> bool {
        let got = Self::detect(scenario);
        (!self.star_over_cap || got.star_over_cap)
            && (!self.named_next_hop || got.named_next_hop)
            && (!self.want_ack_1hop || got.want_ack_1hop)
            && (!self.expire_window || got.expire_window)
            && (!self.partition_heal || got.partition_heal)
            && (!self.asymmetric || got.asymmetric)
            && (!self.adversarial || got.adversarial)
            && (!self.no_gps || got.no_gps)
            && (!self.hop1_chain || got.hop1_chain)
    }
}

pub fn star_over_cap(scenario: &Scenario) -> bool {
    let n = scenario.nodes.len();
    (0..n).any(|i| in_degree(scenario, i) > MAX_NEIGHBORS)
}

pub fn named_next_hop(scenario: &Scenario) -> bool {
    scenario.load.events.iter().any(|e| e.next_hop.is_some())
}

pub fn want_ack_1hop(scenario: &Scenario) -> bool {
    scenario.load.events.iter().any(|e| {
        e.want_ack
            && e.dest.is_some()
            && e.hop_limit <= 1
            && e.inject.is_none()
            && e.next_hop.is_none()
    })
}

pub fn expire_window(scenario: &Scenario) -> bool {
    let Some(interval) = ni_only_interval(scenario) else {
        return false;
    };
    let Some(at) = both_dir_unlink_at(scenario) else {
        return false;
    };
    scenario.load.duration_ms > at.saturating_add(max_age_ms(interval))
}

pub fn partition_heal(scenario: &Scenario) -> bool {
    for down in &scenario.churn {
        let ChurnOp::LinkDown { src, dst } = down.op else {
            continue;
        };
        let healed = scenario.churn.iter().any(|up| {
            up.at_ms > down.at_ms
                && matches!(
                    up.op,
                    ChurnOp::LinkUp {
                        src: a,
                        dst: b,
                        ..
                    } if a == src && b == dst
                )
        });
        if healed {
            return true;
        }
    }
    false
}

pub fn asymmetric(scenario: &Scenario) -> bool {
    scenario
        .links
        .iter()
        .any(|l| !has_link(&scenario.links, l.dst, l.src))
}

pub fn adversarial(scenario: &Scenario) -> bool {
    scenario.load.events.iter().any(|e| e.inject.is_some())
}

pub fn no_gps(scenario: &Scenario) -> bool {
    scenario
        .nodes
        .iter()
        .any(|n| n.position.is_none() && n.modules.position_interval_secs.is_some())
}

pub fn hop1_chain(scenario: &Scenario) -> bool {
    is_line(scenario)
        && scenario.load.events.iter().any(|e| {
            e.hop_limit == 1 && e.dest.is_none() && e.next_hop.is_none() && e.inject.is_none()
        })
}

fn in_degree(scenario: &Scenario, node: usize) -> usize {
    scenario.links.iter().filter(|l| l.dst == node).count()
}

fn ni_only_interval(scenario: &Scenario) -> Option<u32> {
    let mut interval = None;
    for node in &scenario.nodes {
        let m = node.modules;
        if m.position_interval_secs.is_some()
            || m.telemetry_interval_secs.is_some()
            || m.nodeinfo_interval_secs.is_some()
        {
            return None;
        }
        match (interval, m.neighbor_info_interval_secs) {
            (_, None) => return None,
            (None, Some(v)) => interval = Some(v),
            (Some(a), Some(b)) if a == b => {}
            _ => return None,
        }
    }
    interval
}

fn both_dir_unlink_at(scenario: &Scenario) -> Option<u64> {
    for event in &scenario.churn {
        let ChurnOp::LinkDown { src, dst } = event.op else {
            continue;
        };
        let reverse = scenario.churn.iter().any(|other| {
            other.at_ms == event.at_ms
                && matches!(other.op, ChurnOp::LinkDown { src: a, dst: b } if a == dst && b == src)
        });
        if reverse {
            return Some(event.at_ms);
        }
    }
    None
}

fn is_line(scenario: &Scenario) -> bool {
    let n = scenario.nodes.len();
    if n < 3 {
        return false;
    }
    let mut want = 0usize;
    for i in 0..n.saturating_sub(1) {
        if !has_link(&scenario.links, i, i.saturating_add(1))
            || !has_link(&scenario.links, i.saturating_add(1), i)
        {
            return false;
        }
        want = want.saturating_add(2);
    }
    scenario.links.len() == want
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

fn lossless(src: usize, dst: usize) -> ScenarioLink {
    ScenarioLink {
        src,
        dst,
        snr_db: 8,
        rssi: 0,
        loss_percent: 0,
        delay_ms: 0,
    }
}

fn push_bidir(links: &mut Vec<ScenarioLink>, a: usize, b: usize) {
    links.push(lossless(a, b));
    links.push(lossless(b, a));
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

fn text_event(
    at_ms: u64,
    from: usize,
    dest: Option<usize>,
    hop_limit: u8,
    payload: &str,
) -> TrafficEvent {
    TrafficEvent {
        at_ms,
        from,
        dest,
        hop_limit,
        next_hop: None,
        want_ack: false,
        inject: None,
        payload: payload.into(),
    }
}

fn id_nodes(
    n: usize,
    modules: NodeModules,
    position: impl Fn(usize) -> Option<Xy>,
) -> Vec<ScenarioNode> {
    (0..n)
        .map(|i| ScenarioNode {
            id: node_id(i),
            position: position(i),
            modules,
        })
        .collect()
}

fn pos_x(i: usize) -> Option<Xy> {
    Some(Xy {
        x: node_id(i).saturating_mul(10),
        y: 0,
    })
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
        events.push(text_event(
            at_ms,
            from,
            dest,
            pick_copy(rng, &HOP_LIMITS, 3),
            if dest.is_some() { "dm" } else { "flood" },
        ));
    }
    LoadSchedule {
        duration_ms,
        events,
    }
}

fn gen_random(rng: &mut GenRng, spec: GenSpec) -> Scenario {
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
            modules: gen_modules(rng),
        });
    }
    let links = gen_links(rng, n);
    let load = gen_load(rng, n, spec);
    let churn = gen_churn(rng, n, &links, load.duration_ms, spec.max_churn);
    Scenario {
        nodes,
        links,
        churn,
        load,
    }
}

fn gen_star(spec: GenSpec) -> Scenario {
    let n = spec.max_nodes.max(2);
    let mut links = Vec::new();
    let mut events = Vec::new();
    for leaf in 1..n {
        links.push(lossless(leaf, 0));
        let at_ms = u64::try_from(leaf)
            .unwrap_or(u64::MAX)
            .saturating_mul(STAR_GAP_MS);
        events.push(text_event(at_ms, leaf, None, 0, "hi"));
    }
    let duration_ms = u64::try_from(n)
        .unwrap_or(u64::MAX)
        .saturating_mul(STAR_GAP_MS)
        .saturating_add(2_000);
    Scenario {
        nodes: id_nodes(n, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms,
            events,
        },
    }
}

fn gen_named_next_hop() -> Scenario {
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    push_bidir(&mut links, 0, 2);
    Scenario {
        nodes: id_nodes(3, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 10_000,
            events: vec![{
                let mut ev = text_event(0, 0, None, 3, "named");
                ev.next_hop = Some(1);
                ev
            }],
        },
    }
}

fn gen_want_ack_dm() -> Scenario {
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    Scenario {
        nodes: id_nodes(2, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 15_000,
            events: vec![{
                let mut ev = text_event(0, 0, Some(1), 1, "dm");
                ev.want_ack = true;
                ev
            }],
        },
    }
}

fn expire_modules() -> NodeModules {
    NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: Some(EXPIRE_INTERVAL_SECS),
        position_interval_secs: None,
        telemetry_interval_secs: None,
        nodeinfo_interval_secs: None,
    }
}

fn gen_expire() -> Scenario {
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    let duration_ms = EXPIRE_UNLINK_MS
        .saturating_add(max_age_ms(EXPIRE_INTERVAL_SECS))
        .saturating_add(EXPIRE_SLACK_MS);
    Scenario {
        nodes: id_nodes(2, expire_modules(), pos_x),
        links,
        churn: vec![
            ChurnEvent {
                at_ms: EXPIRE_UNLINK_MS,
                op: ChurnOp::LinkDown { src: 0, dst: 1 },
            },
            ChurnEvent {
                at_ms: EXPIRE_UNLINK_MS,
                op: ChurnOp::LinkDown { src: 1, dst: 0 },
            },
        ],
        load: LoadSchedule {
            duration_ms,
            events: Vec::new(),
        },
    }
}

fn gen_partition() -> Scenario {
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    push_bidir(&mut links, 2, 3);
    push_bidir(&mut links, 1, 2);
    Scenario {
        nodes: id_nodes(4, NodeModules::default(), pos_x),
        links,
        churn: vec![
            ChurnEvent {
                at_ms: 5_000,
                op: ChurnOp::LinkDown { src: 1, dst: 2 },
            },
            ChurnEvent {
                at_ms: 5_000,
                op: ChurnOp::LinkDown { src: 2, dst: 1 },
            },
            ChurnEvent {
                at_ms: 10_000,
                op: ChurnOp::LinkUp {
                    src: 1,
                    dst: 2,
                    snr_db: 8,
                    rssi: 0,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            },
            ChurnEvent {
                at_ms: 10_000,
                op: ChurnOp::LinkUp {
                    src: 2,
                    dst: 1,
                    snr_db: 8,
                    rssi: 0,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            },
        ],
        load: LoadSchedule {
            duration_ms: 15_000,
            events: vec![text_event(6_000, 0, None, 3, "part")],
        },
    }
}

fn gen_asymmetric(spec: GenSpec) -> Scenario {
    let n = spec.max_nodes.clamp(3, 6);
    let mut links = Vec::new();
    for leaf in 1..n {
        links.push(lossless(0, leaf));
    }
    Scenario {
        nodes: id_nodes(n, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 10_000,
            events: vec![text_event(0, 0, None, 3, "asym")],
        },
    }
}

fn gen_adversarial() -> Scenario {
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    let events = INJECT_KINDS
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            let mut ev = text_event(
                u64::try_from(i).unwrap_or(0).saturating_mul(10),
                0,
                Some(1),
                3,
                "junk",
            );
            ev.inject = Some(*kind);
            ev
        })
        .collect();
    Scenario {
        nodes: id_nodes(2, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 5_000,
            events,
        },
    }
}

fn gen_no_gps_clock() -> Scenario {
    let modules = NodeModules {
        hop_limit: Some(3),
        tx_enabled: true,
        neighbor_info_interval_secs: None,
        position_interval_secs: Some(10),
        telemetry_interval_secs: None,
        nodeinfo_interval_secs: None,
    };
    let mut links = Vec::new();
    push_bidir(&mut links, 0, 1);
    push_bidir(&mut links, 1, 2);
    Scenario {
        nodes: id_nodes(3, modules, |i| if i == 0 { pos_x(i) } else { None }),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 15_000,
            events: vec![text_event(0, 0, None, 3, "gps")],
        },
    }
}

fn gen_hop1_chain() -> Scenario {
    let n = 4usize;
    let mut links = Vec::new();
    for i in 0..n.saturating_sub(1) {
        push_bidir(&mut links, i, i.saturating_add(1));
    }
    Scenario {
        nodes: id_nodes(n, NodeModules::default(), pos_x),
        links,
        churn: Vec::new(),
        load: LoadSchedule {
            duration_ms: 10_000,
            events: vec![text_event(0, 0, None, 1, "hop1")],
        },
    }
}

fn generate_recipe(rng: &mut GenRng, spec: GenSpec, recipe: Recipe) -> Scenario {
    match recipe {
        Recipe::Random => gen_random(rng, spec),
        Recipe::Star => gen_star(spec),
        Recipe::NamedNextHop => gen_named_next_hop(),
        Recipe::WantAckDm => gen_want_ack_dm(),
        Recipe::Expire => gen_expire(),
        Recipe::Partition => gen_partition(),
        Recipe::Asymmetric => gen_asymmetric(spec),
        Recipe::Adversarial => gen_adversarial(),
        Recipe::NoGpsClock => gen_no_gps_clock(),
        Recipe::Hop1Chain => gen_hop1_chain(),
    }
}

pub fn generate(seed: u32, spec: GenSpec) -> Scenario {
    let mut rng = GenRng::new(seed);
    let recipe = if spec.harsh {
        pick_copy(&mut rng, &Recipe::ALL, Recipe::Random)
    } else {
        Recipe::Random
    };
    generate_recipe(&mut rng, spec, recipe)
}

pub fn generate_with_recipe(seed: u32, spec: GenSpec, recipe: Recipe) -> Scenario {
    let mut rng = GenRng::new(seed);
    generate_recipe(&mut rng, spec, recipe)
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
                want_ack: e.want_ack,
                inject: e.inject,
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
        let n_events = cur.load.events.len();
        for i in 0..n_events {
            let Some(ev) = cur.load.events.get(i).cloned() else {
                continue;
            };
            let tries = [
                TrafficEvent {
                    next_hop: None,
                    ..ev.clone()
                },
                TrafficEvent {
                    want_ack: false,
                    ..ev.clone()
                },
                TrafficEvent { inject: None, ..ev },
            ];
            for next_ev in tries {
                let mut cand = cur.clone();
                if let Some(slot) = cand.load.events.get_mut(i) {
                    *slot = next_ev;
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
    let keep_class = HarshClass::detect(&scenario).shrink_keep();
    shrink_with(scenario, runtime_seed, |s, seed| {
        still_violates(s, seed, &want) && keep_class.holds(s)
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
                events: vec![text_event(0, 1, Some(2), 3, "dm")],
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
                events: vec![text_event(0, 0, None, 3, "flood")],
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

    fn recipe_class(recipe: Recipe) -> (HarshClass, bool) {
        let spec = if recipe == Recipe::Star {
            GenSpec::sweep()
        } else {
            GenSpec::pr()
        };
        let sc = generate_with_recipe(1, spec, recipe);
        (HarshClass::detect(&sc), indices_ok(&sc))
    }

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
        true
    }

    #[test]
    fn harsh_recipe_class_table() {
        let cases = [
            (
                Recipe::Star,
                HarshClass {
                    star_over_cap: true,
                    asymmetric: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::NamedNextHop,
                HarshClass {
                    named_next_hop: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::WantAckDm,
                HarshClass {
                    want_ack_1hop: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::Expire,
                HarshClass {
                    expire_window: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::Partition,
                HarshClass {
                    partition_heal: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::Asymmetric,
                HarshClass {
                    asymmetric: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::Adversarial,
                HarshClass {
                    adversarial: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::NoGpsClock,
                HarshClass {
                    no_gps: true,
                    ..HarshClass::default()
                },
            ),
            (
                Recipe::Hop1Chain,
                HarshClass {
                    hop1_chain: true,
                    ..HarshClass::default()
                },
            ),
        ];
        let got: Vec<(Recipe, HarshClass, bool)> = cases
            .iter()
            .map(|(recipe, _)| {
                let (class, ok) = recipe_class(*recipe);
                (*recipe, class, ok)
            })
            .collect();
        let want: Vec<(Recipe, HarshClass, bool)> = cases
            .iter()
            .map(|(recipe, class)| (*recipe, *class, true))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn shrink_preserves_harsh_class_table() {
        struct Case {
            name: &'static str,
            recipe: Recipe,
            spec: GenSpec,
            keep: fn(&Scenario) -> bool,
        }
        let cases = [
            Case {
                name: "star_over_cap",
                recipe: Recipe::Star,
                spec: GenSpec::sweep(),
                keep: star_over_cap,
            },
            Case {
                name: "named_next_hop",
                recipe: Recipe::NamedNextHop,
                spec: GenSpec::pr(),
                keep: named_next_hop,
            },
            Case {
                name: "want_ack_1hop",
                recipe: Recipe::WantAckDm,
                spec: GenSpec::pr(),
                keep: want_ack_1hop,
            },
            Case {
                name: "expire_window",
                recipe: Recipe::Expire,
                spec: GenSpec::pr(),
                keep: expire_window,
            },
            Case {
                name: "partition_heal",
                recipe: Recipe::Partition,
                spec: GenSpec::pr(),
                keep: partition_heal,
            },
            Case {
                name: "adversarial",
                recipe: Recipe::Adversarial,
                spec: GenSpec::pr(),
                keep: adversarial,
            },
        ];
        let got: Vec<(&str, bool, bool)> = cases
            .iter()
            .map(|case| {
                let sc = generate_with_recipe(1, case.spec, case.recipe);
                let (shrunk, _) = shrink_with(sc, 1, |s, _| (case.keep)(s));
                (case.name, (case.keep)(&shrunk), indices_ok(&shrunk))
            })
            .collect();
        let want: Vec<(&str, bool, bool)> =
            cases.iter().map(|case| (case.name, true, true)).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn star_pr_is_under_cap_sweep_is_over() {
        let pr = generate_with_recipe(1, GenSpec::pr(), Recipe::Star);
        let sweep = generate_with_recipe(1, GenSpec::sweep(), Recipe::Star);
        assert_eq!(
            (
                pr.nodes.len(),
                star_over_cap(&pr),
                sweep.nodes.len(),
                star_over_cap(&sweep)
            ),
            (PR_MAX_NODES, false, SWEEP_MAX_NODES, true)
        );
    }
}
