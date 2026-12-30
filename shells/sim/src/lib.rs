// SPDX-License-Identifier: MIT OR Apache-2.0
//! Deterministic discrete-event multi-node virtual RF simulator.

mod battery;
mod client;
mod clock;
mod digest;
mod invariants;
mod metrics;
mod node_store;
mod radio;
mod rng;
mod scale;
mod scenario;
mod scenario_gen;
mod sweep;
mod time;
mod topology;

use mesh_data::HeardSlot;
use mesh_node::{
    ChannelCipher, Cipher, Delivery, Effect, Event, Leg, Node, PayloadBuf, Signal, TxReport,
};
use mesh_router::Modem;

pub use battery::SimBattery;
pub use client::{LoggedDelivery, LoggedDrop, LoggedTx, decode_text, parse_frame};
pub use digest::EventLogHash;
pub use invariants::{TickInvariant, Violation, ViolationDetail, run_with_invariants};
pub use mesh_data::{
    Data, LocSource, NeighborInfoConfig, Owner, PortNum, RouteDiscovery, RoutingError,
    SavedPosition, TelemetryConfig,
};
pub use mesh_node::{
    ACK_RETRIES, AIRTIME_LIMIT_PERCENT, Instant, MAX_FRAME, MAX_NEIGHBORS, MAX_PAYLOAD,
    NODEINFO_INTERVAL_MS, Neighbors, Outgoing, SendError, Snr, TX_QUEUE, max_age_ms,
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
pub use scenario::{
    ChurnEvent, ChurnOp, InjectKind, LoadSchedule, NodeModules, Scenario, ScenarioLink,
    ScenarioNode, TrafficEvent, Xy, run_scenario,
};
pub use scenario_gen::{
    CorpusCase, GenSpec, HarshClass, Recipe, generate, generate_with_recipe, protocol_kinds,
    shrink, shrink_with,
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
pub use time::SimTime;
pub use topology::{
    GeomEdge, GeomGraph, GeomSpec, connected_component, edge_count_at_radius, hop_distances,
    integer_sqrt, mean_degree_milli, radius_for_mean_degree, radius_matching_degree,
};

use clock::{EventClock, Kind};
use digest::{
    EventLog, KIND_CAD, KIND_CHURN_LINK, KIND_CHURN_LINK_DIRECTED, KIND_CHURN_OFFLINE,
    KIND_CHURN_ONLINE, KIND_CHURN_UNLINK, KIND_CHURN_UNLINK_DIRECTED, KIND_DELIVER,
    KIND_DROP_COLLISION, KIND_DROP_LOSS, KIND_RX, KIND_RX_OFFLINE, KIND_TRUNCATED, KIND_TX,
    KIND_TX_DONE, KIND_WAKE_IDLE, KIND_WAKE_OFFLINE, KIND_WAKE_RESCHEDULE, KIND_WAKE_TICK,
    LogEvent,
};
use invariants::merge_unique;
use radio::Medium;

pub use clock::Churn;

const EVENT_CAP: u64 = 50_000;

type SimNode = Node<ChannelCipher, SimStore, XorShift32, battery::SimBattery>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeighborSnap {
    pub num: u32,
    pub last_heard_ms: u64,
    pub snr_quarter_db: i8,
    pub interval_secs: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleState {
    pub hop_limit: u8,
    pub owner: Owner,
    pub position: Option<SavedPosition>,
    pub neighbors: Vec<NeighborSnap>,
    pub next_wake_ms: Option<u64>,
    pub nodeinfo_wake_ms: Option<u64>,
    pub neighborinfo_wake_ms: Option<u64>,
    pub telemetry_wake_ms: Option<u64>,
    pub position_wake_ms: Option<u64>,
}

pub struct Sim {
    nodes: Vec<SimNode>,
    radio: Medium,
    clock: EventClock,
    online: Vec<bool>,
    pub deliveries: Vec<LoggedDelivery>,
    pub heard: Vec<HeardSlot>,
    pub txs: Vec<LoggedTx>,
    pub drops: Vec<LoggedDrop>,
    events: u64,
    event_cap: u64,
    truncated: bool,
    log: EventLog,
    rf_last: Vec<Vec<Option<Instant>>>,
    ever_link: Vec<Vec<bool>>,
    last_expired: Vec<Option<Instant>>,
    nodeinfo_interval_ms: Vec<u64>,
}

impl Sim {
    pub fn new(seed: u32) -> Self {
        Self {
            nodes: Vec::new(),
            radio: Medium::new(seed),
            clock: EventClock::new(),
            online: Vec::new(),
            deliveries: Vec::new(),
            heard: Vec::new(),
            txs: Vec::new(),
            drops: Vec::new(),
            events: 0,
            event_cap: EVENT_CAP,
            truncated: false,
            log: EventLog::new(),
            rf_last: Vec::new(),
            ever_link: Vec::new(),
            last_expired: Vec::new(),
            nodeinfo_interval_ms: Vec::new(),
        }
    }

    pub fn from_geom(graph: &GeomGraph) -> Self {
        Self::from_scenario(&Scenario::from_graph(graph), graph.spec.seed)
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
        self.online.push(true);
        self.radio.add_node();
        self.grow_ground_truth();
        Ok(idx)
    }

    pub fn link(&mut self, a: usize, b: usize, snr: Snr, loss_percent: u8, delay_ms: u64) {
        self.radio.link(a, b, snr, loss_percent, delay_ms);
        self.mark_ever_link(a, b);
        self.mark_ever_link(b, a);
    }

    pub fn link_directed(
        &mut self,
        src: usize,
        dst: usize,
        snr: Snr,
        loss_percent: u8,
        delay_ms: u64,
    ) {
        self.connect_directed(src, dst, snr, loss_percent, delay_ms);
    }

    pub fn unlink(&mut self, a: usize, b: usize) {
        self.radio.unlink(a, b);
    }

    pub fn unlink_directed(&mut self, src: usize, dst: usize) {
        self.radio.unlink_directed(src, dst);
    }

    pub fn schedule(&mut self, at: Instant, churn: Churn) {
        self.clock.push(at, Kind::Churn(churn));
    }

    pub fn is_online(&self, i: usize) -> bool {
        self.online.get(i).copied().unwrap_or(false)
    }

    pub fn directed_link_count(&self) -> usize {
        self.radio.directed_link_count()
    }

    pub fn link_count(&self) -> usize {
        self.radio.link_count()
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
        self.txs.iter().any(|t| t.hop_limit > t.hop_start)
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

    pub fn boot_all(&mut self, now: Instant) {
        for i in 0..self.nodes.len() {
            self.boot(i, now);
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

    pub fn set_tx_enabled(&mut self, i: usize, enabled: bool) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_tx_enabled(enabled);
        }
    }

    pub fn set_neighbor_info(&mut self, i: usize, now: Instant, cfg: NeighborInfoConfig) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_neighbor_info(now, cfg);
            self.schedule_wake(i, now);
        }
    }

    pub fn set_telemetry_config(&mut self, i: usize, now: Instant, cfg: TelemetryConfig) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_telemetry_config(now, cfg);
            self.schedule_wake(i, now);
        }
    }

    pub fn set_position(&mut self, i: usize, pos: Option<SavedPosition>) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_position(pos);
            self.schedule_wake(i, Instant::ZERO);
        }
    }

    pub fn set_nodeinfo_interval_ms(&mut self, i: usize, interval_ms: u64) {
        let resolved = if interval_ms == 0 {
            NODEINFO_INTERVAL_MS
        } else {
            interval_ms
        };
        if let Some(slot) = self.nodeinfo_interval_ms.get_mut(i) {
            *slot = resolved;
        }
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_nodeinfo_interval_ms(interval_ms);
        }
    }

    pub fn set_position_interval_ms(&mut self, i: usize, interval_ms: u64) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.set_position_interval_ms(interval_ms);
        }
    }

    pub fn neighbor_table(&self, i: usize) -> Option<&Neighbors> {
        self.nodes.get(i).map(|node| node.neighbors())
    }

    pub fn module_state(&self, i: usize) -> Option<ModuleState> {
        let node = self.nodes.get(i)?;
        Some(ModuleState {
            hop_limit: node.max_hop_limit().as_u8(),
            owner: node.owner(),
            position: node.position(),
            neighbors: neighbor_snaps(node.neighbors()),
            next_wake_ms: wake_ms(node.next_wake()),
            nodeinfo_wake_ms: wake_ms(node.nodeinfo_next_wake()),
            neighborinfo_wake_ms: wake_ms(node.neighborinfo_next_wake()),
            telemetry_wake_ms: wake_ms(node.telemetry_next_wake()),
            position_wake_ms: wake_ms(node.position_next_wake()),
        })
    }

    pub fn tx_portnums(&self) -> Vec<PortNum> {
        self.txs.iter().filter_map(|tx| tx.portnum).collect()
    }

    pub fn rx_portnums(&self) -> Vec<PortNum> {
        self.deliveries.iter().filter_map(|d| d.portnum).collect()
    }

    pub fn note_airtime(&mut self, i: usize, now: Instant, len: usize) {
        if let Some(node) = self.nodes.get_mut(i) {
            node.note_airtime(now, len);
        }
    }

    pub fn inject_rx(&mut self, i: usize, now: Instant, bytes: &[u8], snr: Snr) {
        if !self.is_online(i) {
            self.log_rx_offline(now, 0, i, bytes);
            return;
        }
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
        let _ = self.run_until_inner(until, false);
    }

    pub fn run_until_with_invariants(&mut self, until: Instant) -> Vec<Violation> {
        self.run_until_inner(until, true)
    }

    fn run_until_inner(&mut self, until: Instant, check: bool) -> Vec<Violation> {
        let mut found = Vec::new();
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
                    if !self.is_online(i) {
                        self.log
                            .event(LogEvent::new(ev.at, ev.seq, i, KIND_WAKE_OFFLINE));
                    } else {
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
                Kind::Rx {
                    node,
                    from,
                    bytes,
                    snr,
                } => {
                    if !self.is_online(node) {
                        self.log_rx_offline(ev.at, ev.seq, node, &bytes);
                    } else {
                        self.note_rf_rx(node, from, ev.at);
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
                Kind::Churn(churn) => self.apply_churn(ev.at, ev.seq, churn),
            }
            if check {
                merge_unique(&mut found, self.check_invariants_inner(ev.at, false));
            }
        }
        self.radio.prune(until);
        if check {
            merge_unique(&mut found, self.check_invariants(until));
        }
        found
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
                if !self.is_online(offer.peer) {
                    continue;
                }
                let kind = match reason {
                    DropReason::Loss => KIND_DROP_LOSS,
                    DropReason::Collision => KIND_DROP_COLLISION,
                    DropReason::NoOffer | DropReason::Silent => continue,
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
                if !self.is_online(offer.peer) {
                    self.log_rx_offline(at, seq, offer.peer, bytes);
                    continue;
                }
                self.note_rf_rx(offer.peer, sender, at);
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
                        from: sender,
                        bytes: bytes.to_vec(),
                        snr: offer.snr,
                    },
                );
            }
        }
    }

    fn apply_churn(&mut self, at: Instant, seq: u64, churn: Churn) {
        match churn {
            Churn::Offline(i) => {
                self.log
                    .event(LogEvent::new(at, seq, i, KIND_CHURN_OFFLINE));
                if let Some(slot) = self.online.get_mut(i) {
                    *slot = false;
                }
            }
            Churn::Online(i) => {
                self.log.event(LogEvent::new(at, seq, i, KIND_CHURN_ONLINE));
                if let Some(slot) = self.online.get_mut(i) {
                    *slot = true;
                }
                self.schedule_wake(i, at);
            }
            Churn::LinkDirected {
                src,
                dst,
                snr,
                loss_percent,
                delay_ms,
            } => {
                self.log.event(LogEvent {
                    packet_id: u32::try_from(dst).unwrap_or(u32::MAX),
                    hop: loss_percent,
                    extra: u32::try_from(delay_ms).unwrap_or(u32::MAX),
                    ..LogEvent::new(at, seq, src, KIND_CHURN_LINK_DIRECTED)
                });
                self.connect_directed(src, dst, snr, loss_percent, delay_ms);
            }
            Churn::UnlinkDirected { src, dst } => {
                self.log.event(LogEvent {
                    packet_id: u32::try_from(dst).unwrap_or(u32::MAX),
                    ..LogEvent::new(at, seq, src, KIND_CHURN_UNLINK_DIRECTED)
                });
                self.radio.unlink_directed(src, dst);
            }
            Churn::Link {
                a,
                b,
                snr,
                loss_percent,
                delay_ms,
            } => {
                self.log.event(LogEvent {
                    packet_id: u32::try_from(b).unwrap_or(u32::MAX),
                    hop: loss_percent,
                    extra: u32::try_from(delay_ms).unwrap_or(u32::MAX),
                    ..LogEvent::new(at, seq, a, KIND_CHURN_LINK)
                });
                self.link(a, b, snr, loss_percent, delay_ms);
            }
            Churn::Unlink { a, b } => {
                self.log.event(LogEvent {
                    packet_id: u32::try_from(b).unwrap_or(u32::MAX),
                    ..LogEvent::new(at, seq, a, KIND_CHURN_UNLINK)
                });
                self.radio.unlink(a, b);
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
        if !self.is_online(i) && !matches!(event, Event::TxReport(_)) {
            return;
        }
        if matches!(event, Event::Tick | Event::Received { .. })
            && let Some(slot) = self.last_expired.get_mut(i)
        {
            *slot = Some(now);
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
                        header: Header::decode(frame.as_bytes()).ok(),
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
                    let portnum = self
                        .nodes
                        .get_mut(i)
                        .and_then(|node| decode_portnum(node, &bytes));
                    let (hop_limit, hop_start) = client::hops_from_flags(&bytes)
                        .unwrap_or((header.hop_limit.as_u8(), header.hop_start.as_u8()));
                    self.txs.push(LoggedTx {
                        at: now,
                        sender,
                        header,
                        hop_limit,
                        hop_start,
                        airtime_ms: air,
                        portnum,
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
                let portnum = Data::decode(&plaintext).ok().map(|data| data.portnum);
                self.deliveries.push(LoggedDelivery {
                    at: now,
                    node,
                    header,
                    plaintext,
                    portnum,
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

    fn log_rx_offline(&mut self, at: Instant, seq: u64, node: usize, bytes: &[u8]) {
        let (packet_id, hop) = frame_id_hop(bytes);
        self.log.event(LogEvent {
            packet_id,
            hop,
            ..LogEvent::new(at, seq, node, KIND_RX_OFFLINE)
        });
        self.log.payload(bytes);
    }

    fn grow_ground_truth(&mut self) {
        let n = self.nodes.len();
        for row in &mut self.rf_last {
            row.push(None);
        }
        self.rf_last.push(vec![None; n]);
        for row in &mut self.ever_link {
            row.push(false);
        }
        self.ever_link.push(vec![false; n]);
        self.last_expired.push(None);
        self.nodeinfo_interval_ms.push(NODEINFO_INTERVAL_MS);
    }

    fn connect_directed(
        &mut self,
        src: usize,
        dst: usize,
        snr: Snr,
        loss_percent: u8,
        delay_ms: u64,
    ) {
        self.radio
            .link_directed(src, dst, snr, loss_percent, delay_ms);
        self.mark_ever_link(src, dst);
    }

    fn mark_ever_link(&mut self, src: usize, dst: usize) {
        if let Some(flag) = self.ever_link.get_mut(src).and_then(|row| row.get_mut(dst)) {
            *flag = true;
        }
    }

    fn note_rf_rx(&mut self, rx: usize, tx: usize, at: Instant) {
        if let Some(slot) = self.rf_last.get_mut(rx).and_then(|row| row.get_mut(tx)) {
            *slot = Some(at);
        }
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
    match Header::decode(bytes) {
        Ok(header) => (PacketId::to_wire(header.id), header.hop_limit.as_u8()),
        Err(_) => (
            0,
            client::hops_from_flags(bytes)
                .map(|(limit, _)| limit)
                .unwrap_or(0xFF),
        ),
    }
}

fn wake_ms(at: Option<Instant>) -> Option<u64> {
    at.map(|t| t.as_millis())
}

fn neighbor_snaps(table: &Neighbors) -> Vec<NeighborSnap> {
    table
        .entries()
        .map(|e| NeighborSnap {
            num: e.num.get(),
            last_heard_ms: e.last_heard.as_millis(),
            snr_quarter_db: e.snr.quarter_db(),
            interval_secs: e.interval_secs,
        })
        .collect()
}

fn decode_portnum(node: &mut SimNode, bytes: &[u8]) -> Option<PortNum> {
    let frame = Frame::parse(bytes).ok()?;
    let header = frame.header().ok()?;
    let mut plain = PayloadBuf::new();
    let mut valid = |payload: &[u8]| Data::decode(payload).is_ok();
    node.cipher_mut()
        .open(&header, frame.payload(), None, &mut plain, &mut valid)?;
    Data::decode(plain.as_slice()).ok().map(|data| data.portnum)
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
