// SPDX-License-Identifier: MIT OR Apache-2.0
//! Deterministic discrete-event multi-node virtual RF simulator.

mod battery;
mod client;
mod clock;
mod metrics;
mod node_store;
mod radio;
mod rng;
mod scale;
mod slotted;
mod sweep;
mod topology;

use mesh_data::HeardSlot;
use mesh_node::{ChannelCipher, Delivery, Effect, Event, Leg, Node, Signal, TxReport};
use mesh_router::Modem;

pub use battery::SimBattery;
pub use client::{LoggedDelivery, LoggedDrop, LoggedTx, decode_text, parse_frame};
pub use mesh_data::{Data, Owner, PortNum, RouteDiscovery, RoutingError};
pub use mesh_node::{
    ACK_RETRIES, AIRTIME_LIMIT_PERCENT, Instant, MAX_FRAME, MAX_PAYLOAD, NODEINFO_INTERVAL_MS,
    Outgoing, RELAY_RETRY_UTIL_PERCENT, SendError, Snr, TX_QUEUE,
};
pub use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops, NodeNum, PacketId, RelayByte};
pub use metrics::{
    FloodMatch, Metrics, classify_flood, classify_hop_miss, duplicate_extras, percentile,
    ratio_permille, receive_hop_budget,
};
pub use node_store::{STORE, SimStore};
pub use radio::{DropReason, Link};
pub use rng::XorShift32;
pub use scale::{RetrySpec, ScaleOutcome, ScaleSpec, mesh_radius, run_scale};
pub use slotted::{
    GPS_PPS_ERROR_US, NTP_ERROR_US, NodeClock, SlottedTxSpec, mix_permille, next_slot_ms,
    slot_time_ms,
};
pub use sweep::{
    AggMetrics, BREAK_SEEDS_CI, BREAK_SEEDS_FULL, BreakSummary, COMPARE_IMPAIRMENTS, COMPARE_SEEDS,
    COMPARE_SIZES, CompareFp, CurvePoint, DeltaStats, GuardFail, HOP_UPGRADE_SLACK, Invariant,
    LoadSpec, MS_PER_HOUR, SeedStats, Sensitivity, SweepConfig, THRESHOLD_50, THRESHOLD_90,
    aggregate_curve_points, break_seeds, break_summary, classify_invariant, collect_guard_fails,
    concurrent_steps, degree_steps, first_below, floods_in_window, hop_deltas, origin_index,
    rate_steps, run_compare, run_loaded, seed_stats, sensitivity_of, sensitivity_ok, size_steps,
    sweep_banner, tx_limit,
};
pub use topology::{
    GeomEdge, GeomGraph, GeomSpec, connected_component, edge_count_at_radius, hop_distances,
    integer_sqrt, mean_degree_milli, radius_for_mean_degree, radius_matching_degree,
};

use clock::{EventClock, Kind};
use radio::Medium;

const EVENT_CAP: u64 = 50_000;

type SimNode = Node<ChannelCipher, SimStore, XorShift32, battery::SimBattery>;

pub struct Sim {
    seed: u32,
    nodes: Vec<SimNode>,
    radio: Medium,
    clock: EventClock,
    clocks: Vec<NodeClock>,
    slotted: SlottedTxSpec,
    pub deliveries: Vec<LoggedDelivery>,
    pub heard: Vec<HeardSlot>,
    pub txs: Vec<LoggedTx>,
    pub drops: Vec<LoggedDrop>,
    events: u64,
    event_cap: u64,
    truncated: bool,
}

impl Sim {
    pub fn new(seed: u32) -> Self {
        Self {
            seed,
            nodes: Vec::new(),
            radio: Medium::new(seed),
            clock: EventClock::new(),
            clocks: Vec::new(),
            slotted: SlottedTxSpec::OFF,
            deliveries: Vec::new(),
            heard: Vec::new(),
            txs: Vec::new(),
            drops: Vec::new(),
            events: 0,
            event_cap: EVENT_CAP,
            truncated: false,
        }
    }

    pub fn from_geom(graph: &GeomGraph) -> Self {
        let mut sim = Self::new(graph.spec.seed);
        for i in 0..graph.spec.n {
            let num = NodeNum::new((i as u32).saturating_add(1)).unwrap_or(NodeNum::ONE);
            let node_seed = graph.spec.seed ^ (i as u32).wrapping_mul(0x9E37_79B9);
            let _ = sim.add_node(num, node_seed, &[1]);
        }
        for edge in &graph.edges {
            sim.link(edge.a, edge.b, edge.snr, edge.loss_percent, edge.delay_ms);
        }
        sim
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn neighbors(&self, i: usize) -> &[Link] {
        self.radio.neighbors(i)
    }

    pub fn event_count(&self) -> u64 {
        self.events
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn set_event_cap(&mut self, cap: u64) {
        self.event_cap = cap;
    }

    pub fn add_node(
        &mut self,
        num: NodeNum,
        seed: u32,
        psk: &[u8],
    ) -> Result<usize, mesh_crypto::PskError> {
        let cipher = ChannelCipher::psk("LongFast", psk)?;
        let node = Node::new(
            num,
            Modem::LONG_FAST,
            cipher,
            SimStore::new(),
            XorShift32::new(seed),
        );
        let idx = self.nodes.len();
        self.nodes.push(node);
        self.radio.add_node();
        self.clocks.push(self.slotted.clock_for(idx, self.seed));
        Ok(idx)
    }

    pub fn set_slotted(&mut self, spec: SlottedTxSpec) {
        self.slotted = spec;
        self.clocks.clear();
        for i in 0..self.nodes.len() {
            self.clocks.push(spec.clock_for(i, self.seed));
        }
    }

    pub fn set_retry(&mut self, spec: crate::RetrySpec) {
        let seed = self.seed;
        for (i, node) in self.nodes.iter_mut().enumerate() {
            node.set_relay_retry(spec.enabled_for(i, seed));
        }
    }

    pub fn set_node_clock(&mut self, i: usize, clock: NodeClock) {
        if let Some(slot) = self.clocks.get_mut(i) {
            *slot = clock;
        }
    }

    pub fn node_clock(&self, i: usize) -> NodeClock {
        self.clocks.get(i).copied().unwrap_or(NodeClock::Unslotted)
    }

    pub fn slotted(&self) -> SlottedTxSpec {
        self.slotted
    }

    pub fn link(&mut self, a: usize, b: usize, snr: Snr, loss_percent: u8, delay_ms: u64) {
        self.radio.link(a, b, snr, loss_percent, delay_ms);
    }

    pub fn node(&self, i: usize) -> Option<&SimNode> {
        self.nodes.get(i)
    }

    pub fn collisions(&self) -> u64 {
        self.radio.collisions
    }

    pub fn queues_drained(&self, until: Instant) -> bool {
        (0..self.node_count()).all(|i| {
            self.node(i).is_some_and(|n| match n.next_wake() {
                None => true,
                Some(w) => w > until,
            })
        })
    }

    pub fn hop_limit_increased(&self) -> bool {
        self.txs
            .iter()
            .any(|t| t.header.hop_limit.as_u8() > t.header.hop_start.as_u8())
            || self
                .deliveries
                .iter()
                .any(|d| d.header.hop_limit.as_u8() > d.header.hop_start.as_u8())
    }

    pub fn send_text(
        &mut self,
        i: usize,
        now: Instant,
        dest: Destination,
        hop_limit: Hops,
        text: &[u8],
    ) -> Result<PacketId, SendError> {
        self.send(i, now, &Outgoing::text(dest, hop_limit, text))
    }

    pub fn send(
        &mut self,
        i: usize,
        now: Instant,
        msg: &Outgoing<'_>,
    ) -> Result<PacketId, SendError> {
        let node = self.nodes.get_mut(i).ok_or(SendError::Dest)?;
        let id = node.send(now, msg)?;
        self.schedule_wake(i, now);
        Ok(id)
    }

    pub fn boot(&mut self, i: usize, now: Instant) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.boot(now);
            self.schedule_wake(i, now);
        }
    }

    pub fn set_owner(&mut self, i: usize, owner: Owner) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_owner(owner);
        }
    }

    pub fn set_max_hop_limit(&mut self, i: usize, hops: Hops) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_max_hop_limit(hops);
        }
    }

    pub fn note_airtime(&mut self, i: usize, now: Instant, len: usize) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.note_airtime(now, len);
        }
    }

    pub fn inject_rx(&mut self, i: usize, now: Instant, bytes: &[u8], snr: Snr) {
        self.apply(
            i,
            now,
            Event::Received {
                bytes,
                signal: Signal::from_snr(snr),
            },
        );
    }

    pub fn run_until(&mut self, until: Instant) {
        while let Some(ev) = self.clock.pop() {
            if ev.at > until {
                self.clock.push(ev.at, ev.kind);
                break;
            }
            self.events = self.events.saturating_add(1);
            if self.events > self.event_cap {
                self.truncated = true;
                break;
            }
            match ev.kind {
                Kind::Wake(i) => {
                    let wake = self.nodes.get(i).and_then(|n| n.next_wake());
                    match wake {
                        None => {}
                        Some(w) => {
                            let at = self.slot_gate(i, w);
                            if at > ev.at {
                                self.clock.push(at, Kind::Wake(i));
                            } else {
                                self.apply(i, ev.at, Event::Tick);
                            }
                        }
                    }
                }
                Kind::TxDone { sender, bytes } => {
                    self.apply(
                        sender,
                        ev.at,
                        Event::TxReport(TxReport::lora_only(Leg::Sent)),
                    );
                    self.spread(sender, ev.at, &bytes);
                    self.radio.prune(ev.at);
                }
                Kind::HeldTx {
                    sender,
                    bytes,
                    air,
                    header,
                    sender_num,
                } => {
                    self.begin_held_tx(sender, ev.at, bytes, air, header, sender_num);
                    self.schedule_wake(sender, ev.at);
                }
                Kind::Rx { node, bytes, snr } => self.apply(
                    node,
                    ev.at,
                    Event::Received {
                        bytes: &bytes,
                        signal: Signal::from_snr(snr),
                    },
                ),
            }
        }
        self.radio.prune(until);
    }

    pub fn air_records(&self) -> usize {
        self.radio.air_len()
    }

    pub fn tx_count(&self) -> usize {
        self.txs.len()
    }

    pub fn deliveries_for(&self, num: NodeNum) -> impl Iterator<Item = &LoggedDelivery> {
        self.deliveries.iter().filter(move |d| d.node == num)
    }

    pub fn trace(&self) -> Vec<(u64, u32, u32, u8)> {
        self.txs
            .iter()
            .map(|t| {
                (
                    t.at.as_millis(),
                    t.sender.get(),
                    PacketId::to_wire(t.header.id),
                    t.header.hop_limit.as_u8(),
                )
            })
            .collect()
    }

    fn spread(&mut self, sender: usize, now: Instant, bytes: &[u8]) {
        let air = self
            .nodes
            .get(sender)
            .map(|n| n.modem().airtime_ms(bytes.len()))
            .unwrap_or(0);
        let start = Instant::from_millis(now.as_millis().saturating_sub(u64::from(air)));
        let parsed = Frame::parse(bytes)
            .ok()
            .and_then(|frame| frame.header().ok());
        let packet_id = parsed.and_then(|header| header.id);
        let origin = parsed.map(|header| header.from);
        let sender_num = self.nodes.get(sender).map(|n| n.num());
        for offer in self.radio.spread(sender, start, now) {
            if let Some(reason) = offer.drop {
                if let (Some(radio), Some(peer)) =
                    (sender_num, self.nodes.get(offer.peer).map(|n| n.num()))
                {
                    self.drops.push(LoggedDrop {
                        sender: radio,
                        from: origin.unwrap_or(radio),
                        peer,
                        packet_id,
                        reason,
                    });
                }
                continue;
            }
            let at = now.saturating_add_millis(offer.delay_ms);
            if offer.delay_ms == 0 {
                self.apply(
                    offer.peer,
                    at,
                    Event::Received {
                        bytes,
                        signal: Signal::from_snr(offer.snr),
                    },
                );
            } else {
                self.clock.push(
                    at,
                    Kind::Rx {
                        node: offer.peer,
                        bytes: bytes.to_vec(),
                        snr: offer.snr,
                    },
                );
            }
        }
    }

    fn apply(&mut self, i: usize, now: Instant, event: Event<'_>) {
        enum Pending {
            Tx {
                bytes: Vec<u8>,
                air: u32,
                header: Option<Header>,
                sender: NodeNum,
            },
            Deliver {
                header: Header,
                plaintext: Vec<u8>,
                node: NodeNum,
            },
            Cad {
                busy: bool,
            },
            None,
        }
        let cad_busy = self.radio.cad_busy(i, now);
        let (pending, heard) = {
            let Some(node) = self.nodes.get_mut(i) else {
                return;
            };
            let sender = node.num();
            let modem = node.modem();
            match node.step(now, event) {
                Some(Effect::Cad) => (Pending::Cad { busy: cad_busy }, None),
                Some(Effect::Transmit(frame)) => (
                    Pending::Tx {
                        bytes: frame.as_bytes().to_vec(),
                        air: modem.airtime_ms(frame.len()),
                        header: frame.header().ok(),
                        sender,
                    },
                    None,
                ),
                Some(Effect::Received(rx)) => {
                    let slot = rx.to_slot();
                    let pending = match rx.stock_delivery() {
                        Some(Delivery { header, plaintext }) => Pending::Deliver {
                            header,
                            plaintext: plaintext.to_vec(),
                            node: sender,
                        },
                        None => Pending::None,
                    };
                    (pending, slot)
                }
                None => (Pending::None, None),
            }
        };
        if let Some(slot) = heard {
            self.heard.push(slot);
        }
        match pending {
            Pending::Cad { busy } => {
                self.apply(i, now, Event::CadDone { busy });
                return;
            }
            Pending::Tx {
                bytes,
                air,
                header,
                sender,
            } => {
                let start = self.slot_gate(i, now);
                if start > now {
                    self.clock.push(
                        start,
                        Kind::HeldTx {
                            sender: i,
                            bytes,
                            air,
                            header,
                            sender_num: sender,
                        },
                    );
                } else {
                    self.begin_held_tx(i, now, bytes, air, header, sender);
                }
            }
            Pending::Deliver {
                header,
                plaintext,
                node,
            } => {
                self.deliveries.push(LoggedDelivery {
                    at: now,
                    node,
                    header,
                    plaintext,
                });
            }
            Pending::None => {}
        }
        self.schedule_wake(i, now);
    }

    fn schedule_wake(&mut self, i: usize, now: Instant) {
        let Some(node) = self.nodes.get(i) else {
            return;
        };
        if let Some(w) = node.next_wake() {
            let at = if w < now { now } else { w };
            self.clock.push(self.slot_gate(i, at), Kind::Wake(i));
        }
    }

    fn slot_gate(&self, i: usize, at: Instant) -> Instant {
        match self.clocks.get(i) {
            Some(NodeClock::Slotted { error_us }) => {
                Instant::from_millis(next_slot_ms(at.as_millis(), *error_us, self.slot_ms()))
            }
            Some(NodeClock::Unslotted) | None => at,
        }
    }

    fn slot_ms(&self) -> u32 {
        self.nodes
            .first()
            .map(|n| n.modem().slot_time_ms())
            .unwrap_or_else(slot_time_ms)
    }

    fn begin_held_tx(
        &mut self,
        i: usize,
        now: Instant,
        bytes: Vec<u8>,
        air: u32,
        header: Option<Header>,
        sender: NodeNum,
    ) {
        if let Some(header) = header {
            self.txs.push(LoggedTx {
                at: now,
                sender,
                header,
                airtime_ms: air,
            });
        }
        let done_at = now.saturating_add_millis(u64::from(air));
        self.radio.begin_tx(i, now, done_at);
        self.clock.push(done_at, Kind::TxDone { sender: i, bytes });
    }
}

pub fn relay_byte(num: NodeNum) -> RelayByte {
    num.relay_byte()
}

pub fn geometric_topology(spec: GeomSpec) -> Sim {
    Sim::from_geom(&GeomGraph::generate(spec))
}

pub fn random_topology(seed: u32, n: usize) -> Sim {
    geometric_topology(GeomSpec::legacy(seed, n))
}
