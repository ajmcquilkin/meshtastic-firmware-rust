// SPDX-License-Identifier: MIT OR Apache-2.0
use serde::{Deserialize, Serialize};

use crate::clock::Churn;
use crate::topology::{GeomGraph, GeomSpec};
use crate::{
    ChannelHash, Destination, Frame, Header, Hops, Instant, LocSource, NeighborInfoConfig, NodeNum,
    Outgoing, PacketId, SavedPosition, SendError, Sim, Snr, TelemetryConfig,
};

const DEFAULT_PSK: &[u8] = &[1];
const NODE_SEED_MIX: u32 = 0x9E37_79B9;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<ScenarioNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ScenarioLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub churn: Vec<ChurnEvent>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub load: LoadSchedule,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioNode {
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Xy>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub modules: NodeModules,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Xy {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeModules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hop_limit: Option<u8>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub tx_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbor_info_interval_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_interval_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_interval_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodeinfo_interval_secs: Option<u32>,
}

impl NodeModules {
    pub fn needs_boot(self) -> bool {
        self.tx_enabled
            || self.neighbor_info_interval_secs.is_some()
            || self.position_interval_secs.is_some()
            || self.telemetry_interval_secs.is_some()
            || self.nodeinfo_interval_secs.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioLink {
    pub src: usize,
    pub dst: usize,
    pub snr_db: i8,
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub rssi: i16,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub loss_percent: u8,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub delay_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChurnEvent {
    pub at_ms: u64,
    pub op: ChurnOp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChurnOp {
    Offline {
        node: usize,
    },
    Online {
        node: usize,
    },
    LinkUp {
        src: usize,
        dst: usize,
        snr_db: i8,
        #[serde(default, skip_serializing_if = "is_zero_i16")]
        rssi: i16,
        #[serde(default, skip_serializing_if = "is_zero_u8")]
        loss_percent: u8,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        delay_ms: u64,
    },
    LinkDown {
        src: usize,
        dst: usize,
    },
    LinkUpdate {
        src: usize,
        dst: usize,
        snr_db: i8,
        #[serde(default, skip_serializing_if = "is_zero_i16")]
        rssi: i16,
        #[serde(default, skip_serializing_if = "is_zero_u8")]
        loss_percent: u8,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        delay_ms: u64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadSchedule {
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<TrafficEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrafficEvent {
    pub at_ms: u64,
    pub from: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<usize>,
    #[serde(
        default = "default_hop_limit",
        skip_serializing_if = "is_default_hop_limit"
    )]
    pub hop_limit: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_hop: Option<usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub want_ack: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject: Option<InjectKind>,
    pub payload: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectKind {
    Empty,
    ShortHeader,
    JunkHeader,
    TruncatedPayload,
    HopLimitGtStart,
}

fn default_hop_limit() -> u8 {
    Hops::DEFAULT.as_u8()
}

fn is_default_hop_limit(v: &u8) -> bool {
    *v == default_hop_limit()
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

fn is_zero_i16(v: &i16) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn snr_db(snr: Snr) -> i8 {
    snr.quarter_db() / 4
}

fn interval_secs_to_ms(secs: u32) -> u64 {
    u64::from(secs).saturating_mul(1_000)
}

fn xy_to_position(xy: Xy) -> SavedPosition {
    SavedPosition {
        latitude_i: i32::try_from(xy.x).unwrap_or(i32::MAX).saturating_add(1),
        longitude_i: i32::try_from(xy.y).unwrap_or(i32::MAX).saturating_add(1),
        altitude: None,
        precision_bits: 13,
        location_source: LocSource::MANUAL,
    }
}

impl Scenario {
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_graph(graph: &GeomGraph) -> Self {
        let nodes = graph
            .pos
            .iter()
            .enumerate()
            .map(|(i, &(x, y))| ScenarioNode {
                id: u32::try_from(i).unwrap_or(u32::MAX).saturating_add(1),
                position: Some(Xy { x, y }),
                modules: NodeModules::default(),
            })
            .collect();
        let mut links = Vec::with_capacity(graph.edges.len().saturating_mul(2));
        for edge in &graph.edges {
            let snr_db = snr_db(edge.snr);
            links.push(ScenarioLink {
                src: edge.a,
                dst: edge.b,
                snr_db,
                rssi: 0,
                loss_percent: edge.loss_percent,
                delay_ms: edge.delay_ms,
            });
            links.push(ScenarioLink {
                src: edge.b,
                dst: edge.a,
                snr_db,
                rssi: 0,
                loss_percent: edge.loss_percent,
                delay_ms: edge.delay_ms,
            });
        }
        Self {
            nodes,
            links,
            churn: Vec::new(),
            load: LoadSchedule::default(),
        }
    }

    pub fn from_geom_spec(spec: GeomSpec) -> Self {
        Self::from_graph(&GeomGraph::generate(spec))
    }

    pub fn from_seed(seed: u32, n: usize) -> Self {
        Self::from_geom_spec(GeomSpec::legacy(seed, n))
    }
}

impl ChurnOp {
    pub fn to_churn(self) -> Churn {
        match self {
            Self::Offline { node } => Churn::Offline(node),
            Self::Online { node } => Churn::Online(node),
            Self::LinkUp {
                src,
                dst,
                snr_db,
                loss_percent,
                delay_ms,
                ..
            }
            | Self::LinkUpdate {
                src,
                dst,
                snr_db,
                loss_percent,
                delay_ms,
                ..
            } => Churn::LinkDirected {
                src,
                dst,
                snr: Snr::from_db(snr_db),
                loss_percent,
                delay_ms,
            },
            Self::LinkDown { src, dst } => Churn::UnlinkDirected { src, dst },
        }
    }
}

impl Sim {
    pub fn from_scenario(scenario: &Scenario, runtime_seed: u32) -> Self {
        let mut sim = Self::new(runtime_seed);
        for (i, node) in scenario.nodes.iter().enumerate() {
            let num = NodeNum::new(node.id).unwrap_or(NodeNum::ONE);
            let node_seed = runtime_seed ^ (i as u32).wrapping_mul(NODE_SEED_MIX);
            let _ = sim.add_node(num, node_seed, DEFAULT_PSK);
        }
        for link in &scenario.links {
            sim.link_directed(
                link.src,
                link.dst,
                Snr::from_db(link.snr_db),
                link.loss_percent,
                link.delay_ms,
            );
        }
        for event in &scenario.churn {
            sim.schedule(Instant::from_millis(event.at_ms), event.op.to_churn());
        }
        for (i, node) in scenario.nodes.iter().enumerate() {
            sim.apply_scenario_node(i, node);
        }
        sim
    }

    fn apply_scenario_node(&mut self, i: usize, node: &ScenarioNode) {
        let modules = node.modules;
        if let Some(hops) = modules.hop_limit {
            self.set_max_hop_limit(i, Hops::new(hops).unwrap_or(Hops::DEFAULT));
        }
        if !modules.needs_boot() {
            return;
        }
        self.set_tx_enabled(i, modules.tx_enabled);
        if modules.neighbor_info_interval_secs.is_some() || modules.tx_enabled {
            self.set_neighbor_info(
                i,
                Instant::ZERO,
                NeighborInfoConfig {
                    enabled: true,
                    update_interval_secs: modules.neighbor_info_interval_secs.unwrap_or(0),
                    transmit_over_lora: true,
                },
            );
        }
        if let Some(secs) = modules.telemetry_interval_secs {
            self.set_telemetry_config(
                i,
                Instant::ZERO,
                TelemetryConfig {
                    enabled: true,
                    device_update_interval_secs: secs,
                },
            );
        }
        if let Some(secs) = modules.position_interval_secs {
            self.set_position_interval_ms(i, interval_secs_to_ms(secs));
            if let Some(xy) = node.position {
                self.set_position(i, Some(xy_to_position(xy)));
            }
        }
        if let Some(secs) = modules.nodeinfo_interval_secs {
            self.set_nodeinfo_interval_ms(i, interval_secs_to_ms(secs));
        }
        self.boot(i, Instant::ZERO);
    }

    pub fn apply_load(&mut self, load: &LoadSchedule) -> Result<(), SendError> {
        let mut events = load.events.clone();
        events.sort_by_key(|e| e.at_ms);
        for event in &events {
            let at = Instant::from_millis(event.at_ms);
            if at > Instant::ZERO {
                self.run_until(at);
            }
            self.apply_traffic(event, at)?;
        }
        self.run_until(Instant::from_millis(load.duration_ms));
        Ok(())
    }

    pub(crate) fn apply_traffic(
        &mut self,
        event: &TrafficEvent,
        at: Instant,
    ) -> Result<(), SendError> {
        if let Some(kind) = event.inject {
            return self.inject_adversarial(event, at, kind);
        }
        if let Some(next_idx) = event.next_hop {
            return self.inject_named_next_hop(event, at, next_idx);
        }
        let dest = match event.dest {
            None => Destination::BROADCAST,
            Some(idx) => Destination::from(self.node(idx).ok_or(SendError::Dest)?.num()),
        };
        let hop_limit = Hops::new(event.hop_limit).unwrap_or(Hops::DEFAULT);
        let result = if event.want_ack {
            let mut msg = Outgoing::text(dest, hop_limit, event.payload.as_bytes());
            msg.want_ack = true;
            self.send(event.from, at, &msg)
        } else {
            self.send_text(event.from, at, dest, hop_limit, event.payload.as_bytes())
        };
        match result {
            Ok(_) | Err(SendError::Airtime | SendError::QueueFull) => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn inject_adversarial(
        &mut self,
        event: &TrafficEvent,
        at: Instant,
        kind: InjectKind,
    ) -> Result<(), SendError> {
        let from = self.node(event.from).ok_or(SendError::Dest)?.num();
        let target = event.dest.unwrap_or(event.from);
        let bytes = adversarial_bytes(kind, from);
        self.inject_rx(target, at, &bytes, Snr::from_db(8));
        Ok(())
    }

    fn inject_named_next_hop(
        &mut self,
        event: &TrafficEvent,
        at: Instant,
        next_idx: usize,
    ) -> Result<(), SendError> {
        let origin = self.node(event.from).ok_or(SendError::Dest)?.num();
        let named = self.node(next_idx).ok_or(SendError::Dest)?.num();
        let hop_limit = Hops::new(event.hop_limit).unwrap_or(Hops::DEFAULT);
        let id = PacketId::new(u32::try_from(event.at_ms.saturating_add(1)).unwrap_or(1))
            .unwrap_or(PacketId::ONE);
        let frame = Frame::new(
            &Header {
                to: Destination::BROADCAST,
                from: origin,
                id: Some(id),
                hop_limit,
                hop_start: hop_limit,
                want_ack: false,
                via_mqtt: false,
                channel: ChannelHash::new(8),
                next_hop: Some(named.relay_byte()),
                relay_node: None,
            },
            event.payload.as_bytes(),
        )
        .map_err(|_| SendError::PayloadTooLong)?;
        let peers: Vec<(usize, Snr)> = self
            .neighbors(event.from)
            .iter()
            .map(|link| (link.peer, link.snr))
            .collect();
        for (peer, snr) in peers {
            self.note_rf_rx(peer, event.from, at);
            self.inject_rx(peer, at, frame.as_bytes(), snr);
        }
        Ok(())
    }
}

fn write_u32_le(buf: &mut [u8], at: usize, v: u32) {
    let bytes = v.to_le_bytes();
    if let Some(dst) = buf.get_mut(at..at.saturating_add(4))
        && dst.len() == bytes.len()
    {
        dst.copy_from_slice(&bytes);
    }
}

fn adversarial_bytes(kind: InjectKind, from: NodeNum) -> Vec<u8> {
    match kind {
        InjectKind::Empty => Vec::new(),
        InjectKind::ShortHeader => vec![0; 7],
        InjectKind::JunkHeader => vec![0xFF; 16],
        InjectKind::TruncatedPayload => {
            let mut buf = vec![0u8; 20];
            write_u32_le(&mut buf, 4, from.get());
            buf
        }
        InjectKind::HopLimitGtStart => {
            let mut buf = vec![0u8; 16];
            write_u32_le(&mut buf, 0, Destination::BROADCAST.as_u32());
            write_u32_le(&mut buf, 4, from.get());
            write_u32_le(&mut buf, 8, 1);
            if let Some(slot) = buf.get_mut(12) {
                *slot = 7 | (1 << 5);
            }
            if let Some(slot) = buf.get_mut(13) {
                *slot = 8;
            }
            buf
        }
    }
}

pub fn run_scenario(scenario: &Scenario, runtime_seed: u32) -> Result<Sim, SendError> {
    let mut sim = Sim::from_scenario(scenario, runtime_seed);
    sim.apply_load(&scenario.load)?;
    Ok(sim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_json_is_default_scenario() {
        let got = Scenario::from_json("{}").expect("json");
        assert_eq!(got, Scenario::default());
        assert_eq!(got.to_json().expect("ser"), "{}");
    }
}
