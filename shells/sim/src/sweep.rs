// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::{AIRTIME_LIMIT_PERCENT, RELAY_RETRY_UTIL_PERCENT, SendError};
use mesh_wire::{Destination, PacketId};

use crate::metrics::{Metrics, percentile, ratio_permille};
use crate::scale::{RetrySpec, ScaleOutcome, ScaleSpec, run_scale};
use crate::slotted::SlottedTxSpec;
use crate::topology::GeomSpec;
use crate::{Instant, Sim, geometric_topology};

pub const MS_PER_HOUR: u64 = 3_600_000;
pub const THRESHOLD_90: u32 = 900;
pub const THRESHOLD_50: u32 = 500;
pub const COMPARE_SIZES: [usize; 4] = [25, 50, 100, 200];
pub const COMPARE_SEEDS: [u32; 3] = [1, 7, 99];
pub const COMPARE_IMPAIRMENTS: [(u8, u64); 2] = [(0, 0), (10, 25)];
pub const BREAK_SEEDS_CI: [u32; 3] = COMPARE_SEEDS;
pub const BREAK_SEEDS_FULL: [u32; 7] = [1, 7, 99, 13, 42, 123, 256];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepConfig {
    Baseline,
    Opt1,
    Opt3Gps,
    Opt3Ntp,
    Opt3Unslotted,
    Opt1Opt3Gps,
    Opt1Mix50,
    Opt3GpsMix50,
    Opt1Opt3GpsMix50,
}

impl SweepConfig {
    pub const ALL: [Self; 9] = [
        Self::Baseline,
        Self::Opt1,
        Self::Opt3Gps,
        Self::Opt3Ntp,
        Self::Opt3Unslotted,
        Self::Opt1Opt3Gps,
        Self::Opt1Mix50,
        Self::Opt3GpsMix50,
        Self::Opt1Opt3GpsMix50,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Opt1 => "opt1",
            Self::Opt3Gps => "opt3-gps",
            Self::Opt3Ntp => "opt3-ntp",
            Self::Opt3Unslotted => "opt3-unslotted",
            Self::Opt1Opt3Gps => "opt1+opt3-gps",
            Self::Opt1Mix50 => "opt1-mix50",
            Self::Opt3GpsMix50 => "opt3-gps-mix50",
            Self::Opt1Opt3GpsMix50 => "opt1+opt3-gps-mix50",
        }
    }

    pub const fn retry(self) -> RetrySpec {
        match self {
            Self::Baseline
            | Self::Opt3Gps
            | Self::Opt3Ntp
            | Self::Opt3Unslotted
            | Self::Opt3GpsMix50 => RetrySpec::OFF,
            Self::Opt1 | Self::Opt1Opt3Gps => RetrySpec::ALL,
            Self::Opt1Mix50 | Self::Opt1Opt3GpsMix50 => RetrySpec::MIX_50,
        }
    }

    pub const fn slotted(self) -> SlottedTxSpec {
        match self {
            Self::Baseline | Self::Opt1 | Self::Opt1Mix50 => SlottedTxSpec::OFF,
            Self::Opt3Gps | Self::Opt1Opt3Gps => SlottedTxSpec::ALL_GPS,
            Self::Opt3Ntp => SlottedTxSpec::ALL_NTP,
            Self::Opt3Unslotted => SlottedTxSpec::ALL_UNSLOTTED,
            Self::Opt3GpsMix50 | Self::Opt1Opt3GpsMix50 => SlottedTxSpec::MIX_50,
        }
    }

    pub fn apply(self, spec: ScaleSpec) -> ScaleSpec {
        spec.with_retry(self.retry()).with_slotted(self.slotted())
    }

    pub fn scale(self, n: usize, seed: u32) -> ScaleSpec {
        self.apply(ScaleSpec::mesh(n, seed))
    }

    pub const fn tx_bound(self) -> u64 {
        self.retry().tx_bound()
    }

    pub const fn expected_identical(self) -> bool {
        matches!(self, Self::Opt3Unslotted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadSpec {
    pub floods_per_node_per_hour: u32,
    pub concurrent: u32,
    pub window_ms: u64,
}

impl LoadSpec {
    pub const WINDOW_MS: u64 = 60_000;

    pub const fn rate(floods_per_node_per_hour: u32) -> Self {
        Self {
            floods_per_node_per_hour,
            concurrent: 1,
            window_ms: Self::WINDOW_MS,
        }
    }

    pub const fn burst(concurrent: u32) -> Self {
        Self {
            floods_per_node_per_hour: 60,
            concurrent,
            window_ms: Self::WINDOW_MS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurvePoint {
    pub load: u32,
    pub hop_permille: u32,
    pub util_permille: u32,
    pub airtime_ms: u64,
    pub p95_ms: Option<u64>,
    pub beyond: u64,
    pub dups: u64,
    pub tx_max: u64,
    pub tx_bound: u64,
    pub truncated: bool,
    pub polite: bool,
    pub duty: bool,
    pub origin_blocked: u32,
}

impl CurvePoint {
    pub const fn storms(self) -> bool {
        self.dups > 0 || self.truncated
    }

    pub const fn tx_ok(self) -> bool {
        self.tx_max <= self.tx_bound
    }

    pub const fn beyond_ok(self) -> bool {
        self.beyond == 0
    }

    pub const fn invariants_ok(self) -> bool {
        matches!(self.invariant(), Invariant::Ok)
    }

    pub const fn invariant(self) -> Invariant {
        classify_invariant(
            self.beyond,
            self.dups,
            self.tx_max,
            self.tx_bound,
            self.truncated,
        )
    }

    pub fn from_agg(load: u32, tx_bound: u64, agg: &AggMetrics) -> Self {
        Self {
            load,
            hop_permille: agg.hop_permille(),
            util_permille: agg.channel_util_permille,
            airtime_ms: agg.airtime_ms,
            p95_ms: agg.latency_p95_ms,
            beyond: agg.beyond,
            dups: agg.dups,
            tx_max: agg.tx_max,
            tx_bound,
            truncated: agg.truncated,
            polite: agg.polite,
            duty: agg.duty,
            origin_blocked: agg.origin_blocked,
        }
    }

    pub const fn failed(load: u32, tx_bound: u64) -> Self {
        Self {
            load,
            hop_permille: 0,
            util_permille: 0,
            airtime_ms: 0,
            p95_ms: None,
            beyond: 0,
            dups: 0,
            tx_max: 0,
            tx_bound,
            truncated: true,
            polite: false,
            duty: false,
            origin_blocked: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BreakSummary {
    pub below_90: Option<CurvePoint>,
    pub below_50: Option<CurvePoint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggMetrics {
    pub floods: u32,
    pub hop_ball: u64,
    pub hop_deliv: u64,
    pub miss_coll: u64,
    pub miss_loss: u64,
    pub beyond: u64,
    pub tx_total: u64,
    pub tx_max: u64,
    pub dups: u64,
    pub airtime_ms: u64,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub channel_util_permille: u32,
    pub node_util_max_permille: u32,
    pub events: u64,
    pub truncated: bool,
    pub polite: bool,
    pub duty: bool,
    pub origin_blocked: u32,
}

impl AggMetrics {
    pub fn hop_permille(&self) -> u32 {
        ratio_permille(self.hop_deliv, self.hop_ball)
    }

    pub fn storms(&self) -> bool {
        self.dups > 0 || self.truncated
    }

    pub fn markdown_header() -> &'static str {
        "| config | n | seed | loss% | hop_deliv | hop_ball | hop‰ | miss_coll | miss_loss | tx | air_ms | tx_max | p50_ms | p95_ms | dups | beyond | storms | util‰ | node_util_max‰ | polite | duty | blocked | trunc |"
    }

    pub fn markdown_row(&self, config: &str, n: usize, seed: u32, loss: u8) -> String {
        fn opt(v: Option<u64>) -> String {
            match v {
                Some(x) => x.to_string(),
                None => "-".to_string(),
            }
        }
        format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            config,
            n,
            seed,
            loss,
            self.hop_deliv,
            self.hop_ball,
            self.hop_permille(),
            self.miss_coll,
            self.miss_loss,
            self.tx_total,
            self.airtime_ms,
            self.tx_max,
            opt(self.latency_p50_ms),
            opt(self.latency_p95_ms),
            self.dups,
            self.beyond,
            self.storms() as u8,
            self.channel_util_permille,
            self.node_util_max_permille,
            self.polite as u8,
            self.duty as u8,
            self.origin_blocked,
            self.truncated as u8,
        )
    }

    pub fn curve_header() -> &'static str {
        "| config | axis | load | hop‰ | hop_min | hop_max | Δmean | Δmin | Δmax | util‰ | air_ms | p95_ms | beyond | storms | tx_max | tx_ok | polite | duty | blocked |"
    }

    pub fn from_single(metrics: &Metrics, origin_blocked: u32) -> Self {
        let node_max = node_util_max_from_metrics(metrics);
        let (polite, duty) = util_gates(node_max.max(metrics.channel_util_permille));
        Self {
            floods: 1,
            hop_ball: u64::from(metrics.hop_delivery_denom),
            hop_deliv: u64::from(metrics.hop_delivery_numer),
            miss_coll: u64::try_from(metrics.miss_collision).unwrap_or(u64::MAX),
            miss_loss: u64::try_from(metrics.miss_loss).unwrap_or(u64::MAX),
            beyond: u64::try_from(metrics.beyond_hop_delivered).unwrap_or(u64::MAX),
            tx_total: metrics.flood_tx_total,
            tx_max: metrics.flood_tx_max(),
            dups: metrics.duplicate_deliveries,
            airtime_ms: metrics.airtime_ms,
            latency_p50_ms: metrics.latency_p50_ms,
            latency_p95_ms: metrics.latency_p95_ms,
            channel_util_permille: metrics.channel_util_permille,
            node_util_max_permille: node_max.max(metrics.channel_util_permille),
            events: metrics.events,
            truncated: metrics.truncated,
            polite,
            duty,
            origin_blocked,
        }
    }
}

pub fn floods_in_window(n: usize, floods_per_node_per_hour: u32, window_ms: u64) -> u32 {
    let n = u64::try_from(n).unwrap_or(u64::MAX);
    let rate = u64::from(floods_per_node_per_hour);
    let num = n.saturating_mul(rate).saturating_mul(window_ms);
    if num == 0 {
        return 0;
    }
    u32::try_from(num.div_ceil(MS_PER_HOUR)).unwrap_or(u32::MAX)
}

pub fn origin_index(wave: u32, slot: u32, concurrent: u32, n: usize) -> usize {
    let n = n.max(1);
    let conc = usize::try_from(concurrent.max(1)).unwrap_or(1);
    let wave = usize::try_from(wave).unwrap_or(0);
    let slot = usize::try_from(slot).unwrap_or(0);
    wave.saturating_mul(conc).saturating_add(slot) % n
}

pub fn first_below(curve: &[CurvePoint], threshold: u32) -> Option<CurvePoint> {
    curve.iter().copied().find(|p| p.hop_permille < threshold)
}

pub fn break_summary(curve: &[CurvePoint]) -> BreakSummary {
    BreakSummary {
        below_90: first_below(curve, THRESHOLD_90),
        below_50: first_below(curve, THRESHOLD_50),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedStats {
    pub n: u32,
    pub mean: u32,
    pub min: u32,
    pub max: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeltaStats {
    pub n: u32,
    pub mean: i32,
    pub min: i32,
    pub max: i32,
}

pub fn break_seeds(full: bool) -> &'static [u32] {
    if full {
        &BREAK_SEEDS_FULL
    } else {
        &BREAK_SEEDS_CI
    }
}

pub fn seed_stats(values: &[u32]) -> Option<SeedStats> {
    let first = values.first().copied()?;
    let n = u32::try_from(values.len()).unwrap_or(u32::MAX);
    let mut min = first;
    let mut max = first;
    let mut sum = 0u64;
    for &v in values {
        min = min.min(v);
        max = max.max(v);
        sum = sum.saturating_add(u64::from(v));
    }
    let mean = match u64::from(n) {
        0 => 0,
        denom => u32::try_from(sum / denom).unwrap_or(u32::MAX),
    };
    Some(SeedStats { n, mean, min, max })
}

pub fn hop_deltas(cfg: &[u32], baseline: &[u32]) -> Option<DeltaStats> {
    if cfg.len() != baseline.len() || cfg.is_empty() {
        return None;
    }
    let n = u32::try_from(cfg.len()).unwrap_or(u32::MAX);
    let mut min = i32::MAX;
    let mut max = i32::MIN;
    let mut sum = 0i64;
    for (c, b) in cfg.iter().zip(baseline.iter()) {
        let delta = hop_i32(*c).saturating_sub(hop_i32(*b));
        min = min.min(delta);
        max = max.max(delta);
        sum = sum.saturating_add(i64::from(delta));
    }
    let mean = match i64::from(n) {
        0 => 0,
        denom => i32::try_from(sum / denom).unwrap_or(0),
    };
    Some(DeltaStats { n, mean, min, max })
}

pub fn aggregate_curve_points(points: &[CurvePoint]) -> Option<CurvePoint> {
    let first = *points.first()?;
    let hops: Vec<u32> = points.iter().map(|p| p.hop_permille).collect();
    let hop = seed_stats(&hops)?;
    let utils: Vec<u32> = points.iter().map(|p| p.util_permille).collect();
    let blocked: Vec<u32> = points.iter().map(|p| p.origin_blocked).collect();
    let airs: Vec<u64> = points.iter().map(|p| p.airtime_ms).collect();
    let p95s: Vec<u64> = points.iter().filter_map(|p| p.p95_ms).collect();
    Some(CurvePoint {
        load: first.load,
        hop_permille: hop.mean,
        util_permille: seed_stats(&utils).map(|s| s.mean).unwrap_or(0),
        airtime_ms: mean_u64(&airs).unwrap_or(0),
        p95_ms: mean_u64(&p95s),
        beyond: points.iter().map(|p| p.beyond).max().unwrap_or(0),
        dups: points.iter().map(|p| p.dups).max().unwrap_or(0),
        tx_max: points.iter().map(|p| p.tx_max).max().unwrap_or(0),
        tx_bound: first.tx_bound,
        truncated: points.iter().any(|p| p.truncated),
        polite: points.iter().any(|p| p.polite),
        duty: points.iter().any(|p| p.duty),
        origin_blocked: seed_stats(&blocked).map(|s| s.mean).unwrap_or(0),
    })
}

fn hop_i32(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

fn mean_u64(values: &[u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let n = u64::try_from(values.len()).unwrap_or(1);
    let sum = values.iter().fold(0u64, |acc, v| acc.saturating_add(*v));
    Some(sum / n.max(1))
}

pub fn rate_steps() -> &'static [u32] {
    &[1, 2, 4, 12, 30, 60, 120, 240, 480, 960, 1920, 3840]
}

pub fn concurrent_steps() -> &'static [u32] {
    &[1, 2, 4, 8, 16, 32, 50]
}

pub fn degree_steps() -> &'static [u32] {
    &[6, 8, 12, 16, 24]
}

pub fn size_steps() -> &'static [usize] {
    &COMPARE_SIZES
}

pub fn run_compare(config: SweepConfig, spec: ScaleSpec) -> Result<AggMetrics, SendError> {
    let ScaleOutcome { metrics, .. } = run_scale(config.apply(spec))?;
    Ok(AggMetrics::from_single(&metrics, 0))
}

pub fn run_loaded(spec: ScaleSpec, load: LoadSpec) -> Result<AggMetrics, SendError> {
    let mut sim = geometric_topology(spec.geom);
    sim.set_slotted(spec.slotted);
    sim.set_retry(spec.retry);
    sim.set_event_cap(spec.event_cap);
    let n = sim.node_count();
    let total = floods_in_window(n, load.floods_per_node_per_hour, load.window_ms);
    let concurrent = load.concurrent.max(1);
    let mut floods: Vec<(usize, PacketId)> = Vec::new();
    let mut origin_blocked = 0u32;
    if total > 0 {
        let waves = total.div_ceil(concurrent).max(1);
        let interval = if waves <= 1 {
            0
        } else {
            load.window_ms / u64::from(waves)
        };
        let mut sent = 0u32;
        let mut wave = 0u32;
        while sent < total {
            let t = u64::from(wave).saturating_mul(interval);
            if t > 0 {
                sim.run_until(Instant::from_millis(t));
            }
            let now = Instant::from_millis(t);
            let mut slot = 0u32;
            while slot < concurrent && sent < total {
                let origin = origin_index(wave, slot, concurrent, n);
                match sim.send_text(
                    origin,
                    now,
                    Destination::BROADCAST,
                    spec.hop_limit,
                    b"flood",
                ) {
                    Ok(id) => floods.push((origin, id)),
                    Err(SendError::Airtime | SendError::QueueFull) => {
                        origin_blocked = origin_blocked.saturating_add(1);
                    }
                    Err(err) => return Err(err),
                }
                sent = sent.saturating_add(1);
                slot = slot.saturating_add(1);
            }
            wave = wave.saturating_add(1);
        }
    }
    let until = spec
        .until_ms
        .max(load.window_ms)
        .saturating_add(ScaleSpec::DEFAULT_UNTIL_MS);
    sim.run_until(Instant::from_millis(until));
    Ok(aggregate(
        &sim,
        spec.geom,
        spec.hop_limit,
        &floods,
        origin_blocked,
    ))
}

fn aggregate(
    sim: &Sim,
    geom: GeomSpec,
    hop_limit: mesh_wire::Hops,
    floods: &[(usize, PacketId)],
    origin_blocked: u32,
) -> AggMetrics {
    let mut hop_ball = 0u64;
    let mut hop_deliv = 0u64;
    let mut miss_coll = 0u64;
    let mut miss_loss = 0u64;
    let mut beyond = 0u64;
    let mut tx_total = 0u64;
    let mut tx_max = 0u64;
    let mut dups = 0u64;
    let mut latencies = Vec::new();
    for &(source, id) in floods {
        let m = Metrics::collect(sim, geom, source, hop_limit, id);
        hop_ball = hop_ball.saturating_add(u64::from(m.hop_delivery_denom));
        hop_deliv = hop_deliv.saturating_add(u64::from(m.hop_delivery_numer));
        miss_coll = miss_coll.saturating_add(u64::try_from(m.miss_collision).unwrap_or(0));
        miss_loss = miss_loss.saturating_add(u64::try_from(m.miss_loss).unwrap_or(0));
        beyond = beyond.saturating_add(u64::try_from(m.beyond_hop_delivered).unwrap_or(0));
        tx_total = tx_total.saturating_add(m.flood_tx_total);
        tx_max = tx_max.max(m.flood_tx_max());
        dups = dups.saturating_add(m.duplicate_deliveries);
        let origin_num = sim.node(source).map(|n| n.num());
        let origin_ms = origin_num
            .map(|from| {
                sim.flood_txs(from, id)
                    .map(|t| t.at.as_millis())
                    .min()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        latencies.extend(flood_delays_ms(sim, source, id, origin_ms));
    }
    latencies.sort_unstable();
    let airtime_ms = sim
        .txs
        .iter()
        .fold(0u64, |acc, t| acc.saturating_add(u64::from(t.airtime_ms)));
    let horizon_ms = sim
        .txs
        .iter()
        .map(|t| t.at.as_millis())
        .chain(sim.deliveries.iter().map(|d| d.at.as_millis()))
        .max()
        .unwrap_or(1)
        .max(1);
    let n = u64::try_from(sim.node_count()).unwrap_or(1);
    let denom = n.saturating_mul(horizon_ms).max(1);
    let channel_util_permille =
        u32::try_from(airtime_ms.saturating_mul(1000) / denom).unwrap_or(u32::MAX);
    let node_util_max_permille = node_tx_util_max_permille(sim, horizon_ms);
    let gate_util = node_util_max_permille.max(channel_util_permille);
    let (polite, duty) = util_gates(gate_util);
    AggMetrics {
        floods: u32::try_from(floods.len()).unwrap_or(u32::MAX),
        hop_ball,
        hop_deliv,
        miss_coll,
        miss_loss,
        beyond,
        tx_total,
        tx_max,
        dups,
        airtime_ms,
        latency_p50_ms: percentile(&latencies, 50),
        latency_p95_ms: percentile(&latencies, 95),
        channel_util_permille,
        node_util_max_permille,
        events: sim.event_count(),
        truncated: sim.truncated(),
        polite,
        duty,
        origin_blocked,
    }
}

fn flood_delays_ms(sim: &Sim, source: usize, flood_id: PacketId, origin_ms: u64) -> Vec<u64> {
    let source_num = sim.node(source).map(|n| n.num());
    let mut first: Vec<(u32, u64)> = Vec::new();
    for d in &sim.deliveries {
        if source_num != Some(d.header.from) || d.header.id != Some(flood_id) {
            continue;
        }
        if Some(d.node) == source_num {
            continue;
        }
        let at = d.at.as_millis().saturating_sub(origin_ms);
        match first.iter_mut().find(|(num, _)| *num == d.node.get()) {
            Some((_, seen)) => *seen = (*seen).min(at),
            None => first.push((d.node.get(), at)),
        }
    }
    first.into_iter().map(|(_, at)| at).collect()
}

fn node_tx_util_max_permille(sim: &Sim, horizon_ms: u64) -> u32 {
    let n = sim.node_count();
    let mut air = vec![0u64; n];
    for tx in &sim.txs {
        if let Some(i) = sim.index_of(tx.sender)
            && let Some(slot) = air.get_mut(i)
        {
            *slot = slot.saturating_add(u64::from(tx.airtime_ms));
        }
    }
    let h = horizon_ms.max(1);
    air.iter()
        .map(|a| u32::try_from(a.saturating_mul(1000) / h).unwrap_or(u32::MAX))
        .max()
        .unwrap_or(0)
}

fn node_util_max_from_metrics(m: &Metrics) -> u32 {
    let h = m.horizon_ms.max(1);
    let total_tx = m.flood_tx_total.max(1);
    let peak_air = m.airtime_ms.saturating_mul(m.flood_tx_max()) / total_tx;
    u32::try_from(peak_air.saturating_mul(1000) / h).unwrap_or(0)
}

/// Stock 2.7.26 `FloodingRouter.cpp` `perhapsHandleUpgradedPacket`: a later copy
/// with more hops remaining replaces a queued relay, and if that copy arrives
/// after the first TX already left the queue, stock rebroadcasts it again.
pub const HOP_UPGRADE_SLACK: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invariant {
    Ok,
    Beyond,
    Dups,
    TxMax,
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensitivity {
    Distinct,
    Identical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompareFp {
    pub hop_deliv: u64,
    pub hop_ball: u64,
    pub miss_coll: u64,
    pub miss_loss: u64,
    pub tx_total: u64,
    pub airtime_ms: u64,
    pub p50: Option<u64>,
    pub p95: Option<u64>,
    pub beyond: u64,
    pub dups: u64,
    pub tx_max: u64,
    pub truncated: bool,
}

impl AggMetrics {
    pub fn fingerprint(&self) -> CompareFp {
        CompareFp {
            hop_deliv: self.hop_deliv,
            hop_ball: self.hop_ball,
            miss_coll: self.miss_coll,
            miss_loss: self.miss_loss,
            tx_total: self.tx_total,
            airtime_ms: self.airtime_ms,
            p50: self.latency_p50_ms,
            p95: self.latency_p95_ms,
            beyond: self.beyond,
            dups: self.dups,
            tx_max: self.tx_max,
            truncated: self.truncated,
        }
    }

    pub fn invariant(&self, tx_bound: u64) -> Invariant {
        classify_invariant(
            self.beyond,
            self.dups,
            self.tx_max,
            tx_bound,
            self.truncated,
        )
    }
}

pub const fn tx_limit(retry_bound: u64) -> u64 {
    retry_bound.saturating_add(HOP_UPGRADE_SLACK)
}

pub const fn classify_invariant(
    beyond: u64,
    dups: u64,
    tx_max: u64,
    tx_bound: u64,
    truncated: bool,
) -> Invariant {
    if beyond > 0 {
        Invariant::Beyond
    } else if dups > 0 {
        Invariant::Dups
    } else if truncated {
        Invariant::Truncated
    } else if tx_max > tx_limit(tx_bound) {
        Invariant::TxMax
    } else {
        Invariant::Ok
    }
}

pub fn sensitivity_of<T: PartialEq>(baseline: &[T], other: &[T]) -> Sensitivity {
    if baseline == other {
        Sensitivity::Identical
    } else {
        Sensitivity::Distinct
    }
}

pub fn sensitivity_ok(got: Sensitivity, expected_identical: bool) -> bool {
    matches!(
        (got, expected_identical),
        (Sensitivity::Identical, true) | (Sensitivity::Distinct, false)
    )
}

pub fn sweep_banner(commit: &str, break_seeds: &[u32]) -> String {
    format!(
        "# commit={commit} seeds={} n={} loss={} window_ms={} break_seeds={}",
        join_u32(&COMPARE_SEEDS),
        join_usize(&COMPARE_SIZES),
        join_loss(&COMPARE_IMPAIRMENTS),
        LoadSpec::WINDOW_MS,
        join_u32(break_seeds),
    )
}

fn join_u32(vals: &[u32]) -> String {
    vals.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn join_usize(vals: &[usize]) -> String {
    vals.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn join_loss(vals: &[(u8, u64)]) -> String {
    vals.iter()
        .map(|(loss, delay)| format!("{loss}/{delay}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardFail {
    Invariant {
        config: &'static str,
        kind: Invariant,
    },
    Sensitivity {
        config: &'static str,
        got: Sensitivity,
    },
}

impl GuardFail {
    pub fn message(self) -> String {
        match self {
            Self::Invariant { config, kind } => {
                format!("sweep invariant {kind:?} config={config}")
            }
            Self::Sensitivity { config, got } => {
                format!("sweep sensitivity {got:?} config={config}")
            }
        }
    }
}

pub fn collect_guard_fails(
    compare: &[(SweepConfig, CompareFp)],
    curves: &[(SweepConfig, CurvePoint)],
) -> Vec<GuardFail> {
    let mut fails = Vec::new();
    for &(config, fp) in compare {
        let kind = classify_invariant(
            fp.beyond,
            fp.dups,
            fp.tx_max,
            config.tx_bound(),
            fp.truncated,
        );
        if kind != Invariant::Ok {
            fails.push(GuardFail::Invariant {
                config: config.name(),
                kind,
            });
        }
    }
    for &(config, pt) in curves {
        let kind = pt.invariant();
        if kind != Invariant::Ok {
            fails.push(GuardFail::Invariant {
                config: config.name(),
                kind,
            });
        }
    }
    let has_compare = has_config(SweepConfig::Baseline, compare);
    let has_curves = has_config(SweepConfig::Baseline, curves);
    if !has_compare && !has_curves {
        return fails;
    }
    let base_compare = grouped(SweepConfig::Baseline, compare);
    let base_curves = grouped(SweepConfig::Baseline, curves);
    for config in SweepConfig::ALL {
        if config == SweepConfig::Baseline {
            continue;
        }
        if has_compare && !has_config(config, compare) {
            continue;
        }
        if has_curves && !has_config(config, curves) {
            continue;
        }
        let compare_match = axis_match(has_compare, &base_compare, &grouped(config, compare));
        let curve_match = axis_match(has_curves, &base_curves, &grouped(config, curves));
        let got = match (compare_match, curve_match) {
            (Sensitivity::Identical, Sensitivity::Identical) => Sensitivity::Identical,
            _ => Sensitivity::Distinct,
        };
        if !sensitivity_ok(got, config.expected_identical()) {
            fails.push(GuardFail::Sensitivity {
                config: config.name(),
                got,
            });
        }
    }
    fails
}

fn has_config<T>(config: SweepConfig, rows: &[(SweepConfig, T)]) -> bool {
    rows.iter().any(|(c, _)| *c == config)
}

fn grouped<T: Copy>(config: SweepConfig, rows: &[(SweepConfig, T)]) -> Vec<T> {
    rows.iter()
        .filter(|(c, _)| *c == config)
        .map(|(_, v)| *v)
        .collect()
}

fn axis_match<T: PartialEq>(present: bool, baseline: &[T], other: &[T]) -> Sensitivity {
    if present {
        sensitivity_of(baseline, other)
    } else {
        Sensitivity::Identical
    }
}

fn util_gates(util_permille: u32) -> (bool, bool) {
    let polite = u32::from(RELAY_RETRY_UTIL_PERCENT).saturating_mul(10);
    let duty = u32::from(AIRTIME_LIMIT_PERCENT).saturating_mul(10);
    (util_permille >= polite, util_permille >= duty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_steps_whole_value() {
        assert_eq!(
            (
                rate_steps(),
                concurrent_steps(),
                degree_steps(),
                size_steps()
            ),
            (
                &[1, 2, 4, 12, 30, 60, 120, 240, 480, 960, 1920, 3840][..],
                &[1, 2, 4, 8, 16, 32, 50][..],
                &[6, 8, 12, 16, 24][..],
                &[25, 50, 100, 200][..],
            )
        );
    }

    #[test]
    fn floods_in_window_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            n: usize,
            rate: u32,
            window_ms: u64,
            want: u32,
        }
        let cases = [
            Case {
                name: "zero_rate",
                n: 50,
                rate: 0,
                window_ms: 60_000,
                want: 0,
            },
            Case {
                name: "mes21_single",
                n: 50,
                rate: 1,
                window_ms: 60_000,
                want: 1,
            },
            Case {
                name: "one_per_node_per_minute",
                n: 50,
                rate: 60,
                window_ms: 60_000,
                want: 50,
            },
            Case {
                name: "exact_hour",
                n: 10,
                rate: 3,
                window_ms: MS_PER_HOUR,
                want: 30,
            },
        ];
        for case in cases {
            assert_eq!(
                floods_in_window(case.n, case.rate, case.window_ms),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn origin_index_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            wave: u32,
            slot: u32,
            concurrent: u32,
            n: usize,
            want: usize,
        }
        let cases = [
            Case {
                name: "first",
                wave: 0,
                slot: 0,
                concurrent: 1,
                n: 50,
                want: 0,
            },
            Case {
                name: "second_wave",
                wave: 1,
                slot: 0,
                concurrent: 1,
                n: 50,
                want: 1,
            },
            Case {
                name: "burst",
                wave: 0,
                slot: 4,
                concurrent: 8,
                n: 50,
                want: 4,
            },
            Case {
                name: "wrap",
                wave: 1,
                slot: 0,
                concurrent: 50,
                n: 50,
                want: 0,
            },
            Case {
                name: "empty_n",
                wave: 3,
                slot: 1,
                concurrent: 2,
                n: 0,
                want: 0,
            },
        ];
        for case in cases {
            assert_eq!(
                origin_index(case.wave, case.slot, case.concurrent, case.n),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn first_below_table() {
        fn pt(load: u32, hop: u32) -> CurvePoint {
            CurvePoint {
                load,
                hop_permille: hop,
                util_permille: 0,
                airtime_ms: 0,
                p95_ms: None,
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            }
        }
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            hops: &'static [u32],
            threshold: u32,
            want: Option<u32>,
        }
        let cases = [
            Case {
                name: "empty",
                hops: &[],
                threshold: 900,
                want: None,
            },
            Case {
                name: "never",
                hops: &[1000, 980, 950],
                threshold: 900,
                want: None,
            },
            Case {
                name: "already",
                hops: &[800, 700],
                threshold: 900,
                want: Some(1),
            },
            Case {
                name: "mid_90",
                hops: &[1000, 940, 880, 400],
                threshold: 900,
                want: Some(21),
            },
            Case {
                name: "mid_50",
                hops: &[1000, 940, 880, 400],
                threshold: 500,
                want: Some(31),
            },
        ];
        for case in cases {
            let curve: Vec<CurvePoint> = case
                .hops
                .iter()
                .enumerate()
                .map(|(i, hop)| {
                    pt(
                        u32::try_from(i)
                            .unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(1),
                        *hop,
                    )
                })
                .collect();
            let got = first_below(&curve, case.threshold).map(|p| p.load);
            assert_eq!(got, case.want, "{}", case.name);
        }
    }

    #[test]
    fn break_summary_whole_value() {
        fn pt(load: u32, hop: u32) -> CurvePoint {
            CurvePoint {
                load,
                hop_permille: hop,
                util_permille: 10,
                airtime_ms: 100,
                p95_ms: Some(5),
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            }
        }
        let curve = [pt(1, 1000), pt(12, 880), pt(60, 400)];
        assert_eq!(
            break_summary(&curve),
            BreakSummary {
                below_90: Some(pt(12, 880)),
                below_50: Some(pt(60, 400)),
            }
        );
    }

    #[test]
    fn util_gates_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            util: u32,
            want: (bool, bool),
        }
        let cases = [
            Case {
                name: "idle",
                util: 0,
                want: (false, false),
            },
            Case {
                name: "just_under_polite",
                util: 249,
                want: (false, false),
            },
            Case {
                name: "polite",
                util: 250,
                want: (true, false),
            },
            Case {
                name: "duty",
                util: 400,
                want: (true, true),
            },
        ];
        for case in cases {
            assert_eq!(util_gates(case.util), case.want, "{}", case.name);
        }
    }

    #[test]
    fn curve_point_invariants_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Got {
            storms: bool,
            tx_ok: bool,
            beyond_ok: bool,
            invariants_ok: bool,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            beyond: u64,
            dups: u64,
            truncated: bool,
            tx_max: u64,
            tx_bound: u64,
            want: Got,
        }
        let cases = [
            Case {
                name: "clean",
                beyond: 0,
                dups: 0,
                truncated: false,
                tx_max: 1,
                tx_bound: 1,
                want: Got {
                    storms: false,
                    tx_ok: true,
                    beyond_ok: true,
                    invariants_ok: true,
                },
            },
            Case {
                name: "retry_ok",
                beyond: 0,
                dups: 0,
                truncated: false,
                tx_max: 2,
                tx_bound: 2,
                want: Got {
                    storms: false,
                    tx_ok: true,
                    beyond_ok: true,
                    invariants_ok: true,
                },
            },
            Case {
                name: "storm_dups",
                beyond: 0,
                dups: 3,
                truncated: false,
                tx_max: 1,
                tx_bound: 1,
                want: Got {
                    storms: true,
                    tx_ok: true,
                    beyond_ok: true,
                    invariants_ok: false,
                },
            },
            Case {
                name: "beyond",
                beyond: 1,
                dups: 0,
                truncated: false,
                tx_max: 1,
                tx_bound: 1,
                want: Got {
                    storms: false,
                    tx_ok: true,
                    beyond_ok: false,
                    invariants_ok: false,
                },
            },
            Case {
                name: "hop_upgrade_after_tx",
                beyond: 0,
                dups: 0,
                truncated: false,
                tx_max: 2,
                tx_bound: 1,
                want: Got {
                    storms: false,
                    tx_ok: false,
                    beyond_ok: true,
                    invariants_ok: true,
                },
            },
            Case {
                name: "unbounded_tx",
                beyond: 0,
                dups: 0,
                truncated: false,
                tx_max: 4,
                tx_bound: 2,
                want: Got {
                    storms: false,
                    tx_ok: false,
                    beyond_ok: true,
                    invariants_ok: false,
                },
            },
        ];
        for case in cases {
            let pt = CurvePoint {
                load: 1,
                hop_permille: 1000,
                util_permille: 0,
                airtime_ms: 0,
                p95_ms: None,
                beyond: case.beyond,
                dups: case.dups,
                tx_max: case.tx_max,
                tx_bound: case.tx_bound,
                truncated: case.truncated,
                polite: false,
                duty: false,
                origin_blocked: 0,
            };
            assert_eq!(
                Got {
                    storms: pt.storms(),
                    tx_ok: pt.tx_ok(),
                    beyond_ok: pt.beyond_ok(),
                    invariants_ok: pt.invariants_ok(),
                },
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn sweep_config_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Got {
            name: &'static str,
            retry: RetrySpec,
            slotted: SlottedTxSpec,
            tx_bound: u64,
            expected_identical: bool,
        }
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            config: SweepConfig,
            want: Got,
        }
        let cases = [
            Case {
                name: "baseline",
                config: SweepConfig::Baseline,
                want: Got {
                    name: "baseline",
                    retry: RetrySpec::OFF,
                    slotted: SlottedTxSpec::OFF,
                    tx_bound: 1,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt1",
                config: SweepConfig::Opt1,
                want: Got {
                    name: "opt1",
                    retry: RetrySpec::ALL,
                    slotted: SlottedTxSpec::OFF,
                    tx_bound: 2,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt3_gps",
                config: SweepConfig::Opt3Gps,
                want: Got {
                    name: "opt3-gps",
                    retry: RetrySpec::OFF,
                    slotted: SlottedTxSpec::ALL_GPS,
                    tx_bound: 1,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt3_ntp",
                config: SweepConfig::Opt3Ntp,
                want: Got {
                    name: "opt3-ntp",
                    retry: RetrySpec::OFF,
                    slotted: SlottedTxSpec::ALL_NTP,
                    tx_bound: 1,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt3_unslotted",
                config: SweepConfig::Opt3Unslotted,
                want: Got {
                    name: "opt3-unslotted",
                    retry: RetrySpec::OFF,
                    slotted: SlottedTxSpec::ALL_UNSLOTTED,
                    tx_bound: 1,
                    expected_identical: true,
                },
            },
            Case {
                name: "opt1_opt3",
                config: SweepConfig::Opt1Opt3Gps,
                want: Got {
                    name: "opt1+opt3-gps",
                    retry: RetrySpec::ALL,
                    slotted: SlottedTxSpec::ALL_GPS,
                    tx_bound: 2,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt1_mix50",
                config: SweepConfig::Opt1Mix50,
                want: Got {
                    name: "opt1-mix50",
                    retry: RetrySpec::MIX_50,
                    slotted: SlottedTxSpec::OFF,
                    tx_bound: 2,
                    expected_identical: false,
                },
            },
            Case {
                name: "opt3_mix50",
                config: SweepConfig::Opt3GpsMix50,
                want: Got {
                    name: "opt3-gps-mix50",
                    retry: RetrySpec::OFF,
                    slotted: SlottedTxSpec::MIX_50,
                    tx_bound: 1,
                    expected_identical: false,
                },
            },
            Case {
                name: "both_mix50",
                config: SweepConfig::Opt1Opt3GpsMix50,
                want: Got {
                    name: "opt1+opt3-gps-mix50",
                    retry: RetrySpec::MIX_50,
                    slotted: SlottedTxSpec::MIX_50,
                    tx_bound: 2,
                    expected_identical: false,
                },
            },
        ];
        for case in cases {
            assert_eq!(
                Got {
                    name: case.config.name(),
                    retry: case.config.retry(),
                    slotted: case.config.slotted(),
                    tx_bound: case.config.tx_bound(),
                    expected_identical: case.config.expected_identical(),
                },
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn baseline_scale_matches_mesh_default() {
        assert_eq!(SweepConfig::Baseline.scale(25, 1), ScaleSpec::mesh(25, 1));
        assert_eq!(ScaleSpec::mesh(25, 1).retry, RetrySpec::OFF);
        assert_eq!(ScaleSpec::mesh(25, 1).slotted, SlottedTxSpec::OFF);
    }

    #[test]
    fn mix50_splits_with_same_hash() {
        let seed = 7u32;
        let mut retry_on = 0u32;
        let mut slotted = 0u32;
        for i in 0..100 {
            if RetrySpec::MIX_50.enabled_for(i, seed) {
                retry_on += 1;
            }
            if SlottedTxSpec::MIX_50.clock_for(i, seed).is_slotted() {
                slotted += 1;
            }
        }
        assert_eq!(
            (slotted, (40..=60).contains(&retry_on)),
            (retry_on, true),
            "retry_on={retry_on} slotted={slotted}"
        );
    }

    #[test]
    fn sweep_banner_records_commit_and_seeds() {
        assert_eq!(
            sweep_banner("0123456789abcdef0123456789abcdef01234567", &BREAK_SEEDS_CI),
            "# commit=0123456789abcdef0123456789abcdef01234567 seeds=1,7,99 n=25,50,100,200 loss=0/0,10/25 window_ms=60000 break_seeds=1,7,99"
        );
        assert_eq!(
            sweep_banner(
                "0123456789abcdef0123456789abcdef01234567",
                break_seeds(true)
            ),
            "# commit=0123456789abcdef0123456789abcdef01234567 seeds=1,7,99 n=25,50,100,200 loss=0/0,10/25 window_ms=60000 break_seeds=1,7,99,13,42,123,256"
        );
    }

    #[test]
    fn break_seeds_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            full: bool,
            want: &'static [u32],
        }
        let cases = [
            Case {
                name: "ci",
                full: false,
                want: &[1, 7, 99],
            },
            Case {
                name: "full_extends_ci",
                full: true,
                want: &[1, 7, 99, 13, 42, 123, 256],
            },
        ];
        for case in cases {
            assert_eq!(break_seeds(case.full), case.want, "{}", case.name);
        }
        assert_eq!(BREAK_SEEDS_CI, COMPARE_SEEDS);
        assert_eq!(&BREAK_SEEDS_FULL[..3], &COMPARE_SEEDS[..]);
    }

    #[test]
    fn seed_stats_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            hops: &'static [u32],
            want: Option<SeedStats>,
        }
        let cases = [
            Case {
                name: "empty",
                hops: &[],
                want: None,
            },
            Case {
                name: "single",
                hops: &[800],
                want: Some(SeedStats {
                    n: 1,
                    mean: 800,
                    min: 800,
                    max: 800,
                }),
            },
            Case {
                name: "matrix_n50_lossless",
                hops: &[500, 970, 735],
                want: Some(SeedStats {
                    n: 3,
                    mean: 735,
                    min: 500,
                    max: 970,
                }),
            },
            Case {
                name: "truncating_mean",
                hops: &[100, 101],
                want: Some(SeedStats {
                    n: 2,
                    mean: 100,
                    min: 100,
                    max: 101,
                }),
            },
            Case {
                name: "all_equal",
                hops: &[859, 859, 859],
                want: Some(SeedStats {
                    n: 3,
                    mean: 859,
                    min: 859,
                    max: 859,
                }),
            },
        ];
        for case in cases {
            assert_eq!(seed_stats(case.hops), case.want, "{}", case.name);
        }
    }

    #[test]
    fn hop_deltas_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            cfg: &'static [u32],
            baseline: &'static [u32],
            want: Option<DeltaStats>,
        }
        let cases = [
            Case {
                name: "empty",
                cfg: &[],
                baseline: &[],
                want: None,
            },
            Case {
                name: "len_mismatch",
                cfg: &[800, 900],
                baseline: &[800],
                want: None,
            },
            Case {
                name: "identical",
                cfg: &[800, 900, 700],
                baseline: &[800, 900, 700],
                want: Some(DeltaStats {
                    n: 3,
                    mean: 0,
                    min: 0,
                    max: 0,
                }),
            },
            Case {
                name: "spread_cancels",
                cfg: &[850, 850],
                baseline: &[800, 900],
                want: Some(DeltaStats {
                    n: 2,
                    mean: 0,
                    min: -50,
                    max: 50,
                }),
            },
            Case {
                name: "opt1_style_loss",
                cfg: &[476, 739, 1000],
                baseline: &[1000, 739, 1000],
                want: Some(DeltaStats {
                    n: 3,
                    mean: -174,
                    min: -524,
                    max: 0,
                }),
            },
            Case {
                name: "single_gain",
                cfg: &[889],
                baseline: &[803],
                want: Some(DeltaStats {
                    n: 1,
                    mean: 86,
                    min: 86,
                    max: 86,
                }),
            },
        ];
        for case in cases {
            assert_eq!(
                hop_deltas(case.cfg, case.baseline),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn aggregate_curve_points_table() {
        fn pt(hop: u32, util: u32, air: u64, p95: Option<u64>, beyond: u64) -> CurvePoint {
            CurvePoint {
                load: 4,
                hop_permille: hop,
                util_permille: util,
                airtime_ms: air,
                p95_ms: p95,
                beyond,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            }
        }
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            points: Vec<CurvePoint>,
            want: Option<CurvePoint>,
        }
        let a = pt(500, 10, 100, Some(10), 0);
        let b = pt(970, 30, 300, Some(30), 0);
        let c = pt(735, 20, 200, None, 1);
        let cases = [
            Case {
                name: "empty",
                points: Vec::new(),
                want: None,
            },
            Case {
                name: "single",
                points: vec![a],
                want: Some(a),
            },
            Case {
                name: "three_seeds",
                points: vec![a, b, c],
                want: Some(CurvePoint {
                    load: 4,
                    hop_permille: 735,
                    util_permille: 20,
                    airtime_ms: 200,
                    p95_ms: Some(20),
                    beyond: 1,
                    dups: 0,
                    tx_max: 1,
                    tx_bound: 1,
                    truncated: false,
                    polite: false,
                    duty: false,
                    origin_blocked: 0,
                }),
            },
        ];
        for case in cases {
            assert_eq!(
                aggregate_curve_points(&case.points),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn break_summary_uses_mean_hop() {
        let curve = [
            CurvePoint {
                load: 1,
                hop_permille: 950,
                util_permille: 0,
                airtime_ms: 0,
                p95_ms: None,
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            },
            CurvePoint {
                load: 4,
                hop_permille: 880,
                util_permille: 0,
                airtime_ms: 0,
                p95_ms: None,
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            },
            CurvePoint {
                load: 960,
                hop_permille: 400,
                util_permille: 0,
                airtime_ms: 0,
                p95_ms: None,
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                polite: false,
                duty: false,
                origin_blocked: 0,
            },
        ];
        assert_eq!(
            break_summary(&curve),
            BreakSummary {
                below_90: Some(curve[1]),
                below_50: Some(curve[2]),
            }
        );
    }

    #[test]
    fn classify_invariant_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            beyond: u64,
            dups: u64,
            tx_max: u64,
            tx_bound: u64,
            truncated: bool,
            want: Invariant,
        }
        let cases = [
            Case {
                name: "ok",
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                want: Invariant::Ok,
            },
            Case {
                name: "hop_upgrade_slack",
                beyond: 0,
                dups: 0,
                tx_max: 2,
                tx_bound: 1,
                truncated: false,
                want: Invariant::Ok,
            },
            Case {
                name: "beyond",
                beyond: 1,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                want: Invariant::Beyond,
            },
            Case {
                name: "dups",
                beyond: 0,
                dups: 1,
                tx_max: 1,
                tx_bound: 1,
                truncated: false,
                want: Invariant::Dups,
            },
            Case {
                name: "truncated",
                beyond: 0,
                dups: 0,
                tx_max: 1,
                tx_bound: 1,
                truncated: true,
                want: Invariant::Truncated,
            },
            Case {
                name: "tx_max",
                beyond: 0,
                dups: 0,
                tx_max: 3,
                tx_bound: 1,
                truncated: false,
                want: Invariant::TxMax,
            },
        ];
        for case in cases {
            assert_eq!(
                (
                    classify_invariant(
                        case.beyond,
                        case.dups,
                        case.tx_max,
                        case.tx_bound,
                        case.truncated,
                    ),
                    tx_limit(case.tx_bound),
                ),
                (case.want, case.tx_bound.saturating_add(HOP_UPGRADE_SLACK)),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn sensitivity_ok_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            got: Sensitivity,
            expected_identical: bool,
            want: bool,
        }
        let cases = [
            Case {
                name: "distinct_ok",
                got: Sensitivity::Distinct,
                expected_identical: false,
                want: true,
            },
            Case {
                name: "identical_marked",
                got: Sensitivity::Identical,
                expected_identical: true,
                want: true,
            },
            Case {
                name: "identical_unmarked",
                got: Sensitivity::Identical,
                expected_identical: false,
                want: false,
            },
            Case {
                name: "distinct_but_marked",
                got: Sensitivity::Distinct,
                expected_identical: true,
                want: false,
            },
        ];
        for case in cases {
            assert_eq!(
                sensitivity_ok(case.got, case.expected_identical),
                case.want,
                "{}",
                case.name
            );
        }
    }

    fn fp(hop_deliv: u64) -> CompareFp {
        CompareFp {
            hop_deliv,
            hop_ball: 10,
            miss_coll: 0,
            miss_loss: 0,
            tx_total: 1,
            airtime_ms: 1,
            p50: Some(1),
            p95: Some(1),
            beyond: 0,
            dups: 0,
            tx_max: 1,
            truncated: false,
        }
    }

    fn curve(load: u32, hop: u32) -> CurvePoint {
        CurvePoint {
            load,
            hop_permille: hop,
            util_permille: 0,
            airtime_ms: 0,
            p95_ms: None,
            beyond: 0,
            dups: 0,
            tx_max: 1,
            tx_bound: 1,
            truncated: false,
            polite: false,
            duty: false,
            origin_blocked: 0,
        }
    }

    #[test]
    fn collect_guard_fails_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            compare: &'static [(SweepConfig, u64)],
            curves: &'static [(SweepConfig, u32)],
            want: &'static [GuardFail],
        }
        let cases = [
            Case {
                name: "clean_distinct",
                compare: &[
                    (SweepConfig::Baseline, 10),
                    (SweepConfig::Opt1, 11),
                    (SweepConfig::Opt3Unslotted, 10),
                ],
                curves: &[
                    (SweepConfig::Baseline, 900),
                    (SweepConfig::Opt1, 800),
                    (SweepConfig::Opt3Unslotted, 900),
                ],
                want: &[],
            },
            Case {
                name: "unmarked_identical",
                compare: &[
                    (SweepConfig::Baseline, 10),
                    (SweepConfig::Opt3Gps, 10),
                    (SweepConfig::Opt3Unslotted, 10),
                ],
                curves: &[
                    (SweepConfig::Baseline, 900),
                    (SweepConfig::Opt3Gps, 900),
                    (SweepConfig::Opt3Unslotted, 900),
                ],
                want: &[GuardFail::Sensitivity {
                    config: "opt3-gps",
                    got: Sensitivity::Identical,
                }],
            },
            Case {
                name: "marked_but_distinct",
                compare: &[
                    (SweepConfig::Baseline, 10),
                    (SweepConfig::Opt3Unslotted, 11),
                ],
                curves: &[
                    (SweepConfig::Baseline, 900),
                    (SweepConfig::Opt3Unslotted, 900),
                ],
                want: &[GuardFail::Sensitivity {
                    config: "opt3-unslotted",
                    got: Sensitivity::Distinct,
                }],
            },
            Case {
                name: "compare_only_unmarked",
                compare: &[
                    (SweepConfig::Baseline, 10),
                    (SweepConfig::Opt3Gps, 10),
                    (SweepConfig::Opt3Unslotted, 10),
                ],
                curves: &[],
                want: &[GuardFail::Sensitivity {
                    config: "opt3-gps",
                    got: Sensitivity::Identical,
                }],
            },
        ];
        for case in cases {
            let compare: Vec<(SweepConfig, CompareFp)> =
                case.compare.iter().map(|(c, hop)| (*c, fp(*hop))).collect();
            let curves: Vec<(SweepConfig, CurvePoint)> = case
                .curves
                .iter()
                .map(|(c, hop)| (*c, curve(1, *hop)))
                .collect();
            assert_eq!(
                collect_guard_fails(&compare, &curves),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn collect_guard_fails_invariant_beyond() {
        let mut bad = fp(10);
        bad.beyond = 1;
        let compare = [
            (SweepConfig::Baseline, fp(10)),
            (SweepConfig::Opt3Unslotted, fp(10)),
            (SweepConfig::Opt1, bad),
        ];
        assert_eq!(
            collect_guard_fails(&compare, &[]),
            [GuardFail::Invariant {
                config: "opt1",
                kind: Invariant::Beyond,
            }]
        );
    }
}
