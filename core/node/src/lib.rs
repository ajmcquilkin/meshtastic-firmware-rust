// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sans-IO node. `step` is shared by the simulator, Linux host, and Embassy.
#![no_std]
#![forbid(unsafe_code)]

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod cipher;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod store;

use mesh_data::{
    Addressing, Data, HeardIds, HeardSlot, Owner, PortNum, RouteDiscovery, RoutingError, RxMeta,
    SavedPosition, decode_neighbor_info, encode_neighbor_info, encode_routing,
};
use mesh_modules::{NeighborInfo, NodeInfo, PortEvent, PortGates, PortModule, PortTx, Position};
use mesh_router::{CadAction, CadTx, DEFAULT_HISTORY, Router};

pub use cipher::{ChannelCipher, Cipher, KeySlot, NoopCipher, PAYLOAD_CAP, PayloadBuf, SealError};
pub use mesh_data::{
    DecodeError, DeviceMetrics, EncodeError, MAX_PAYLOAD as DATA_MAX_PAYLOAD, NeighborInfoConfig,
    TelemetryConfig,
};
pub use mesh_modules::{
    Battery, BatteryReading, Broadcast, BroadcastPolicy, BroadcastSkip, ClientTime, CoarseTime,
    DeviceTelemetry, MAX_NEIGHBORS, NEIGHBOR_INTERVAL_SECS, NEIGHBOR_MAX_AGE_MS,
    NEIGHBORINFO_INTERVAL_MS, NEIGHBORINFO_POLITE_UTIL_PERCENT, NEIGHBORINFO_REPLY_THROTTLE_MS,
    NEIGHBORINFO_START_DELAY_MS, NODEINFO_INTERVAL_MS, NODEINFO_THROTTLE_MS,
    NODEINFO_UNKNOWN_HOP_SLACK, NODEINFO_UNKNOWN_UTIL_PERCENT, Neighbor, NeighborEntry,
    NeighborHear, Neighbors, NodeTable, NoopBattery, NoopTime, POSITION_INTERVAL_MS,
    POSITION_RETRY_MS, POSITION_UTIL_PERCENT, PRIMARY_CHANNEL, PeriodicGates,
    TELEMETRY_INTERVAL_MS, TELEMETRY_POLITE_UTIL_PERCENT, TELEMETRY_START_DELAY_MS, TimeQuality,
    TimeSource, UnicastGates, UnixMillis, lipo_percent, max_age_ms, require_precise, util_ok,
};
pub use mesh_router::{
    AIRTIME_LIMIT_PERCENT, CAD_BACKOFF_MS, CAD_SCAN_ROUNDS, CAD_TX_ROUNDS, Instant, Leg, Modem,
    Priority, QueueFull, Receipt, Rng, Snr, TX_QUEUE, TxClass, TxReport,
};
pub use mesh_wire::{
    ChannelHash, Destination, Frame, HEADER_LEN, Header, Hops, MAX_FRAME, MAX_PAYLOAD, NodeNum,
    PacketId, RelayByte, WireError,
};
pub use store::{NodeRecord, NodeStore, RamNodeStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Signal {
    pub snr: Snr,
    pub rssi_dbm: i16,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl Signal {
    pub const fn from_snr(snr: Snr) -> Self {
        Self { snr, rssi_dbm: 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Delivery<'a> {
    pub header: Header,
    pub plaintext: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct ClassifiedRx<'a> {
    pub addressing: Addressing,
    pub meta: RxMeta,
    pub header: Header,
    pub payload: &'a [u8],
    pub decrypted: bool,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl<'a> ClassifiedRx<'a> {
    pub fn stock_delivery(&self) -> Option<Delivery<'a>> {
        if self.meta.duplicate || !self.decrypted {
            return None;
        }
        if !matches!(self.addressing, Addressing::ToUs | Addressing::Broadcast) {
            return None;
        }
        let data = Data::decode(self.payload).ok()?;
        let recent = self.header.hop_start.as_u8() > 0 || data.bitfield.is_some();
        recent.then_some(Delivery {
            header: self.header,
            plaintext: self.payload,
        })
    }

    pub fn to_slot(&self) -> Option<HeardSlot> {
        HeardSlot::new(
            self.addressing,
            self.meta,
            self.decrypted,
            HeardIds {
                from: self.header.from.get(),
                to: self.header.to.as_u32(),
                id: PacketId::to_wire(self.header.id),
                channel: self.header.channel.as_u8(),
                hop_limit: self.header.hop_limit.as_u8(),
                hop_start: self.header.hop_start.as_u8(),
                want_ack: self.header.want_ack,
                via_mqtt: self.header.via_mqtt,
                next_hop: RelayByte::to_wire(self.header.next_hop),
                relay_node: RelayByte::to_wire(self.header.relay_node),
            },
            self.payload,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Outgoing<'a> {
    pub dest: Destination,
    pub hop_limit: Hops,
    pub want_ack: bool,
    pub channel: u8,
    pub id: Option<PacketId>,
    pub data: Data<'a>,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl<'a> Outgoing<'a> {
    pub fn text(dest: Destination, hop_limit: Hops, payload: &'a [u8]) -> Self {
        Self {
            dest,
            hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data: Data {
                portnum: PortNum::TEXT_MESSAGE_APP,
                payload,
                bitfield: Some(0),
                ..Data::default()
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum SendError {
    QueueFull,
    PayloadTooLong,
    Dest,
    Crypto,
    Airtime,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub const ACK_RETRIES: u8 = 3;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub const PENDING_ACKS: usize = 4;
const RETRY_BASE_MS: u64 = 2_000;

#[derive(Clone, Copy)]
struct Pending {
    id: PacketId,
    frame: Frame,
    retries_left: u8,
    next_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum Event<'a> {
    Received { bytes: &'a [u8], signal: Signal },
    TxReport(TxReport),
    CadDone { busy: bool },
    CadFailed,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum Effect<'a> {
    Transmit(&'a Frame),
    Cad,
    Received(ClassifiedRx<'a>),
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub struct Node<C, S, R, B = NoopBattery, const HISTORY: usize = DEFAULT_HISTORY> {
    num: NodeNum,
    modem: Modem,
    router: Router<HISTORY>,
    cipher: C,
    store: S,
    rng: R,
    battery: B,
    scratch: PayloadBuf,
    echo: PayloadBuf,
    echo_header: Option<Header>,
    id_counter: u16,
    pending: [Option<Pending>; PENDING_ACKS],
    max_hop_limit: Hops,
    nodeinfo: NodeInfo,
    neighborinfo: NeighborInfo,
    telemetry: DeviceTelemetry,
    position: Position,
    cad: CadTx,
    boot_at: Instant,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl<C: Cipher, S: NodeStore, R: Rng, B: Battery + Default, const HISTORY: usize>
    Node<C, S, R, B, HISTORY>
{
    pub fn new(num: NodeNum, modem: Modem, cipher: C, store: S, rng: R) -> Self {
        Self::with_battery(num, modem, cipher, store, rng, B::default())
    }
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl<C: Cipher, S: NodeStore, R: Rng, B: Battery, const HISTORY: usize> Node<C, S, R, B, HISTORY> {
    pub fn with_battery(
        num: NodeNum,
        modem: Modem,
        cipher: C,
        store: S,
        rng: R,
        battery: B,
    ) -> Self {
        const {
            assert!(
                HISTORY >= mesh_router::MIN_HISTORY,
                "HISTORY must be >= 100"
            );
        }
        Self {
            num,
            modem,
            router: Router::new(num, modem),
            cipher,
            store,
            rng,
            battery,
            scratch: PayloadBuf::new(),
            echo: PayloadBuf::new(),
            echo_header: None,
            id_counter: 0,
            pending: [None; PENDING_ACKS],
            max_hop_limit: Hops::DEFAULT,
            nodeinfo: NodeInfo::new(num),
            neighborinfo: NeighborInfo::new(num),
            telemetry: DeviceTelemetry::new(),
            position: Position::new(),
            cad: CadTx::new(),
            boot_at: Instant::ZERO,
        }
    }

    pub fn num(&self) -> NodeNum {
        self.num
    }

    pub fn modem(&self) -> Modem {
        self.modem
    }

    pub fn cipher_mut(&mut self) -> &mut C {
        &mut self.cipher
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    pub fn set_max_hop_limit(&mut self, hops: Hops) {
        self.max_hop_limit = hops;
    }

    pub fn set_owner(&mut self, owner: Owner) {
        self.nodeinfo.set_owner(owner);
    }

    pub fn owner(&self) -> Owner {
        self.nodeinfo.owner()
    }

    pub fn neighbors(&self) -> &Neighbors {
        self.neighborinfo.neighbors()
    }

    pub fn set_tx_enabled(&mut self, enabled: bool) {
        self.neighborinfo.set_tx_enabled(enabled);
    }

    pub fn set_neighbor_info(&mut self, now: Instant, cfg: NeighborInfoConfig) {
        self.neighborinfo.set_config(now, cfg);
    }

    pub fn set_telemetry_config(&mut self, now: Instant, cfg: TelemetryConfig) {
        self.telemetry.set_config(now, cfg);
    }

    pub fn set_position(&mut self, pos: Option<SavedPosition>) {
        self.position.set_saved(pos);
    }

    pub fn position(&self) -> Option<SavedPosition> {
        self.position.saved()
    }

    pub fn note_airtime(&mut self, now: Instant, len: usize) {
        self.router.channel_was_used(now, len, &mut self.rng);
    }

    pub fn step(&mut self, now: Instant, event: Event<'_>) -> Option<Effect<'_>> {
        match event {
            Event::Received { bytes, signal } => self.on_received(now, bytes, signal),
            Event::Tick => self.pump_tx(now),
            Event::TxReport(report) => self.on_tx_report(now, report),
            Event::CadDone { busy } => {
                self.cad.on_cad(now, busy);
                self.flush_tx(now)
            }
            Event::CadFailed => {
                self.cad.on_cad_failed(now);
                self.flush_tx(now)
            }
        }
    }

    pub fn on_tx_report(&mut self, now: Instant, report: TxReport) -> Option<Effect<'_>> {
        let merged = if self.cad.is_tx_wait() {
            self.cad.on_tx_leg(now, report.merge())
        } else {
            report.merge()
        };
        match merged {
            Leg::Sent => {
                self.router
                    .transmit_complete(now, report.lora == Leg::Sent, &mut self.rng);
                self.cad.reset();
                None
            }
            Leg::Busy => {
                self.router.channel_busy(now, &mut self.rng);
                if self.cad.is_idle() {
                    None
                } else {
                    self.flush_tx(now)
                }
            }
            Leg::Failed => {
                if self.cad.is_idle() {
                    self.router.transmit_failed();
                    self.flush_tx(now)
                } else {
                    self.router.clear_on_air();
                    self.flush_tx(now)
                }
            }
            Leg::Inhibited => {
                self.router.transmit_failed();
                self.cad.reset();
                self.flush_tx(now)
            }
        }
    }

    pub fn send(&mut self, now: Instant, msg: &Outgoing<'_>) -> Result<PacketId, SendError> {
        self.send_inner(now, msg, true)
    }

    pub fn next_wake(&self) -> Option<Instant> {
        if let Some(cad) = self.cad.next_wake() {
            return Some(cad);
        }
        let mut wake = self.router.next_wake();
        for slot in self.pending.iter().flatten() {
            wake = min_instant(wake, Some(slot.next_at));
        }
        if self.echo_header.is_some() {
            return Some(Instant::ZERO);
        }
        min_instant(
            min_instant(
                min_instant(
                    min_instant(wake, self.nodeinfo.next_wake()),
                    self.telemetry.next_wake(),
                ),
                self.neighborinfo.next_wake(),
            ),
            self.position.next_wake(),
        )
    }

    fn port_gates(&self, now: Instant, hops_used: Option<u8>) -> PortGates {
        PortGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: self.router.channel_util_percent(now),
            air_util_percent: self.router.tx_util_percent(now),
            hop_limit: self.max_hop_limit.as_u8(),
            hops_used,
        }
    }

    fn send_inner(
        &mut self,
        now: Instant,
        msg: &Outgoing<'_>,
        limit_airtime: bool,
    ) -> Result<PacketId, SendError> {
        if msg.dest.is_no_lora() {
            return Err(SendError::Dest);
        }
        if msg.channel != 0 {
            return Err(SendError::Crypto);
        }
        if msg.data.payload.len() > mesh_data::MAX_PAYLOAD {
            return Err(SendError::PayloadTooLong);
        }
        if limit_airtime && self.router.channel_util_percent(now) >= AIRTIME_LIMIT_PERCENT {
            return Err(SendError::Airtime);
        }
        let hop_limit = cap_hops(msg.hop_limit, self.max_hop_limit);
        let mut data = msg.data;
        if msg.want_ack && data.bitfield.is_none() {
            data.bitfield = Some(2);
        }
        let mut encoded = [0u8; PAYLOAD_CAP];
        let n = data
            .encode(&mut encoded)
            .map_err(|_| SendError::PayloadTooLong)?;
        let bytes = encoded.get(..n).ok_or(SendError::PayloadTooLong)?;
        self.scratch
            .fill_from_slice(bytes)
            .map_err(|_| SendError::PayloadTooLong)?;

        let id = match msg.id {
            Some(id) => id,
            None => self.next_packet_id(),
        };
        let want_ack = msg.want_ack;
        let mut header = Header {
            to: msg.dest,
            from: self.num,
            id: Some(id),
            hop_limit,
            hop_start: hop_limit,
            want_ack,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: Some(self.num.relay_byte()),
        };
        let channel = self
            .cipher
            .seal(KeySlot::Channel(0), &header, None, 0, &mut self.scratch)
            .map_err(|_| SendError::Crypto)?;
        header.channel = channel;
        let frame =
            Frame::new(&header, self.scratch.as_slice()).map_err(|_| SendError::PayloadTooLong)?;
        let priority = if data.portnum == PortNum::ROUTING_APP {
            Priority::ACK
        } else if data.portnum == PortNum::NEIGHBORINFO_APP
            || data.portnum == PortNum::TELEMETRY_APP
        {
            Priority::BACKGROUND
        } else if want_ack {
            Priority::RELIABLE
        } else {
            Priority::DEFAULT
        };
        self.router
            .originate(now, frame, priority, &mut self.rng)
            .map_err(|_| SendError::QueueFull)?;
        if want_ack {
            self.track_retry(now, id, frame)?;
        }
        Ok(id)
    }

    fn track_retry(&mut self, now: Instant, id: PacketId, frame: Frame) -> Result<(), SendError> {
        let slot = self
            .pending
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(SendError::QueueFull)?;
        *slot = Some(Pending {
            id,
            frame,
            retries_left: ACK_RETRIES,
            next_at: retry_deadline(
                now,
                self.modem,
                frame.len(),
                frame.header().map(|h| h.hop_limit).unwrap_or(Hops::DEFAULT),
            ),
        });
        Ok(())
    }

    pub fn boot(&mut self, now: Instant) {
        self.boot_at = now;
        let gates = self.port_gates(now, None);
        if let Some(tx) = self.nodeinfo.handle(now, PortEvent::Boot, gates) {
            let _ = self.originate_nodeinfo(now, tx);
        }
        let _ = self.telemetry.handle(now, PortEvent::Boot, gates);
        if let Some(tx) = self.neighborinfo.handle(now, PortEvent::Boot, gates) {
            let _ = self.originate_neighborinfo(now, tx);
        }
        let _ = self.position.handle(now, PortEvent::Boot, gates);
    }

    fn pump_tx(&mut self, now: Instant) -> Option<Effect<'_>> {
        if self.echo_header.is_some() {
            return self.take_echo();
        }
        self.neighborinfo.expire(now);
        if let Some(tx) = self
            .nodeinfo
            .handle(now, PortEvent::Tick, self.port_gates(now, None))
        {
            let _ = self.originate_nodeinfo(now, tx);
        }
        if let Some(tx) = self
            .telemetry
            .handle(now, PortEvent::Tick, self.port_gates(now, None))
        {
            let _ = self.originate_telemetry(now, tx);
        }
        if let Some(tx) = self
            .position
            .handle(now, PortEvent::Tick, self.port_gates(now, None))
        {
            let _ = self.originate_position(now, tx);
        }
        if self.echo_header.is_some() {
            let _ = self
                .neighborinfo
                .handle(now, PortEvent::Tick, self.port_gates(now, None));
            return self.take_echo();
        }
        if let Some(tx) = self
            .neighborinfo
            .handle(now, PortEvent::Tick, self.port_gates(now, None))
        {
            let dest = tx.dest;
            let _ = self.originate_neighborinfo(now, tx);
            if dest.is_no_lora() {
                return self.take_echo();
            }
        }
        match self.due_retry(now) {
            Some(id) => self.local_routing(now, RoutingError::MaxRetransmit, id, self.num.get()),
            None => self.flush_tx(now),
        }
    }

    fn due_retry(&mut self, now: Instant) -> Option<PacketId> {
        let mut nak_id = None;
        for slot in self.pending.iter_mut() {
            let Some(pending) = slot else {
                continue;
            };
            if now < pending.next_at {
                continue;
            }
            if pending.retries_left == 0 {
                nak_id = Some(pending.id);
                *slot = None;
                break;
            }
            pending.retries_left = pending.retries_left.saturating_sub(1);
            pending.next_at = retry_deadline(
                now,
                self.modem,
                pending.frame.len(),
                pending
                    .frame
                    .header()
                    .map(|h| h.hop_limit)
                    .unwrap_or(Hops::DEFAULT),
            );
            let frame = pending.frame;
            let _ = self
                .router
                .originate(now, frame, Priority::RELIABLE, &mut self.rng);
        }
        nak_id
    }

    fn originate_nodeinfo(&mut self, now: Instant, tx: PortTx) -> Result<PacketId, SendError> {
        let mut user = [0u8; PAYLOAD_CAP];
        let n = self
            .nodeinfo
            .encode(&mut user)
            .map_err(|_| SendError::PayloadTooLong)?;
        let payload = user.get(..n).ok_or(SendError::PayloadTooLong)?;
        let msg = Outgoing {
            dest: tx.dest,
            hop_limit: self.max_hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data: Data {
                portnum: self.nodeinfo.portnum(),
                payload,
                want_response: tx.want_response,
                bitfield: Some(0),
                ..Data::default()
            },
        };
        let id = self.send_inner(now, &msg, false)?;
        self.nodeinfo.mark(now, tx.dest.is_broadcast());
        Ok(id)
    }

    fn originate_neighborinfo(&mut self, now: Instant, tx: PortTx) -> Result<PacketId, SendError> {
        let mut user = [0u8; PAYLOAD_CAP];
        let n = self
            .neighborinfo
            .encode(&mut user)
            .map_err(|_| SendError::PayloadTooLong)?;
        let payload = user.get(..n).ok_or(SendError::PayloadTooLong)?;
        let dest = tx.dest;
        let data = Data {
            portnum: self.neighborinfo.portnum(),
            payload,
            want_response: tx.want_response,
            bitfield: Some(0),
            ..Data::default()
        };
        let mut encoded = [0u8; PAYLOAD_CAP];
        let dn = data
            .encode(&mut encoded)
            .map_err(|_| SendError::PayloadTooLong)?;
        let bytes = encoded.get(..dn).ok_or(SendError::PayloadTooLong)?;
        let msg = Outgoing {
            dest,
            hop_limit: self.max_hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data,
        };
        let id = if dest.is_no_lora() {
            self.next_packet_id()
        } else {
            self.send_inner(now, &msg, false)?
        };
        self.echo
            .fill_from_slice(bytes)
            .map_err(|_| SendError::PayloadTooLong)?;
        self.echo_header = Some(Header {
            to: dest,
            from: self.num,
            id: Some(id),
            hop_limit: self.max_hop_limit,
            hop_start: self.max_hop_limit,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: Some(self.num.relay_byte()),
        });
        self.neighborinfo
            .mark(now, dest.is_broadcast() || dest.is_no_lora());
        Ok(id)
    }

    fn note_neighbor(&mut self, now: Instant, header: Header, snr: Snr, has_bitfield: bool) {
        self.neighborinfo.expire(now);
        let _ = self.neighborinfo.hear(
            now,
            NeighborHear {
                from: header.from,
                us: self.num,
                hop_start: header.hop_start,
                hop_limit: header.hop_limit,
                relay_node: header.relay_node,
                via_mqtt: header.via_mqtt,
                has_bitfield,
                snr,
            },
        );
    }

    fn originate_telemetry(&mut self, now: Instant, tx: PortTx) -> Result<PacketId, SendError> {
        self.telemetry.set_metrics(self.sample_metrics(now));
        let mut metrics = [0u8; PAYLOAD_CAP];
        let n = self
            .telemetry
            .encode(&mut metrics)
            .map_err(|_| SendError::PayloadTooLong)?;
        let payload = metrics.get(..n).ok_or(SendError::PayloadTooLong)?;
        let data = Data {
            portnum: self.telemetry.portnum(),
            payload,
            want_response: tx.want_response,
            bitfield: Some(0),
            ..Data::default()
        };
        let mut encoded = [0u8; PAYLOAD_CAP];
        let encoded_n = data
            .encode(&mut encoded)
            .map_err(|_| SendError::PayloadTooLong)?;
        let echo_bytes = encoded.get(..encoded_n).ok_or(SendError::PayloadTooLong)?;
        let msg = Outgoing {
            dest: tx.dest,
            hop_limit: self.max_hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data,
        };
        let id = self.send_inner(now, &msg, false)?;
        self.telemetry.mark(now, tx.dest.is_broadcast());
        let _ = self.echo.fill_from_slice(echo_bytes);
        self.echo_header = Some(Header {
            to: tx.dest,
            from: self.num,
            id: Some(id),
            hop_limit: self.max_hop_limit,
            hop_start: self.max_hop_limit,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: Some(self.num.relay_byte()),
        });
        Ok(id)
    }

    fn sample_metrics(&self, now: Instant) -> DeviceMetrics {
        let reading = self.battery.sample();
        DeviceMetrics {
            battery_level: reading.metrics_level(),
            voltage_mv: reading.millivolts,
            channel_utilization_percent: self.router.channel_util_percent(now),
            air_util_tx_percent: self.router.tx_util_percent(now),
            uptime_seconds: uptime_seconds(self.boot_at, now),
        }
    }

    fn take_echo(&mut self) -> Option<Effect<'_>> {
        let header = self.echo_header.take()?;
        let addressing = if header.to.as_u32() == self.num.get() {
            Addressing::ToUs
        } else if header.to.is_broadcast() || header.to.is_no_lora() {
            Addressing::Broadcast
        } else {
            Addressing::Overheard
        };
        Some(Effect::Received(ClassifiedRx {
            addressing,
            meta: RxMeta {
                duplicate: false,
                relayed_by_us: false,
                rssi_dbm: 0,
                snr_quarter_db: 0,
            },
            header,
            payload: self.echo.as_slice(),
            decrypted: true,
        }))
    }

    fn originate_position(&mut self, now: Instant, tx: PortTx) -> Result<PacketId, SendError> {
        let mut payload = [0u8; PAYLOAD_CAP];
        let n = self
            .position
            .encode(&mut payload)
            .map_err(|_| SendError::PayloadTooLong)?;
        let bytes = payload.get(..n).ok_or(SendError::PayloadTooLong)?;
        let msg = Outgoing {
            dest: tx.dest,
            hop_limit: self.max_hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data: Data {
                portnum: self.position.portnum(),
                payload: bytes,
                want_response: tx.want_response,
                bitfield: Some(0),
                ..Data::default()
            },
        };
        let id = self.send_inner(now, &msg, false)?;
        self.position.mark(now, tx.dest.is_broadcast());
        Ok(id)
    }

    fn maybe_unknown_nodeinfo(&mut self, now: Instant, from: NodeNum, hops_used: Option<u8>) {
        if let Some(tx) = self.nodeinfo.handle(
            now,
            PortEvent::Unknown { from },
            self.port_gates(now, hops_used),
        ) {
            let _ = self.originate_nodeinfo(now, tx);
        }
    }

    fn local_routing(
        &mut self,
        _now: Instant,
        err: RoutingError,
        request_id: PacketId,
        from: u32,
    ) -> Option<Effect<'_>> {
        let mut payload = [0u8; 16];
        let n = encode_routing(err, &mut payload).ok()?;
        let bytes = payload.get(..n)?;
        let data = Data {
            portnum: PortNum::ROUTING_APP,
            payload: bytes,
            request_id: request_id.get(),
            bitfield: Some(0),
            ..Data::default()
        };
        let mut encoded = [0u8; PAYLOAD_CAP];
        let n = data.encode(&mut encoded).ok()?;
        self.scratch.fill_from_slice(encoded.get(..n)?).ok()?;
        let header = Header {
            to: Destination::from(self.num),
            from: NodeNum::new(from).unwrap_or(self.num),
            id: Some(self.next_packet_id()),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        Some(Effect::Received(ClassifiedRx {
            addressing: Addressing::ToUs,
            meta: RxMeta {
                duplicate: false,
                relayed_by_us: false,
                rssi_dbm: 0,
                snr_quarter_db: 0,
            },
            header,
            payload: self.scratch.as_slice(),
            decrypted: true,
        }))
    }

    fn originate_ack(&mut self, now: Instant, to: NodeNum, request_id: PacketId, hop_limit: Hops) {
        let mut payload = [0u8; 16];
        let Ok(n) = encode_routing(RoutingError::None, &mut payload) else {
            return;
        };
        let Some(bytes) = payload.get(..n) else {
            return;
        };
        let msg = Outgoing {
            dest: Destination::from(to),
            hop_limit,
            want_ack: false,
            channel: 0,
            id: None,
            data: Data {
                portnum: PortNum::ROUTING_APP,
                payload: bytes,
                request_id: request_id.get(),
                bitfield: Some(0),
                ..Data::default()
            },
        };
        let _ = self.send_inner(now, &msg, false);
    }

    fn clear_pending(&mut self, id: PacketId) -> bool {
        for slot in self.pending.iter_mut() {
            if slot.as_ref().is_some_and(|p| p.id == id) {
                *slot = None;
                return true;
            }
        }
        false
    }

    fn on_received(&mut self, now: Instant, bytes: &[u8], signal: Signal) -> Option<Effect<'_>> {
        let frame = Frame::parse(bytes).ok()?;
        let header = frame.header().ok()?;
        if header.from == self.num {
            if header.hop_start.as_u8() > header.hop_limit.as_u8()
                && let Some(id) = header.id
                && self.clear_pending(id)
            {
                return self.local_routing(now, RoutingError::None, id, header.from.get());
            }
            return None;
        }
        let relayed_by_us = header.relay_node == Some(self.num.relay_byte());
        let sender = self.store.get(header.from).copied();
        let opened = {
            let sender_ref = sender.as_ref();
            let mut is_valid = |plain: &[u8]| data_is_valid(plain);
            self.cipher.open(
                &header,
                frame.payload(),
                sender_ref,
                &mut self.scratch,
                &mut is_valid,
            )
        };
        match opened {
            None => {
                let duplicate = header
                    .id
                    .is_some_and(|id| self.router.opaque_seen(header.from.get(), id.get()));
                self.scratch.fill_from_slice(frame.payload()).ok()?;
                self.router
                    .hear_opaque(now, &frame, signal.snr, &mut self.rng);
                self.note_neighbor(now, header, signal.snr, false);
                Some(Effect::Received(ClassifiedRx {
                    addressing: Addressing::Opaque,
                    meta: RxMeta {
                        duplicate,
                        relayed_by_us,
                        rssi_dbm: signal.rssi_dbm,
                        snr_quarter_db: signal.snr.quarter_db(),
                    },
                    header,
                    payload: self.scratch.as_slice(),
                    decrypted: false,
                }))
            }
            Some(slot) => {
                let decoded = Data::decode(self.scratch.as_slice()).ok()?;
                let class = tx_class_for(&decoded);
                let addressing = if header.to.as_u32() == self.num.get() {
                    Addressing::ToUs
                } else if header.to.is_broadcast() {
                    Addressing::Broadcast
                } else {
                    Addressing::Overheard
                };
                let portnum = decoded.portnum;
                let request_id = decoded.request_id;
                let has_bitfield = decoded.bitfield.is_some();
                let ni = (portnum == PortNum::NEIGHBORINFO_APP)
                    .then(|| decode_neighbor_info(decoded.payload).ok())
                    .flatten();
                let want_ni_reply =
                    decoded.want_response && ni.as_ref().is_some_and(|info| !info.is_dummy());
                let hear_frame = if should_stamp_traceroute(&decoded, &header, addressing) {
                    let mut payload_copy = [0u8; DATA_MAX_PAYLOAD];
                    let payload_n = decoded.payload.len();
                    let dst = payload_copy.get_mut(..payload_n)?;
                    dst.copy_from_slice(decoded.payload);
                    let data = Data {
                        payload: payload_copy.get(..payload_n)?,
                        ..decoded
                    };
                    self.stamp_traceroute_relay(&header, &data, signal, slot)
                        .unwrap_or(frame)
                } else if should_stamp_neighborinfo(&decoded, &header, addressing) {
                    let mut payload_copy = [0u8; DATA_MAX_PAYLOAD];
                    let payload_n = decoded.payload.len();
                    let dst = payload_copy.get_mut(..payload_n)?;
                    dst.copy_from_slice(decoded.payload);
                    let data = Data {
                        payload: payload_copy.get(..payload_n)?,
                        ..decoded
                    };
                    self.stamp_neighborinfo_relay(&header, &data, slot)
                        .unwrap_or(frame)
                } else {
                    frame
                };
                let duplicate = if header.id.is_some() {
                    self.router
                        .hear(now, &hear_frame, signal.snr, class, &mut self.rng)
                        == Receipt::Duplicate
                } else {
                    false
                };
                if portnum == PortNum::ROUTING_APP
                    && addressing == Addressing::ToUs
                    && let Some(id) = PacketId::new(request_id)
                {
                    let _ = self.clear_pending(id);
                }
                let unknown = sender.is_none();
                let want_ack = header.want_ack && addressing == Addressing::ToUs;
                if want_ack || unknown || want_ni_reply {
                    let mut saved = [0u8; PAYLOAD_CAP];
                    let n = self.scratch.len();
                    let dst = saved.get_mut(..n)?;
                    dst.copy_from_slice(self.scratch.as_slice());
                    if want_ack && let Some(id) = header.id {
                        self.originate_ack(now, header.from, id, header.hop_start);
                    }
                    if unknown {
                        self.store.record_mut(header.from);
                        self.maybe_unknown_nodeinfo(
                            now,
                            header.from,
                            hops_away(header.hop_start, header.hop_limit, has_bitfield),
                        );
                    }
                    if want_ni_reply
                        && let Some(tx) = self.neighborinfo.alloc_reply(
                            now,
                            header.from,
                            self.port_gates(
                                now,
                                hops_away(header.hop_start, header.hop_limit, has_bitfield),
                            ),
                        )
                    {
                        let _ = self.originate_neighborinfo(now, tx);
                    }
                    let _ = self.scratch.fill_from_slice(saved.get(..n).unwrap_or(&[]));
                }
                self.note_neighbor(now, header, signal.snr, has_bitfield);
                if let Some(info) = ni.filter(|info| !info.is_dummy()) {
                    let _ = self.neighborinfo.hear_info(
                        now,
                        header.from,
                        NodeNum::new(info.last_sent_by_id),
                        signal.snr,
                        info.node_broadcast_interval_secs,
                    );
                }
                Some(Effect::Received(ClassifiedRx {
                    addressing,
                    meta: RxMeta {
                        duplicate,
                        relayed_by_us,
                        rssi_dbm: signal.rssi_dbm,
                        snr_quarter_db: signal.snr.quarter_db(),
                    },
                    header,
                    payload: self.scratch.as_slice(),
                    decrypted: true,
                }))
            }
        }
    }

    fn flush_tx(&mut self, now: Instant) -> Option<Effect<'_>> {
        self.cad.on_tick(now);
        if let Some(leg) = self.cad.take_done() {
            return self.on_tx_report(now, TxReport::lora_only(leg));
        }
        match self.cad.action() {
            Some(CadAction::RunCad) => return Some(Effect::Cad),
            Some(CadAction::Transmit) => {
                if !self.router.has_due(now) {
                    self.cad.reset();
                    return None;
                }
                self.cad.begin_tx();
                return match self.router.transmit_due(now) {
                    Some(frame) => Some(Effect::Transmit(frame)),
                    None => {
                        self.cad.reset();
                        None
                    }
                };
            }
            Some(CadAction::Listen) => return None,
            None => {}
        }
        if self.cad.is_idle() && self.router.has_due(now) {
            self.cad.start();
            return self.flush_tx(now);
        }
        None
    }

    fn next_packet_id(&mut self) -> PacketId {
        let rand = self.rng.next_u32();
        let counter = u32::from(self.id_counter) & 0x03FF;
        self.id_counter = self.id_counter.wrapping_add(1);
        let mixed = (rand & 0xFFFF_FC00) | counter;
        match PacketId::new(mixed) {
            Some(id) => id,
            None => PacketId::ONE,
        }
    }

    fn stamp_traceroute_relay(
        &mut self,
        header: &Header,
        data: &Data<'_>,
        signal: Signal,
        slot: KeySlot,
    ) -> Option<Frame> {
        let orig = self.scratch;
        let towards = data.request_id == 0;
        let hops = RouteDiscovery::hops_taken(
            header.hop_start.as_u8(),
            header.hop_limit.as_u8(),
            data.bitfield.is_some(),
        );
        let mut rd = RouteDiscovery::decode(data.payload).ok()?;
        rd.apply_relay_hop(self.num.get(), signal.snr.quarter_db(), hops, towards);
        let mut rd_bytes = [0u8; DATA_MAX_PAYLOAD];
        let rn = match rd.encode(&mut rd_bytes) {
            Ok(n) => n,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        let Some(payload) = rd_bytes.get(..rn) else {
            self.scratch = orig;
            return None;
        };
        let stamped = Data { payload, ..*data };
        let mut data_bytes = [0u8; PAYLOAD_CAP];
        let dn = match stamped.encode(&mut data_bytes) {
            Ok(n) => n,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        let Some(plain) = data_bytes.get(..dn) else {
            self.scratch = orig;
            return None;
        };
        if self.scratch.fill_from_slice(plain).is_err() {
            self.scratch = orig;
            return None;
        }
        let plaintext = self.scratch;
        if self
            .cipher
            .seal(slot, header, None, 0, &mut self.scratch)
            .is_err()
        {
            self.scratch = orig;
            return None;
        }
        let sealed = match Frame::new(header, self.scratch.as_slice()) {
            Ok(frame) => frame,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        self.scratch = plaintext;
        Some(sealed)
    }

    fn stamp_neighborinfo_relay(
        &mut self,
        header: &Header,
        data: &Data<'_>,
        slot: KeySlot,
    ) -> Option<Frame> {
        let orig = self.scratch;
        let mut info = match decode_neighbor_info(data.payload) {
            Ok(info) => info,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        if info.is_dummy() {
            self.scratch = orig;
            return None;
        }
        info.last_sent_by_id = self.num.get();
        let mut ni_bytes = [0u8; DATA_MAX_PAYLOAD];
        let rn = match encode_neighbor_info(&info, true, &mut ni_bytes) {
            Ok(n) => n,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        let Some(payload) = ni_bytes.get(..rn) else {
            self.scratch = orig;
            return None;
        };
        let stamped = Data { payload, ..*data };
        let mut data_bytes = [0u8; PAYLOAD_CAP];
        let dn = match stamped.encode(&mut data_bytes) {
            Ok(n) => n,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        let Some(plain) = data_bytes.get(..dn) else {
            self.scratch = orig;
            return None;
        };
        if self.scratch.fill_from_slice(plain).is_err() {
            self.scratch = orig;
            return None;
        }
        let plaintext = self.scratch;
        if self
            .cipher
            .seal(slot, header, None, 0, &mut self.scratch)
            .is_err()
        {
            self.scratch = orig;
            return None;
        }
        let sealed = match Frame::new(header, self.scratch.as_slice()) {
            Ok(frame) => frame,
            Err(_) => {
                self.scratch = orig;
                return None;
            }
        };
        self.scratch = plaintext;
        Some(sealed)
    }
}

fn data_is_valid(bytes: &[u8]) -> bool {
    match Data::decode(bytes) {
        Ok(d) => d.portnum.as_u32() != 0,
        Err(_) => false,
    }
}

fn tx_class_for(data: &Data<'_>) -> TxClass {
    match data.portnum {
        PortNum::TextMessageApp | PortNum::TextMessageCompressedApp => TxClass::text(),
        PortNum::RoutingApp => TxClass::once(Priority::ACK),
        PortNum::NeighborInfoApp | PortNum::TelemetryApp => TxClass::once(Priority::BACKGROUND),
        _ => TxClass::once(Priority::DEFAULT),
    }
}

fn should_stamp_traceroute(data: &Data<'_>, header: &Header, addressing: Addressing) -> bool {
    data.portnum == PortNum::TRACEROUTE_APP
        && addressing != Addressing::ToUs
        && header.hop_limit.as_u8() > 0
}

fn should_stamp_neighborinfo(data: &Data<'_>, header: &Header, addressing: Addressing) -> bool {
    data.portnum == PortNum::NEIGHBORINFO_APP
        && addressing != Addressing::ToUs
        && header.hop_limit.as_u8() > 0
        && decode_neighbor_info(data.payload).is_ok_and(|info| !info.is_dummy())
}

fn uptime_seconds(boot_at: Instant, now: Instant) -> u32 {
    let ms = now.as_millis().saturating_sub(boot_at.as_millis());
    u32::try_from(ms / 1_000).unwrap_or(u32::MAX)
}

fn hops_away(hop_start: Hops, hop_limit: Hops, has_bitfield: bool) -> Option<u8> {
    let start = hop_start.as_u8();
    let limit = hop_limit.as_u8();
    if start == 0 && !has_bitfield {
        return None;
    }
    if start < limit {
        return None;
    }
    Some(start - limit)
}

fn cap_hops(requested: Hops, max: Hops) -> Hops {
    if requested.as_u8() > max.as_u8() {
        max
    } else {
        requested
    }
}

fn min_instant(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(if a <= b { a } else { b }),
    }
}

fn retry_deadline(now: Instant, modem: Modem, len: usize, hop: Hops) -> Instant {
    let air = u64::from(modem.airtime_ms(len));
    let hops = u64::from(hop.as_u8().saturating_add(1));
    now.saturating_add_millis(RETRY_BASE_MS.saturating_add(air.saturating_mul(hops)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{HeardIds, HeardSlot};

    struct Seq(u32);
    impl Rng for Seq {
        fn next_u32(&mut self) -> u32 {
            let v = self.0;
            self.0 = self.0.wrapping_add(1);
            v
        }
    }

    struct Slot {
        rec: NodeRecord,
    }
    impl NodeStore for Slot {
        fn records(&self) -> impl Iterator<Item = &NodeRecord> {
            core::iter::once(&self.rec)
        }
        fn record_mut(&mut self, num: NodeNum) -> &mut NodeRecord {
            self.rec.num = num;
            &mut self.rec
        }
        fn get(&self, num: NodeNum) -> Option<&NodeRecord> {
            (self.rec.num == num).then_some(&self.rec)
        }
    }

    fn tick_clear_cad<'a, C, S, R, B, const H: usize>(
        n: &'a mut Node<C, S, R, B, H>,
        now: Instant,
    ) -> Option<Effect<'a>>
    where
        C: Cipher,
        S: NodeStore,
        R: Rng,
        B: Battery,
    {
        if !matches!(n.step(now, Event::Tick), Some(Effect::Cad) | None) {
            panic!("expected cad or none");
        }
        n.step(now, Event::CadDone { busy: false })
    }

    fn node() -> Node<NoopCipher, Slot, Seq> {
        let num = NodeNum::new(2).expect("node");
        Node::new(
            num,
            Modem::LONG_FAST,
            NoopCipher,
            Slot {
                rec: NodeRecord { num },
            },
            Seq(0xABCD_0000),
        )
    }

    #[test]
    fn event_and_effect_variants_exist() {
        let bytes = [0u8; 0];
        let ev = Event::Received {
            bytes: &bytes,
            signal: Signal::from_snr(Snr::from_db(0)),
        };
        match ev {
            Event::Received { .. }
            | Event::TxReport(_)
            | Event::CadDone { .. }
            | Event::CadFailed
            | Event::Tick => {}
        }
        let _ = Effect::Transmit;
        let _ = Effect::Cad;
        let _ = SendError::QueueFull;
    }

    #[test]
    fn truncated_and_empty_rx_are_dropped() {
        let mut n = node();
        let now = Instant::from_millis(0);
        assert!(n.step(now, Event::Tick).is_none());
        assert!(
            n.step(now, Event::TxReport(TxReport::lora_only(Leg::Sent)))
                .is_none()
        );
        assert!(
            n.step(now, Event::TxReport(TxReport::lora_only(Leg::Busy)))
                .is_none()
        );
        assert!(
            n.step(
                now,
                Event::Received {
                    bytes: &[],
                    signal: Signal::from_snr(Snr::from_db(1)),
                }
            )
            .is_none()
        );
        assert!(
            n.step(
                now,
                Event::Received {
                    bytes: &[0u8; 8],
                    signal: Signal::from_snr(Snr::from_db(1)),
                }
            )
            .is_none()
        );
    }

    #[test]
    fn send_rejects_no_lora_and_oversize() {
        let mut n = node();
        let now = Instant::from_millis(1);
        let big = [0u8; mesh_data::MAX_PAYLOAD + 1];
        let oversize = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, &big);
        assert_eq!(n.send(now, &oversize), Err(SendError::PayloadTooLong));
        let no_lora = Outgoing::text(Destination::BROADCAST_NO_LORA, Hops::DEFAULT, b"hi");
        assert_eq!(n.send(now, &no_lora), Err(SendError::Dest));
    }

    #[test]
    fn send_mixes_ten_bit_counter_with_rng() {
        let mut n = node();
        let now = Instant::from_millis(0);
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi");
        let a = n.send(now, &msg).expect("id a");
        let b = n.send(now, &msg).expect("id b");
        assert_ne!(a, b);
        assert_eq!(a.get() & 0x03FF, 0);
        assert_eq!(b.get() & 0x03FF, 1);
        assert_eq!(a.get() & 0xFFFF_FC00, 0xABCD_0000 & 0xFFFF_FC00);
        assert!(n.next_wake().is_some());
    }

    #[test]
    fn packet_id_mixer_avoids_zero() {
        let num = NodeNum::new(2).expect("node");
        let mut n: Node<NoopCipher, Slot, Seq> = Node::new(
            num,
            Modem::LONG_FAST,
            NoopCipher,
            Slot {
                rec: NodeRecord { num },
            },
            Seq(0),
        );
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"");
        let id = n.send(Instant::ZERO, &msg).expect("id");
        assert_ne!(id.get(), 0);
        assert_eq!(id, PacketId::ONE);
    }

    #[test]
    fn send_then_tick_emits_encrypted_frame_for_aes() {
        let num = NodeNum::new(2).expect("node");
        let cipher = ChannelCipher::psk("LongFast", &[1]).expect("psk");
        let mut n: Node<ChannelCipher, Slot, Seq> = Node::new(
            num,
            Modem::LONG_FAST,
            cipher,
            Slot {
                rec: NodeRecord { num },
            },
            Seq(0x1111_0000),
        );
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hello");
        let id = n.send(Instant::ZERO, &msg).expect("id");
        let wake = n.next_wake().expect("wake");
        match tick_clear_cad(&mut n, wake) {
            Some(Effect::Transmit(frame)) => {
                let header = frame.header().expect("header");
                assert_eq!(header.id, Some(id));
                assert_eq!(header.channel.as_u8(), 8);
                assert_ne!(frame.payload(), b"hello");
                if let Ok(d) = Data::decode(frame.payload()) {
                    assert_ne!(d.payload, b"hello");
                }
            }
            other => panic!("expected transmit, got {other:?}"),
        }
    }

    #[test]
    fn two_noop_nodes_deliver_text() {
        let a_num = NodeNum::new(2).expect("a");
        let b_num = NodeNum::new(3).expect("b");
        let mut a: Node<NoopCipher, Slot, Seq> = Node::new(
            a_num,
            Modem::LONG_FAST,
            NoopCipher,
            Slot {
                rec: NodeRecord { num: a_num },
            },
            Seq(0x2222_0000),
        );
        let mut b: Node<NoopCipher, Slot, Seq> = Node::new(
            b_num,
            Modem::LONG_FAST,
            NoopCipher,
            Slot {
                rec: NodeRecord { num: b_num },
            },
            Seq(0x3333_0000),
        );
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi");
        a.send(Instant::ZERO, &msg).expect("send");
        let wake = a.next_wake().expect("wake");
        let mut bytes = [0u8; MAX_FRAME];
        let n = match tick_clear_cad(&mut a, wake) {
            Some(Effect::Transmit(frame)) => {
                let n = frame.len();
                bytes
                    .get_mut(..n)
                    .expect("buf")
                    .copy_from_slice(frame.as_bytes());
                n
            }
            other => panic!("tx, got {other:?}"),
        };
        let rx = bytes.get(..n).expect("rx");
        match b.step(
            wake,
            Event::Received {
                bytes: rx,
                signal: Signal::from_snr(Snr::from_db(0)),
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::Broadcast);
                assert!(!rx.meta.duplicate);
                let d = rx.stock_delivery().expect("stock");
                let data = Data::decode(d.plaintext).expect("data");
                assert_eq!(data.portnum, PortNum::TEXT_MESSAGE_APP);
                assert_eq!(data.payload, b"hi");
                assert_eq!(data.bitfield, Some(0));
            }
            other => panic!("expected received, got {other:?}"),
        }
    }

    fn rx_signal() -> Signal {
        Signal {
            snr: Snr::from_quarter_db(20),
            rssi_dbm: -73,
        }
    }

    fn text_frame(from: u32, to: Destination, id: u32, relay: Option<RelayByte>) -> Frame {
        let header = Header {
            to,
            from: NodeNum::new(from).expect("from"),
            id: PacketId::new(id),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: relay,
        };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield: Some(0),
            ..Data::default()
        };
        let mut buf = [0u8; 64];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    #[test]
    fn classifies_tous_broadcast_overheard_opaque_and_rxmeta() {
        let mut n = node();
        let us = n.num();
        let now = Instant::ZERO;
        let sig = rx_signal();

        let bcast = text_frame(9, Destination::BROADCAST, 1, None);
        match n.step(
            now,
            Event::Received {
                bytes: bcast.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::Broadcast);
                assert!(!rx.meta.duplicate);
                assert!(!rx.meta.relayed_by_us);
                assert_eq!(rx.meta.rssi_dbm, -73);
                assert_eq!(rx.meta.snr_quarter_db, 20);
                assert!(rx.stock_delivery().is_some());
            }
            other => panic!("{other:?}"),
        }

        match n.step(
            Instant::from_millis(1),
            Event::Received {
                bytes: bcast.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert!(rx.meta.duplicate);
                assert!(rx.stock_delivery().is_none());
            }
            other => panic!("{other:?}"),
        }

        let tous = text_frame(9, Destination::from(us), 2, Some(us.relay_byte()));
        match n.step(
            Instant::from_millis(2),
            Event::Received {
                bytes: tous.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::ToUs);
                assert!(rx.meta.relayed_by_us);
                assert!(rx.stock_delivery().is_some());
            }
            other => panic!("{other:?}"),
        }

        let other = NodeNum::new(8).expect("other");
        let overheard = text_frame(9, Destination::from(other), 3, None);
        match n.step(
            Instant::from_millis(3),
            Event::Received {
                bytes: overheard.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::Overheard);
                assert!(rx.stock_delivery().is_none());
            }
            other => panic!("{other:?}"),
        }

        let opaque_hdr = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(9).expect("from"),
            id: PacketId::new(4),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        let opaque = Frame::new(&opaque_hdr, b"\xffnot-data").expect("opaque");
        match n.step(
            Instant::from_millis(4),
            Event::Received {
                bytes: opaque.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::Opaque);
                assert!(!rx.decrypted);
                assert_eq!(rx.payload, b"\xffnot-data");
                assert!(rx.stock_delivery().is_none());
            }
            other => panic!("{other:?}"),
        }
        match n.step(
            Instant::from_millis(5),
            Event::Received {
                bytes: opaque.as_bytes(),
                signal: sig,
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(
                    rx.meta,
                    RxMeta {
                        duplicate: true,
                        relayed_by_us: false,
                        rssi_dbm: -73,
                        snr_quarter_db: 20,
                    }
                );
                assert_eq!(rx.addressing, Addressing::Opaque);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn send_queue_full_and_want_ack_on_unicast() {
        let mut n = node();
        let now = Instant::ZERO;
        let bcast = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi");
        for _ in 0..mesh_router::TX_QUEUE {
            n.send(now, &bcast).expect("fill");
        }
        assert_eq!(n.send(now, &bcast), Err(SendError::QueueFull));

        let mut n = node();
        let dest = Destination::from(NodeNum::new(9).expect("peer"));
        let mut uni = Outgoing::text(dest, Hops::DEFAULT, b"hi");
        uni.want_ack = true;
        n.send(now, &uni).expect("uni");
        let wake = n.next_wake().expect("wake");
        match tick_clear_cad(&mut n, wake) {
            Some(Effect::Transmit(frame)) => {
                let h = frame.header().expect("h");
                let mut want = h;
                want.want_ack = true;
                want.to = dest;
                assert_eq!(h, want);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn own_from_is_ignored_and_to_slot_is_whole_value() {
        let mut n = node();
        let now = Instant::ZERO;
        let own = text_frame(2, Destination::BROADCAST, 1, None);
        assert!(
            n.step(
                now,
                Event::Received {
                    bytes: own.as_bytes(),
                    signal: rx_signal(),
                }
            )
            .is_none()
        );

        let peer = text_frame(9, Destination::BROADCAST, 2, None);
        match n.step(
            now,
            Event::Received {
                bytes: peer.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => {
                let slot = rx.to_slot().expect("slot");
                let want = HeardSlot::new(
                    Addressing::Broadcast,
                    RxMeta {
                        duplicate: false,
                        relayed_by_us: false,
                        rssi_dbm: -73,
                        snr_quarter_db: 20,
                    },
                    true,
                    HeardIds {
                        from: 9,
                        to: Destination::BROADCAST.as_u32(),
                        id: 2,
                        channel: 0,
                        hop_limit: Hops::DEFAULT.as_u8(),
                        hop_start: Hops::DEFAULT.as_u8(),
                        want_ack: false,
                        via_mqtt: false,
                        next_hop: 0,
                        relay_node: 0,
                    },
                    rx.payload,
                )
                .expect("want");
                assert_eq!(slot, want);
                let hop0 = Header {
                    to: Destination::BROADCAST,
                    from: NodeNum::new(9).expect("from"),
                    id: PacketId::new(8),
                    hop_limit: Hops::ZERO,
                    hop_start: Hops::ZERO,
                    want_ack: false,
                    via_mqtt: false,
                    channel: ChannelHash::new(0),
                    next_hop: None,
                    relay_node: None,
                };
                let classified = ClassifiedRx {
                    addressing: Addressing::Broadcast,
                    meta: RxMeta {
                        duplicate: false,
                        relayed_by_us: false,
                        rssi_dbm: 0,
                        snr_quarter_db: 0,
                    },
                    header: hop0,
                    payload: &[],
                    decrypted: true,
                };
                assert_eq!(classified.stock_delivery(), None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn channel_cipher_nodes_deliver_text() {
        let a_num = NodeNum::new(2).expect("a");
        let b_num = NodeNum::new(3).expect("b");
        let mut a: Node<ChannelCipher, Slot, Seq> = Node::new(
            a_num,
            Modem::LONG_FAST,
            ChannelCipher::psk("LongFast", &[1]).expect("psk"),
            Slot {
                rec: NodeRecord { num: a_num },
            },
            Seq(0x2222_0000),
        );
        let mut b: Node<ChannelCipher, Slot, Seq> = Node::new(
            b_num,
            Modem::LONG_FAST,
            ChannelCipher::psk("LongFast", &[1]).expect("psk"),
            Slot {
                rec: NodeRecord { num: b_num },
            },
            Seq(0x3333_0000),
        );
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi");
        a.send(Instant::ZERO, &msg).expect("send");
        let wake = a.next_wake().expect("wake");
        let mut bytes = [0u8; MAX_FRAME];
        let n = match tick_clear_cad(&mut a, wake) {
            Some(Effect::Transmit(frame)) => {
                let n = frame.len();
                bytes
                    .get_mut(..n)
                    .expect("buf")
                    .copy_from_slice(frame.as_bytes());
                n
            }
            other => panic!("tx, got {other:?}"),
        };
        match b.step(
            wake,
            Event::Received {
                bytes: bytes.get(..n).expect("rx"),
                signal: Signal::from_snr(Snr::from_db(0)),
            },
        ) {
            Some(Effect::Received(rx)) => {
                assert_eq!(rx.addressing, Addressing::Broadcast);
                let d = rx.stock_delivery().expect("stock");
                let data = Data::decode(d.plaintext).expect("data");
                assert_eq!(
                    data,
                    Data {
                        portnum: PortNum::TEXT_MESSAGE_APP,
                        payload: b"hi",
                        bitfield: Some(0),
                        ..Data::default()
                    }
                );
            }
            other => panic!("{other:?}"),
        }
    }

    fn take_tx<B: Battery>(n: &mut Node<NoopCipher, Slot, Seq, B>, now: Instant) -> Option<Frame> {
        let effect = match n.step(now, Event::Tick) {
            Some(Effect::Cad) => n.step(now, Event::CadDone { busy: false }),
            other => other,
        };
        match effect {
            Some(Effect::Transmit(frame)) => {
                let frame = *frame;
                let _ = n.step(now, Event::TxReport(TxReport::lora_only(Leg::Sent)));
                Some(frame)
            }
            _ => None,
        }
    }

    fn want_ack_text(dest: Destination, hop: Hops, id: Option<PacketId>) -> Outgoing<'static> {
        Outgoing {
            dest,
            hop_limit: hop,
            want_ack: true,
            channel: 0,
            id,
            data: Data {
                portnum: PortNum::TEXT_MESSAGE_APP,
                payload: b"ack-me",
                bitfield: Some(2),
                ..Data::default()
            },
        }
    }

    #[test]
    fn send_stamps_from_generates_id_and_caps_hops() {
        let mut n = node();
        n.set_max_hop_limit(Hops::new(2).expect("max"));
        let now = Instant::ZERO;
        let given = PacketId::new(0x1111_0001).expect("id");
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::MAX,
            want_ack: false,
            channel: 0,
            id: Some(given),
            data: Data {
                portnum: PortNum::TEXT_MESSAGE_APP,
                payload: b"raw",
                bitfield: Some(0),
                ..Data::default()
            },
        };
        assert_eq!(n.send(now, &msg).expect("id"), given);
        let wake = n.next_wake().expect("wake");
        let frame = take_tx(&mut n, wake).expect("tx");
        let h = frame.header().expect("hdr");
        assert_eq!(h.from, n.num());
        assert_eq!(h.id, Some(given));
        assert_eq!(h.hop_limit.as_u8(), 2);
        assert_eq!(h.hop_start.as_u8(), 2);

        let assigned = n
            .send(
                Instant::from_millis(10),
                &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"x"),
            )
            .expect("assigned");
        assert_ne!(assigned, given);
        let wake = n.next_wake().expect("wake");
        let frame = take_tx(&mut n, wake).expect("tx");
        assert_eq!(frame.header().expect("hdr").from, n.num());
        assert_eq!(frame.header().expect("hdr").id, Some(assigned));
    }

    #[test]
    fn send_rejects_airtime_and_queue_full() {
        let mut n = node();
        let now = Instant::ZERO;
        n.note_airtime(now, 10_000);
        assert_eq!(
            n.send(
                now,
                &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"x")
            ),
            Err(SendError::Airtime)
        );

        let mut n = node();
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"q");
        for _ in 0..TX_QUEUE {
            n.send(now, &msg).expect("queued");
        }
        assert_eq!(n.send(now, &msg), Err(SendError::QueueFull));
    }

    fn ack_frame(from: u32, to: NodeNum, id: u32, want_ack: bool) -> Frame {
        let header = Header {
            to: Destination::from(to),
            from: NodeNum::new(from).expect("from"),
            id: PacketId::new(id),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield: Some(2),
            ..Data::default()
        };
        let mut buf = [0u8; 64];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    #[test]
    fn want_ack_to_us_originates_routing_ack() {
        let mut n = node();
        let peer = NodeNum::new(9).expect("peer");
        n.store_mut().record_mut(peer);
        let now = Instant::ZERO;
        let frame = ack_frame(peer.get(), n.num(), 0x55, true);
        match n.step(
            now,
            Event::Received {
                bytes: frame.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => assert_eq!(rx.addressing, Addressing::ToUs),
            other => panic!("{other:?}"),
        }
        let wake = n.next_wake().expect("wake");
        let tx = take_tx(&mut n, wake).expect("ack tx");
        let h = tx.header().expect("hdr");
        assert_eq!(h.to, Destination::from(peer));
        assert_eq!(h.from, n.num());
        assert!(!h.want_ack);
        let data = Data::decode(tx.payload()).expect("data");
        assert_eq!(data.portnum, PortNum::ROUTING_APP);
        assert_eq!(data.request_id, 0x55);
        assert_eq!(
            mesh_data::decode_routing(data.payload).expect("err"),
            RoutingError::None
        );
    }

    #[test]
    fn want_ack_retries_then_reports_max_retransmit() {
        let mut n = node();
        let dest = Destination::from(NodeNum::new(9).expect("peer"));
        let now = Instant::ZERO;
        let id = n
            .send(now, &want_ack_text(dest, Hops::DEFAULT, None))
            .expect("send");
        let mut txs = 0u8;
        let mut nak = false;
        for _ in 0..16 {
            let Some(wake) = n.next_wake() else {
                break;
            };
            let effect = match n.step(wake, Event::Tick) {
                Some(Effect::Cad) => n.step(wake, Event::CadDone { busy: false }),
                other => other,
            };
            match effect {
                Some(Effect::Transmit(frame)) => {
                    assert_eq!(frame.header().expect("hdr").id, Some(id));
                    txs = txs.saturating_add(1);
                    let _ = n.step(wake, Event::TxReport(TxReport::lora_only(Leg::Sent)));
                }
                Some(Effect::Received(rx)) => {
                    let data = Data::decode(rx.payload).expect("data");
                    assert_eq!(data.portnum, PortNum::ROUTING_APP);
                    assert_eq!(data.request_id, id.get());
                    assert_eq!(
                        mesh_data::decode_routing(data.payload).expect("err"),
                        RoutingError::MaxRetransmit
                    );
                    nak = true;
                    break;
                }
                Some(Effect::Cad) | None => {}
            }
        }
        assert_eq!(txs, ACK_RETRIES.saturating_add(1));
        assert!(nak);
    }

    #[test]
    fn implicit_broadcast_ack_clears_retries() {
        let mut n = node();
        let now = Instant::ZERO;
        let id = n
            .send(
                now,
                &want_ack_text(Destination::BROADCAST, Hops::DEFAULT, None),
            )
            .expect("send");
        let wake = n.next_wake().expect("wake");
        let orig = take_tx(&mut n, wake).expect("orig");
        let mut header = orig.header().expect("hdr");
        header.hop_limit = Hops::new(header.hop_limit.as_u8().saturating_sub(1)).expect("hop");
        header.relay_node = NodeNum::new(9).map(|p| p.relay_byte());
        let relayed = Frame::new(&header, orig.payload()).expect("relay");
        match n.step(
            Instant::from_millis(50),
            Event::Received {
                bytes: relayed.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => {
                let data = Data::decode(rx.payload).expect("data");
                assert_eq!(data.portnum, PortNum::ROUTING_APP);
                assert_eq!(data.request_id, id.get());
                assert_eq!(
                    mesh_data::decode_routing(data.payload).expect("err"),
                    RoutingError::None
                );
            }
            other => panic!("{other:?}"),
        }
        let later = Instant::from_millis(60_000);
        match n.step(later, Event::Tick) {
            Some(Effect::Cad) | Some(Effect::Transmit(_)) | Some(Effect::Received(_)) => {
                panic!("retried after implicit ack")
            }
            None => {}
        }
    }

    #[test]
    fn nodeinfo_boot_periodic_and_unknown_without_client() {
        let mut n = node();
        let owner = Owner::from_bytes(b"ab", b"Ada", &[0x42; 32]).expect("owner");
        n.set_owner(owner);
        n.boot(Instant::ZERO);
        let wake = n.next_wake().expect("wake");
        let tx = take_tx(&mut n, wake).expect("boot");
        let data = Data::decode(tx.payload()).expect("data");
        assert_eq!(data.portnum, PortNum::NODEINFO_APP);
        assert_eq!(
            mesh_data::decode_user_public_key(data.payload).expect("key"),
            [0x42; 32]
        );

        let periodic = Instant::from_millis(NODEINFO_INTERVAL_MS);
        let _ = n.step(periodic, Event::Tick);
        let wake = n.next_wake().expect("wake");
        let tx = take_tx(&mut n, wake).expect("periodic");
        let data = Data::decode(tx.payload()).expect("data");
        assert_eq!(data.portnum, PortNum::NODEINFO_APP);

        let mut n = node();
        n.set_owner(owner);
        let frame = text_frame(9, Destination::BROADCAST, 99, None);
        match n.step(
            Instant::ZERO,
            Event::Received {
                bytes: frame.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => assert_eq!(rx.addressing, Addressing::Broadcast),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            drain_nodeinfo(&mut n),
            Some(NodeInfoTx {
                to: 9,
                want_response: true,
            })
        );
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct NodeInfoTx {
        to: u32,
        want_response: bool,
    }

    fn drain_nodeinfo(n: &mut Node<NoopCipher, Slot, Seq>) -> Option<NodeInfoTx> {
        for _ in 0..8 {
            let wake = n.next_wake()?;
            let tx = take_tx(n, wake)?;
            let header = tx.header().ok()?;
            let data = Data::decode(tx.payload()).ok()?;
            if data.portnum == PortNum::NODEINFO_APP {
                return Some(NodeInfoTx {
                    to: header.to.as_u32(),
                    want_response: data.want_response,
                });
            }
        }
        None
    }

    #[derive(Clone, Copy)]
    struct FixedBattery(BatteryReading);

    impl Battery for FixedBattery {
        fn sample(&self) -> BatteryReading {
            self.0
        }
    }

    #[test]
    fn telemetry_interval_battery_firehose_and_decode() {
        struct Case {
            name: &'static str,
            reading: BatteryReading,
            cfg: TelemetryConfig,
            want_tx: bool,
            want: DeviceMetrics,
        }
        let cases = [
            Case {
                name: "usb_default_interval",
                reading: BatteryReading::USB,
                cfg: TelemetryConfig::FACTORY,
                want_tx: true,
                want: DeviceMetrics {
                    battery_level: mesh_data::USB_BATTERY_LEVEL,
                    voltage_mv: 0,
                    channel_utilization_percent: 0,
                    air_util_tx_percent: 0,
                    uptime_seconds: 30,
                },
            },
            Case {
                name: "lipo_3700",
                reading: BatteryReading {
                    millivolts: 3700,
                    usb_powered: false,
                },
                cfg: TelemetryConfig::FACTORY,
                want_tx: true,
                want: DeviceMetrics {
                    battery_level: lipo_percent(3700),
                    voltage_mv: 3700,
                    channel_utilization_percent: 0,
                    air_util_tx_percent: 0,
                    uptime_seconds: 30,
                },
            },
            Case {
                name: "disabled",
                reading: BatteryReading::USB,
                cfg: TelemetryConfig {
                    enabled: false,
                    device_update_interval_secs: 0,
                },
                want_tx: false,
                want: DeviceMetrics::EMPTY,
            },
        ];
        for case in cases {
            let num = NodeNum::new(2).expect("node");
            let mut n: Node<NoopCipher, Slot, Seq, FixedBattery> = Node::with_battery(
                num,
                Modem::LONG_FAST,
                NoopCipher,
                Slot {
                    rec: NodeRecord { num },
                },
                Seq(0xABCD_0000),
                FixedBattery(case.reading),
            );
            n.set_telemetry_config(Instant::ZERO, case.cfg);
            n.boot(Instant::ZERO);
            if let Some(wake) = n.next_wake() {
                let _ = take_tx(&mut n, wake);
            }
            let now = Instant::from_millis(TELEMETRY_START_DELAY_MS);
            if !case.want_tx {
                assert!(n.step(now, Event::Tick).is_none(), "{}", case.name);
                continue;
            }
            match n.step(now, Event::Tick) {
                Some(Effect::Received(rx)) => {
                    assert_eq!(rx.addressing, Addressing::Broadcast, "{}", case.name);
                    let data = Data::decode(rx.payload).expect(case.name);
                    assert_eq!(data.portnum, PortNum::TELEMETRY_APP, "{}", case.name);
                    assert_eq!(
                        mesh_data::decode_device_metrics(data.payload).expect(case.name),
                        case.want,
                        "{}",
                        case.name
                    );
                }
                other => panic!("{}: {other:?}", case.name),
            }
            let wake = n.next_wake().expect(case.name);
            let tx = take_tx(&mut n, wake).expect(case.name);
            let data = Data::decode(tx.payload()).expect(case.name);
            assert_eq!(data.portnum, PortNum::TELEMETRY_APP, "{}", case.name);
            assert_eq!(
                mesh_data::decode_device_metrics(data.payload).expect(case.name),
                case.want,
                "{}",
                case.name
            );
        }

        let mut n = node();
        let mut buf = [0u8; 64];
        let metrics = DeviceMetrics {
            battery_level: 42,
            voltage_mv: 3600,
            channel_utilization_percent: 8,
            air_util_tx_percent: 2,
            uptime_seconds: 9,
        };
        let pn = mesh_data::encode_device_metrics(metrics, &mut buf).expect("enc");
        let payload = buf.get(..pn).expect("pl");
        let data = Data {
            portnum: PortNum::TELEMETRY_APP,
            payload,
            bitfield: Some(0),
            ..Data::default()
        };
        let mut encoded = [0u8; 128];
        let dn = data.encode(&mut encoded).expect("data");
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(9).expect("from"),
            id: PacketId::new(7),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let frame = Frame::new(&header, encoded.get(..dn).expect("bytes")).expect("frame");
        match n.step(
            Instant::ZERO,
            Event::Received {
                bytes: frame.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => {
                let got = Data::decode(rx.payload).expect("rx");
                assert_eq!(got.portnum, PortNum::TELEMETRY_APP);
                assert_eq!(
                    mesh_data::decode_device_metrics(got.payload).expect("metrics"),
                    metrics
                );
            }
            other => panic!("{other:?}"),
        }
    }

    fn text_frame_hops(
        from: u32,
        id: u32,
        hop_start: u8,
        hop_limit: u8,
        bitfield: Option<u32>,
    ) -> Frame {
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(from).expect("from"),
            id: PacketId::new(id),
            hop_limit: Hops::new(hop_limit).expect("lim"),
            hop_start: Hops::new(hop_start).expect("start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield,
            ..Data::default()
        };
        let mut buf = [0u8; 64];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    #[test]
    fn unknown_nodeinfo_matches_stock_unicast_throttle() {
        #[derive(Clone, Copy)]
        struct Case {
            name: &'static str,
            from: u32,
            hop_start: u8,
            hop_limit: u8,
            air_len: Option<usize>,
            after_first: bool,
            want: Option<NodeInfoTx>,
        }
        let unicast = NodeInfoTx {
            to: 9,
            want_response: true,
        };
        let cases = [
            Case {
                name: "nearby_unknown_unicast",
                from: 9,
                hop_start: 3,
                hop_limit: 3,
                air_len: None,
                after_first: false,
                want: Some(unicast),
            },
            Case {
                name: "second_unknown_throttled",
                from: 10,
                hop_start: 3,
                hop_limit: 3,
                air_len: None,
                after_first: true,
                want: None,
            },
            Case {
                name: "hops_used_above_limit_plus_two",
                from: 9,
                hop_start: 7,
                hop_limit: 0,
                air_len: None,
                after_first: false,
                want: None,
            },
            Case {
                name: "channel_util_at_least_25",
                from: 9,
                hop_start: 3,
                hop_limit: 3,
                air_len: Some(10_000),
                after_first: false,
                want: None,
            },
        ];
        for case in cases {
            let mut n = node();
            if let Some(len) = case.air_len {
                n.note_airtime(Instant::ZERO, len);
            }
            if case.after_first {
                let first = text_frame_hops(9, 1, 3, 3, Some(0));
                let _ = n.step(
                    Instant::ZERO,
                    Event::Received {
                        bytes: first.as_bytes(),
                        signal: rx_signal(),
                    },
                );
                assert_eq!(drain_nodeinfo(&mut n), Some(unicast), "{}", case.name);
            }
            let now = Instant::from_millis(1);
            let frame = text_frame_hops(case.from, 2, case.hop_start, case.hop_limit, Some(0));
            let _ = n.step(
                now,
                Event::Received {
                    bytes: frame.as_bytes(),
                    signal: rx_signal(),
                },
            );
            assert_eq!(drain_nodeinfo(&mut n), case.want, "{}", case.name);
        }
    }

    fn sf_pos() -> SavedPosition {
        SavedPosition {
            latitude_i: 375_118_047,
            longitude_i: -1_220_800_000,
            altitude: None,
            precision_bits: 13,
            location_source: mesh_data::LocSource::MANUAL,
        }
    }

    fn drain_position(n: &mut Node<NoopCipher, Slot, Seq>) -> Option<Frame> {
        for _ in 0..16 {
            let wake = n.next_wake()?;
            let Some(tx) = take_tx(n, wake) else {
                continue;
            };
            let Ok(data) = Data::decode(tx.payload()) else {
                continue;
            };
            if data.portnum == PortNum::POSITION_APP {
                return Some(tx);
            }
        }
        None
    }

    #[test]
    fn position_boot_periodic_without_client() {
        let mut n = node();
        n.set_position(Some(sf_pos()));
        n.boot(Instant::ZERO);
        let tx = drain_position(&mut n).expect("boot tick");
        let data = Data::decode(tx.payload()).expect("data");
        assert_eq!(data.portnum, PortNum::POSITION_APP);
        let want = mesh_data::apply_precision(sf_pos()).expect("prec");
        assert_eq!(
            mesh_data::decode_position(data.payload).expect("pos"),
            mesh_data::DecodedPosition {
                latitude_i: Some(want.latitude_i),
                longitude_i: Some(want.longitude_i),
                altitude: None,
                precision_bits: 13,
                location_source: mesh_data::LocSource::MANUAL,
            }
        );
        assert_eq!(n.position(), Some(sf_pos()));

        let periodic = Instant::from_millis(POSITION_INTERVAL_MS);
        let _ = n.step(periodic, Event::Tick);
        let tx = drain_position(&mut n).expect("periodic");
        let data = Data::decode(tx.payload()).expect("data");
        assert_eq!(data.portnum, PortNum::POSITION_APP);
    }

    #[test]
    fn position_decode_received() {
        let mut n = node();
        let mut payload = [0u8; 64];
        let pn = mesh_data::encode_position(sf_pos(), &mut payload).expect("enc");
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(9).expect("from"),
            id: PacketId::new(7),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let data = Data {
            portnum: PortNum::POSITION_APP,
            payload: payload.get(..pn).expect("pl"),
            bitfield: Some(0),
            ..Data::default()
        };
        let mut buf = [0u8; 128];
        let nenc = data.encode(&mut buf).expect("data");
        let frame = Frame::new(&header, buf.get(..nenc).expect("fr")).expect("frame");
        match n.step(
            Instant::ZERO,
            Event::Received {
                bytes: frame.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => {
                let got = Data::decode(rx.payload).expect("data");
                assert_eq!(got.portnum, PortNum::POSITION_APP);
                let want = mesh_data::apply_precision(sf_pos()).expect("prec");
                assert_eq!(
                    mesh_data::decode_position(got.payload).expect("pos"),
                    mesh_data::DecodedPosition {
                        latitude_i: Some(want.latitude_i),
                        longitude_i: Some(want.longitude_i),
                        altitude: None,
                        precision_bits: 13,
                        location_source: mesh_data::LocSource::MANUAL,
                    }
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sealed_routing_ack_uses_channel_key() {
        let num = NodeNum::new(2).expect("node");
        let peer = NodeNum::new(9).expect("peer");
        let cipher = ChannelCipher::psk("LongFast", &[1]).expect("psk");
        let mut n: Node<ChannelCipher, Slot, Seq> = Node::new(
            num,
            Modem::LONG_FAST,
            cipher,
            Slot {
                rec: NodeRecord { num: peer },
            },
            Seq(0x4444_0000),
        );
        let header = Header {
            to: Destination::from(num),
            from: peer,
            id: PacketId::new(0x77),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: true,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield: Some(2),
            ..Data::default()
        };
        let mut plain = [0u8; 64];
        let nplain = data.encode(&mut plain).expect("data");
        let mut sealed = PayloadBuf::new();
        sealed
            .fill_from_slice(plain.get(..nplain).expect("pl"))
            .expect("fill");
        let mut tx_cipher = ChannelCipher::psk("LongFast", &[1]).expect("psk");
        let ch = tx_cipher
            .seal(KeySlot::Channel(0), &header, None, 0, &mut sealed)
            .expect("seal");
        let mut hdr = header;
        hdr.channel = ch;
        let frame = Frame::new(&hdr, sealed.as_slice()).expect("frame");
        match n.step(
            Instant::ZERO,
            Event::Received {
                bytes: frame.as_bytes(),
                signal: rx_signal(),
            },
        ) {
            Some(Effect::Received(rx)) => assert!(rx.decrypted),
            other => panic!("{other:?}"),
        }
        let wake = n.next_wake().expect("wake");
        match tick_clear_cad(&mut n, wake) {
            Some(Effect::Transmit(ack)) => {
                assert_ne!(ack.payload(), b"hi");
                assert!(Data::decode(ack.payload()).is_err());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn tx_report_busy_requeues_failed_and_inhibited_do_not() {
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"tx");
        let mut busy = node();
        busy.send(Instant::ZERO, &msg).expect("send");
        let wake = busy.next_wake().expect("wake");
        assert!(matches!(
            tick_clear_cad(&mut busy, wake),
            Some(Effect::Transmit(_))
        ));
        assert!(
            busy.step(wake, Event::TxReport(TxReport::lora_only(Leg::Busy)))
                .is_none()
        );
        assert!(busy.next_wake().is_some());

        let mut failed = node();
        failed.send(Instant::ZERO, &msg).expect("send");
        let wake = failed.next_wake().expect("wake");
        assert!(matches!(
            tick_clear_cad(&mut failed, wake),
            Some(Effect::Transmit(_))
        ));
        assert!(matches!(
            failed.step(wake, Event::TxReport(TxReport::lora_only(Leg::Failed))),
            Some(Effect::Cad)
        ));
        assert!(failed.next_wake().is_some());

        let mut inhibited = node();
        inhibited.send(Instant::ZERO, &msg).expect("send");
        let wake = inhibited.next_wake().expect("wake");
        assert!(matches!(
            tick_clear_cad(&mut inhibited, wake),
            Some(Effect::Transmit(_))
        ));
        assert!(
            inhibited
                .step(
                    wake,
                    Event::TxReport(TxReport {
                        lora: Leg::Inhibited,
                        udp: Leg::Inhibited,
                    })
                )
                .is_none()
        );
        assert!(inhibited.next_wake().is_none());
    }

    fn traceroute_frame(
        from: u32,
        to: Destination,
        id: u32,
        hop_start: u8,
        hop_limit: u8,
        request_id: u32,
        payload: &[u8],
    ) -> Frame {
        let header = Header {
            to,
            from: NodeNum::new(from).expect("from"),
            id: PacketId::new(id),
            hop_limit: Hops::new(hop_limit).expect("lim"),
            hop_start: Hops::new(hop_start).expect("start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: None,
        };
        let data = Data {
            portnum: PortNum::TRACEROUTE_APP,
            payload,
            request_id,
            bitfield: Some(0),
            ..Data::default()
        };
        let mut buf = [0u8; 128];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    fn rx_discovery(payload: &[u8]) -> RouteDiscovery {
        let data = Data::decode(payload).expect("data");
        assert_eq!(data.portnum, PortNum::TRACEROUTE_APP);
        RouteDiscovery::decode(data.payload).expect("rd")
    }

    fn neighbor_frame(
        from: u32,
        id: u32,
        hop_start: u8,
        hop_limit: u8,
        relay: Option<u32>,
        bitfield: Option<u32>,
    ) -> Frame {
        let from_num = NodeNum::new(from).expect("from");
        let header = Header {
            to: Destination::BROADCAST,
            from: from_num,
            id: PacketId::new(id),
            hop_limit: Hops::new(hop_limit).expect("lim"),
            hop_start: Hops::new(hop_start).expect("start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: relay
                .and_then(NodeNum::new)
                .map(|num| num.relay_byte())
                .or(Some(from_num.relay_byte())),
        };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"hi",
            bitfield,
            ..Data::default()
        };
        let mut buf = [0u8; 64];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    #[test]
    fn on_received_feeds_direct_neighbor_table() {
        struct Case {
            name: &'static str,
            prior: Option<(u32, i8)>,
            from: u32,
            hop_start: u8,
            hop_limit: u8,
            relay: Option<u32>,
            bitfield: Option<u32>,
            opaque: bool,
            snr: i8,
            at: u64,
            want: Option<NeighborEntry>,
            want_prior: Option<NeighborEntry>,
        }
        let cases = [
            Case {
                name: "direct_records_from",
                prior: None,
                from: 9,
                hop_start: 3,
                hop_limit: 3,
                relay: None,
                bitfield: Some(0),
                opaque: false,
                snr: 8,
                at: 10,
                want: Some(NeighborEntry {
                    num: NodeNum::new(9).expect("n"),
                    last_heard: Instant::from_millis(10),
                    snr: Snr::from_quarter_db(8),
                    interval_secs: 0,
                }),
                want_prior: None,
            },
            Case {
                name: "multi_hop_skips_originator",
                prior: None,
                from: 9,
                hop_start: 3,
                hop_limit: 2,
                relay: Some(11),
                bitfield: Some(0),
                opaque: false,
                snr: 8,
                at: 10,
                want: None,
                want_prior: None,
            },
            Case {
                name: "relay_node_updates_existing",
                prior: Some((11, 4)),
                from: 9,
                hop_start: 3,
                hop_limit: 2,
                relay: Some(11),
                bitfield: Some(0),
                opaque: false,
                snr: 12,
                at: 20,
                want: None,
                want_prior: Some(NeighborEntry {
                    num: NodeNum::new(11).expect("n"),
                    last_heard: Instant::from_millis(20),
                    snr: Snr::from_quarter_db(12),
                    interval_secs: 0,
                }),
            },
            Case {
                name: "opaque_direct_records_from",
                prior: None,
                from: 9,
                hop_start: 3,
                hop_limit: 3,
                relay: None,
                bitfield: Some(0),
                opaque: true,
                snr: 8,
                at: 10,
                want: Some(NeighborEntry {
                    num: NodeNum::new(9).expect("n"),
                    last_heard: Instant::from_millis(10),
                    snr: Snr::from_quarter_db(8),
                    interval_secs: 0,
                }),
                want_prior: None,
            },
        ];
        for case in cases {
            let mut node = node();
            if let Some((from, snr)) = case.prior {
                let frame = neighbor_frame(from, 1, 3, 3, None, Some(0));
                let _ = node.step(
                    Instant::from_millis(1),
                    Event::Received {
                        bytes: frame.as_bytes(),
                        signal: Signal {
                            snr: Snr::from_quarter_db(snr),
                            rssi_dbm: 0,
                        },
                    },
                );
            }
            let frame = if case.opaque {
                let from_num = NodeNum::new(case.from).expect("from");
                let header = Header {
                    to: Destination::BROADCAST,
                    from: from_num,
                    id: PacketId::new(2),
                    hop_limit: Hops::new(case.hop_limit).expect("lim"),
                    hop_start: Hops::new(case.hop_start).expect("start"),
                    want_ack: false,
                    via_mqtt: false,
                    channel: ChannelHash::new(8),
                    next_hop: None,
                    relay_node: Some(from_num.relay_byte()),
                };
                Frame::new(&header, b"\xffnot-data").expect("opaque")
            } else {
                neighbor_frame(
                    case.from,
                    2,
                    case.hop_start,
                    case.hop_limit,
                    case.relay,
                    case.bitfield,
                )
            };
            let _ = node.step(
                Instant::from_millis(case.at),
                Event::Received {
                    bytes: frame.as_bytes(),
                    signal: Signal {
                        snr: Snr::from_quarter_db(case.snr),
                        rssi_dbm: 0,
                    },
                },
            );
            let from = NodeNum::new(case.from).expect("from");
            assert_eq!(node.neighbors().get(from), case.want, "from {}", case.name);
            if let Some((prior, _)) = case.prior {
                assert_eq!(
                    node.neighbors().get(NodeNum::new(prior).expect("p")),
                    case.want_prior,
                    "prior {}",
                    case.name
                );
            }
        }
    }

    #[test]
    fn traceroute_relay_appends_id_and_snr() {
        struct Case {
            name: &'static str,
            dest: u32,
            hop_start: u8,
            hop_limit: u8,
            request_id: u32,
            prior: Option<(u32, i8)>,
            want_tx: bool,
        }
        let cases = [
            Case {
                name: "overheard_request_first_hop",
                dest: 0x33,
                hop_start: 3,
                hop_limit: 3,
                request_id: 0,
                prior: None,
                want_tx: true,
            },
            Case {
                name: "overheard_request_unknown_hops",
                dest: 0x33,
                hop_start: 3,
                hop_limit: 1,
                request_id: 0,
                prior: None,
                want_tx: true,
            },
            Case {
                name: "overheard_request_prior_hop",
                dest: 0x33,
                hop_start: 3,
                hop_limit: 2,
                request_id: 0,
                prior: Some((0x11, 8)),
                want_tx: true,
            },
            Case {
                name: "overheard_reply_route_back",
                dest: 0x33,
                hop_start: 3,
                hop_limit: 3,
                request_id: 0xAB,
                prior: None,
                want_tx: true,
            },
            Case {
                name: "broadcast_request",
                dest: u32::MAX,
                hop_start: 3,
                hop_limit: 3,
                request_id: 0,
                prior: None,
                want_tx: true,
            },
            Case {
                name: "destination_does_not_append",
                dest: 2,
                hop_start: 3,
                hop_limit: 3,
                request_id: 0,
                prior: None,
                want_tx: false,
            },
            Case {
                name: "hop_limit_zero_does_not_relay",
                dest: 0x33,
                hop_start: 3,
                hop_limit: 0,
                request_id: 0,
                prior: None,
                want_tx: false,
            },
        ];
        for case in cases {
            let mut n = node();
            let peer = NodeNum::new(9).expect("peer");
            n.store_mut().record_mut(peer);
            let towards = case.request_id == 0;
            let mut payload_buf = [0u8; 64];
            let mut start = RouteDiscovery::default();
            let payload = if let Some((node, snr)) = case.prior {
                start.apply_relay_hop(node, snr, Some(0), towards);
                let pn = start.encode(&mut payload_buf).expect("prior");
                payload_buf.get(..pn).expect("pl")
            } else {
                &[]
            };
            let to = if case.dest == u32::MAX {
                Destination::BROADCAST
            } else {
                Destination::from_u32(case.dest)
            };
            let frame = traceroute_frame(
                9,
                to,
                1,
                case.hop_start,
                case.hop_limit,
                case.request_id,
                payload,
            );
            let rx = match n.step(
                Instant::ZERO,
                Event::Received {
                    bytes: frame.as_bytes(),
                    signal: rx_signal(),
                },
            ) {
                Some(Effect::Received(rx)) => rx_discovery(rx.payload),
                other => panic!("{}: {other:?}", case.name),
            };
            let hops = RouteDiscovery::hops_taken(case.hop_start, case.hop_limit, true);
            let mut want = start;
            if case.want_tx {
                want.apply_relay_hop(n.num().get(), 20, hops, towards);
            }
            assert_eq!(rx, want, "rx {}", case.name);
            if case.want_tx {
                let wake = n.next_wake().expect(case.name);
                let tx = take_tx(&mut n, wake).expect(case.name);
                let header = tx.header().expect("hdr");
                assert_eq!(
                    header.hop_limit.as_u8(),
                    case.hop_limit.saturating_sub(1),
                    "hops {}",
                    case.name
                );
                assert_eq!(
                    header.relay_node,
                    Some(n.num().relay_byte()),
                    "{}",
                    case.name
                );
                assert_eq!(rx_discovery(tx.payload()), want, "tx {}", case.name);
            } else {
                assert!(n.next_wake().is_none(), "tx {}", case.name);
            }
        }
    }

    fn neighborinfo_frame(
        from: u32,
        last_sent_by: u32,
        interval: u32,
        hop_start: u8,
        hop_limit: u8,
        dummy: bool,
        want_response: bool,
    ) -> Frame {
        let from_num = NodeNum::new(from).expect("from");
        let header = Header {
            to: Destination::BROADCAST,
            from: from_num,
            id: PacketId::new(7),
            hop_limit: Hops::new(hop_limit).expect("lim"),
            hop_start: Hops::new(hop_start).expect("start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(0),
            next_hop: None,
            relay_node: Some(from_num.relay_byte()),
        };
        let mut info = mesh_data::NeighborInfo {
            node_id: from,
            last_sent_by_id: last_sent_by,
            node_broadcast_interval_secs: interval,
            neighbors: Default::default(),
        };
        info.neighbors
            .push(mesh_data::Neighbor {
                node_id: if dummy { 0 } else { 11 },
                snr_quarter_db: 0,
                last_rx_time: 0,
                node_broadcast_interval_secs: 0,
            })
            .expect("n");
        let mut ni = [0u8; 64];
        let nn = encode_neighbor_info(&info, true, &mut ni).expect("ni");
        let data = Data {
            portnum: PortNum::NEIGHBORINFO_APP,
            payload: ni.get(..nn).expect("p"),
            want_response,
            bitfield: Some(0),
            ..Data::default()
        };
        let mut buf = [0u8; 128];
        let n = data.encode(&mut buf).expect("data");
        Frame::new(&header, buf.get(..n).expect("pl")).expect("frame")
    }

    fn decode_ni(payload: &[u8]) -> mesh_data::NeighborInfo {
        let data = Data::decode(payload).expect("data");
        assert_eq!(data.portnum, PortNum::NEIGHBORINFO_APP);
        decode_neighbor_info(data.payload).expect("ni")
    }

    fn drain_before(n: &mut Node<NoopCipher, Slot, Seq>, until: Instant) {
        while let Some(wake) = n.next_wake() {
            if wake >= until {
                break;
            }
            if take_tx(n, wake).is_none() {
                break;
            }
        }
    }

    #[test]
    fn neighborinfo_tx_rx_echo_and_relay() {
        struct Case {
            name: &'static str,
            kind: &'static str,
            tx_enabled: bool,
            enabled: bool,
            seed: bool,
            dummy: bool,
            hop_limit: u8,
            interval: u32,
        }
        let cases = [
            Case {
                name: "lora_tx_after_start_delay",
                kind: "tx",
                tx_enabled: true,
                enabled: true,
                seed: true,
                dummy: false,
                hop_limit: 3,
                interval: 0,
            },
            Case {
                name: "tx_disabled_phone_echo",
                kind: "echo",
                tx_enabled: false,
                enabled: true,
                seed: true,
                dummy: false,
                hop_limit: 3,
                interval: 0,
            },
            Case {
                name: "module_disabled",
                kind: "none",
                tx_enabled: true,
                enabled: false,
                seed: true,
                dummy: false,
                hop_limit: 3,
                interval: 0,
            },
            Case {
                name: "rx_stores_interval",
                kind: "rx",
                tx_enabled: false,
                enabled: true,
                seed: false,
                dummy: false,
                hop_limit: 3,
                interval: 3_600,
            },
            Case {
                name: "dummy_skips_hear_info",
                kind: "dummy",
                tx_enabled: false,
                enabled: true,
                seed: false,
                dummy: true,
                hop_limit: 3,
                interval: 21_600,
            },
            Case {
                name: "relay_rewrites_last_sent_by",
                kind: "relay",
                tx_enabled: false,
                enabled: true,
                seed: false,
                dummy: false,
                hop_limit: 3,
                interval: 21_600,
            },
        ];
        for case in cases {
            let mut n = node();
            n.set_tx_enabled(case.tx_enabled);
            n.set_telemetry_config(
                Instant::ZERO,
                TelemetryConfig {
                    enabled: false,
                    device_update_interval_secs: 0,
                },
            );
            n.set_neighbor_info(
                Instant::ZERO,
                NeighborInfoConfig {
                    enabled: case.enabled,
                    update_interval_secs: 0,
                    transmit_over_lora: true,
                },
            );
            if case.seed {
                let frame = neighbor_frame(9, 1, 3, 3, None, Some(0));
                let _ = n.step(
                    Instant::from_millis(1),
                    Event::Received {
                        bytes: frame.as_bytes(),
                        signal: rx_signal(),
                    },
                );
                assert_eq!(n.neighbors().len(), 1, "seed {}", case.name);
            }
            match case.kind {
                "tx" => {
                    n.boot(Instant::ZERO);
                    let at = Instant::from_millis(NEIGHBORINFO_START_DELAY_MS);
                    drain_before(&mut n, at);
                    let tx = match n.step(at, Event::Tick) {
                        Some(Effect::Cad) => {
                            let wake = n.next_wake().unwrap_or(at);
                            match n.step(wake, Event::CadDone { busy: false }) {
                                Some(Effect::Transmit(frame)) => {
                                    let frame = *frame;
                                    let _ = n.step(
                                        wake,
                                        Event::TxReport(TxReport::lora_only(Leg::Sent)),
                                    );
                                    frame
                                }
                                other => panic!("{} cad: {other:?}", case.name),
                            }
                        }
                        Some(Effect::Transmit(frame)) => {
                            let frame = *frame;
                            let _ = n.step(at, Event::TxReport(TxReport::lora_only(Leg::Sent)));
                            frame
                        }
                        None => {
                            match n.step(at, Event::Tick) {
                                Some(Effect::Received(_)) => {}
                                other => panic!("{} echo: {other:?}", case.name),
                            }
                            let wake = n.next_wake().expect(case.name);
                            take_tx(&mut n, wake).expect(case.name)
                        }
                        other => panic!("{} tick: {other:?}", case.name),
                    };
                    let got = decode_ni(tx.payload());
                    let mut want = mesh_data::NeighborInfo {
                        node_id: 2,
                        last_sent_by_id: 2,
                        node_broadcast_interval_secs: NEIGHBOR_INTERVAL_SECS,
                        neighbors: Default::default(),
                    };
                    want.neighbors
                        .push(mesh_data::Neighbor {
                            node_id: 9,
                            snr_quarter_db: 20,
                            last_rx_time: 0,
                            node_broadcast_interval_secs: 0,
                        })
                        .expect("n");
                    assert_eq!(got, want, "{}", case.name);
                    assert_eq!(
                        tx.header().expect("h").to,
                        Destination::BROADCAST,
                        "{}",
                        case.name
                    );
                }
                "echo" => {
                    n.boot(Instant::ZERO);
                    drain_before(&mut n, Instant::from_millis(NEIGHBORINFO_START_DELAY_MS));
                    match n.step(
                        Instant::from_millis(NEIGHBORINFO_START_DELAY_MS),
                        Event::Tick,
                    ) {
                        Some(Effect::Received(rx)) => {
                            assert_eq!(rx.addressing, Addressing::Broadcast, "{}", case.name);
                            let got = decode_ni(rx.payload);
                            assert_eq!(got.node_id, 2, "{}", case.name);
                            assert_eq!(got.last_sent_by_id, 2, "{}", case.name);
                            assert_eq!(
                                rx.header.to,
                                Destination::BROADCAST_NO_LORA,
                                "{}",
                                case.name
                            );
                        }
                        other => panic!("{}: {other:?}", case.name),
                    }
                }
                "none" => {
                    n.boot(Instant::ZERO);
                    drain_before(&mut n, Instant::from_millis(NEIGHBORINFO_START_DELAY_MS));
                    assert!(
                        n.step(
                            Instant::from_millis(NEIGHBORINFO_START_DELAY_MS),
                            Event::Tick
                        )
                        .is_none(),
                        "{}",
                        case.name
                    );
                }
                "rx" => {
                    let peer = NodeNum::new(9).expect("p");
                    n.store_mut().record_mut(peer);
                    let frame = neighborinfo_frame(
                        9,
                        9,
                        case.interval,
                        3,
                        case.hop_limit,
                        case.dummy,
                        false,
                    );
                    let _ = n.step(
                        Instant::from_millis(5),
                        Event::Received {
                            bytes: frame.as_bytes(),
                            signal: rx_signal(),
                        },
                    );
                    assert_eq!(
                        n.neighbors().get(peer),
                        Some(NeighborEntry {
                            num: peer,
                            last_heard: Instant::from_millis(5),
                            snr: Snr::from_quarter_db(20),
                            interval_secs: case.interval,
                        }),
                        "{}",
                        case.name
                    );
                }
                "dummy" => {
                    let peer = NodeNum::new(9).expect("p");
                    n.store_mut().record_mut(peer);
                    let frame = neighborinfo_frame(
                        9,
                        9,
                        case.interval,
                        3,
                        case.hop_limit,
                        case.dummy,
                        false,
                    );
                    let _ = n.step(
                        Instant::from_millis(5),
                        Event::Received {
                            bytes: frame.as_bytes(),
                            signal: rx_signal(),
                        },
                    );
                    assert_eq!(
                        n.neighbors().get(peer),
                        Some(NeighborEntry {
                            num: peer,
                            last_heard: Instant::from_millis(5),
                            snr: Snr::from_quarter_db(20),
                            interval_secs: 0,
                        }),
                        "{}",
                        case.name
                    );
                }
                "relay" => {
                    let peer = NodeNum::new(9).expect("p");
                    n.store_mut().record_mut(peer);
                    let frame = neighborinfo_frame(
                        9,
                        9,
                        case.interval,
                        3,
                        case.hop_limit,
                        case.dummy,
                        false,
                    );
                    let _ = n.step(
                        Instant::ZERO,
                        Event::Received {
                            bytes: frame.as_bytes(),
                            signal: rx_signal(),
                        },
                    );
                    let wake = n.next_wake().expect(case.name);
                    let tx = take_tx(&mut n, wake).expect(case.name);
                    let got = decode_ni(tx.payload());
                    assert_eq!(got.last_sent_by_id, 2, "{}", case.name);
                    assert_eq!(got.node_id, 9, "{}", case.name);
                }
                other => panic!("kind {other}"),
            }
        }
    }
}
