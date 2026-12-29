// SPDX-License-Identifier: MIT OR Apache-2.0
//! Deterministic discrete-event multi-node virtual RF simulator.

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod battery;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod client;
mod clock;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod digest;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod metrics;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod node_store;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod radio;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod rng;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod scale;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod sweep;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod time;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod topology;

use mesh_data::HeardSlot;
use mesh_node::{ChannelCipher, Delivery, Effect, Event, Leg, Node, Signal, TxReport};
use mesh_router::Modem;

pub use battery::SimBattery;
pub use client::{LoggedDelivery, LoggedDrop, LoggedTx, decode_text, parse_frame};
pub use digest::EventLogHash;
pub use mesh_data::{Data, Owner, PortNum, RouteDiscovery, RoutingError};
pub use mesh_node::{
    ACK_RETRIES, AIRTIME_LIMIT_PERCENT, Instant, MAX_FRAME, MAX_PAYLOAD, NODEINFO_INTERVAL_MS,
    Outgoing, SendError, Snr, TX_QUEUE,
};
pub use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops, NodeNum, PacketId, RelayByte};
pub use metrics::{
    FloodMatch, Metrics, classify_flood, classify_hop_miss, duplicate_extras, percentile,
    ratio_permille, receive_hop_budget,
};
pub use node_store::{STORE, SimStore};
pub use radio::{DropReason, Link};
pub use rng::XorShift32;
pub use scale::{ScaleOutcome, ScaleSpec, mesh_radius, run_scale};
pub use sweep::{
    AggMetrics, BREAK_SEEDS_CI, BREAK_SEEDS_FULL, BreakSummary, COMPARE_IMPAIRMENTS, COMPARE_SEEDS,
    COMPARE_SIZES, CompareFp, CurvePoint, DeltaStats, GuardFail, HOP_UPGRADE_SLACK, Invariant,
    LoadSpec, MS_PER_HOUR, SeedStats, Sensitivity, SweepConfig, THRESHOLD_50, THRESHOLD_90,
    aggregate_curve_points, break_seeds, break_summary, classify_invariant, collect_guard_fails,
    concurrent_steps, degree_steps, first_below, floods_in_window, hop_deltas, origin_index,
    rate_steps, run_compare, run_loaded, seed_stats, sensitivity_of, sensitivity_ok, size_steps,
    sweep_banner, tx_limit,
};
pub use time::SimTime;
pub use topology::{
    GeomEdge, GeomGraph, GeomSpec, connected_component, edge_count_at_radius, hop_distances,
    integer_sqrt, mean_degree_milli, radius_for_mean_degree, radius_matching_degree,
};

use clock::{EventClock, Kind};
use digest::{
    EventLog, KIND_CAD, KIND_DELIVER, KIND_DROP_COLLISION, KIND_DROP_LOSS, KIND_RX, KIND_TRUNCATED,
    KIND_TX, KIND_TX_DONE, KIND_WAKE_IDLE, KIND_WAKE_RESCHEDULE, KIND_WAKE_TICK, LogEvent,
};
use radio::Medium;

const EVENT_CAP: u64 = 50_000;

type SimNode = Node<ChannelCipher, SimStore, XorShift32, battery::SimBattery>;

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Sim {
    nodes: Vec<SimNode>,
    radio: Medium,
    clock: EventClock,
    pub deliveries: Vec<LoggedDelivery>,
    pub heard: Vec<HeardSlot>,
    pub txs: Vec<LoggedTx>,
    pub drops: Vec<LoggedDrop>,
    events: u64,
    event_cap: u64,
    truncated: bool,
    log: EventLog,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl Sim {
    pub fn new(seed: u32) -> Self {
        Self {
            nodes: Vec::new(),
            radio: Medium::new(seed),
            clock: EventClock::new(),
            deliveries: Vec::new(),
            heard: Vec::new(),
            txs: Vec::new(),
            drops: Vec::new(),
            events: 0,
            event_cap: EVENT_CAP,
            truncated: false,
            log: EventLog::new(),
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

    pub fn event_log_hash(&self) -> EventLogHash {
        self.log.finish()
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
        Ok(idx)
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
        self.log_rx(now, 0, i, bytes, snr);
        self.apply(
            i,
            now,
            0,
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
                self.log.event(LogEvent {
                    extra: u32::try_from(self.events).unwrap_or(u32::MAX),
                    ..LogEvent::new(ev.at, ev.seq, 0, KIND_TRUNCATED)
                });
                break;
            }
            match ev.kind {
                Kind::Wake(i) => {
                    let wake = self.nodes.get(i).and_then(|n| n.next_wake());
                    match wake {
                        None => {
                            self.log
                                .event(LogEvent::new(ev.at, ev.seq, i, KIND_WAKE_IDLE));
                        }
                        Some(w) => {
                            if w > ev.at {
                                self.log.event(LogEvent::new(
                                    ev.at,
                                    ev.seq,
                                    i,
                                    KIND_WAKE_RESCHEDULE,
                                ));
                                self.clock.push(w, Kind::Wake(i));
                            } else {
                                self.log
                                    .event(LogEvent::new(ev.at, ev.seq, i, KIND_WAKE_TICK));
                                self.apply(i, ev.at, ev.seq, Event::Tick);
                            }
                        }
                    }
                }
                Kind::TxDone { sender, bytes } => {
                    self.log_tx_done(ev.at, ev.seq, sender, &bytes);
                    self.apply(
                        sender,
                        ev.at,
                        ev.seq,
                        Event::TxReport(TxReport::lora_only(Leg::Sent)),
                    );
                    self.spread(sender, ev.at, ev.seq, &bytes);
                    self.radio.prune(ev.at);
                }
                Kind::Rx { node, bytes, snr } => {
                    self.log_rx(ev.at, ev.seq, node, &bytes, snr);
                    self.apply(
                        node,
                        ev.at,
                        ev.seq,
                        Event::Received {
                            bytes: &bytes,
                            signal: Signal::from_snr(snr),
                        },
                    );
                }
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

    fn spread(&mut self, sender: usize, now: Instant, seq: u64, bytes: &[u8]) {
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
        let hop = parsed
            .map(|header| header.hop_limit.as_u8())
            .unwrap_or(0xFF);
        let origin = parsed.map(|header| header.from);
        let sender_num = self.nodes.get(sender).map(|n| n.num());
        for offer in self.radio.spread(sender, start, now) {
            if let Some(reason) = offer.drop {
                let kind = match reason {
                    DropReason::Loss => KIND_DROP_LOSS,
                    DropReason::Collision => KIND_DROP_COLLISION,
                };
                self.log.event(LogEvent {
                    packet_id: PacketId::to_wire(packet_id),
                    hop,
                    ..LogEvent::new(now, seq, offer.peer, kind)
                });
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
                self.log_rx(at, seq, offer.peer, bytes, offer.snr);
                self.apply(
                    offer.peer,
                    at,
                    seq,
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

    fn apply(&mut self, i: usize, now: Instant, seq: u64, event: Event<'_>) {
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
                self.log.event(LogEvent {
                    extra: u32::from(busy),
                    ..LogEvent::new(now, seq, i, KIND_CAD)
                });
                self.apply(i, now, seq, Event::CadDone { busy });
                return;
            }
            Pending::Tx {
                bytes,
                air,
                header,
                sender,
            } => {
                let (packet_id, hop) = match header {
                    Some(h) => (PacketId::to_wire(h.id), h.hop_limit.as_u8()),
                    None => (0, 0xFF),
                };
                self.log.event(LogEvent {
                    packet_id,
                    hop,
                    extra: air,
                    ..LogEvent::new(now, seq, i, KIND_TX)
                });
                self.log.payload(&bytes);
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
            Pending::Deliver {
                header,
                plaintext,
                node,
            } => {
                self.log.event(LogEvent {
                    packet_id: PacketId::to_wire(header.id),
                    hop: header.hop_limit.as_u8(),
                    extra: u32::try_from(plaintext.len()).unwrap_or(u32::MAX),
                    ..LogEvent::new(now, seq, i, KIND_DELIVER)
                });
                self.log.payload(&plaintext);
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

    fn log_tx_done(&mut self, at: Instant, seq: u64, node: usize, bytes: &[u8]) {
        let (packet_id, hop) = frame_id_hop(bytes);
        self.log.event(LogEvent {
            packet_id,
            hop,
            extra: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            ..LogEvent::new(at, seq, node, KIND_TX_DONE)
        });
        self.log.payload(bytes);
    }

    fn log_rx(&mut self, at: Instant, seq: u64, node: usize, bytes: &[u8], snr: Snr) {
        let (packet_id, hop) = frame_id_hop(bytes);
        self.log.event(LogEvent {
            packet_id,
            hop,
            extra: u32::from(snr.quarter_db().cast_unsigned()),
            ..LogEvent::new(at, seq, node, KIND_RX)
        });
        self.log.payload(bytes);
    }

    fn schedule_wake(&mut self, i: usize, now: Instant) {
        let Some(node) = self.nodes.get(i) else {
            return;
        };
        if let Some(w) = node.next_wake() {
            let at = if w < now { now } else { w };
            self.clock.push(at, Kind::Wake(i));
        }
    }
}

fn frame_id_hop(bytes: &[u8]) -> (u32, u8) {
    match Frame::parse(bytes)
        .ok()
        .and_then(|frame| frame.header().ok())
    {
        Some(header) => (PacketId::to_wire(header.id), header.hop_limit.as_u8()),
        None => (0, 0xFF),
    }
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub fn relay_byte(num: NodeNum) -> RelayByte {
    num.relay_byte()
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub fn geometric_topology(spec: GeomSpec) -> Sim {
    Sim::from_geom(&GeomGraph::generate(spec))
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub fn random_topology(seed: u32, n: usize) -> Sim {
    geometric_topology(GeomSpec::legacy(seed, n))
}
