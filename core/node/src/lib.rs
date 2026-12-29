// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sans-IO node. `step` is shared by the simulator, Linux host, and Embassy.
#![no_std]
#![forbid(unsafe_code)]

mod cipher;
mod store;

use mesh_data::{Data, PortNum};
use mesh_router::{CadAction, CadTx, DEFAULT_HISTORY, Router};

pub use cipher::{ChannelCipher, Cipher, KeySlot, NoopCipher, PAYLOAD_CAP, PayloadBuf, SealError};
pub use mesh_data::{DecodeError, EncodeError, MAX_PAYLOAD as DATA_MAX_PAYLOAD};
pub use mesh_router::{
    CAD_BACKOFF_MS, CAD_SCAN_ROUNDS, CAD_TX_ROUNDS, Instant, Leg, Modem, Priority, QueueFull,
    Receipt, Rng, Snr, TxClass, TxReport,
};
pub use mesh_wire::{
    ChannelHash, Destination, Frame, HEADER_LEN, Header, Hops, MAX_FRAME, MAX_PAYLOAD, NodeNum,
    PacketId, RelayByte, WireError,
};
pub use store::{NodeRecord, NodeStore, RamNodeStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub snr: Snr,
    pub rssi_dbm: i16,
}

impl Signal {
    pub const fn from_snr(snr: Snr) -> Self {
        Self { snr, rssi_dbm: 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery<'a> {
    pub header: Header,
    pub plaintext: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outgoing<'a> {
    pub dest: Destination,
    pub hop_limit: Hops,
    pub want_ack: bool,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    QueueFull,
    PayloadTooLong,
    Dest,
    Crypto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    Received { bytes: &'a [u8], signal: Signal },
    TxReport(TxReport),
    CadDone { busy: bool },
    CadFailed,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect<'a> {
    Transmit(&'a Frame),
    Cad,
    Deliver(Delivery<'a>),
}

pub struct Node<C, S, R, const HISTORY: usize = DEFAULT_HISTORY> {
    num: NodeNum,
    modem: Modem,
    router: Router<HISTORY>,
    cipher: C,
    store: S,
    rng: R,
    scratch: PayloadBuf,
    id_counter: u16,
    cad: CadTx,
}

impl<C: Cipher, S: NodeStore, R: Rng, const HISTORY: usize> Node<C, S, R, HISTORY> {
    pub fn new(num: NodeNum, modem: Modem, cipher: C, store: S, rng: R) -> Self {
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
            scratch: PayloadBuf::new(),
            id_counter: 0,
            cad: CadTx::new(),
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

    pub fn step(&mut self, now: Instant, event: Event<'_>) -> Option<Effect<'_>> {
        match event {
            Event::Received { bytes, signal } => self.on_received(now, bytes, signal),
            Event::Tick => self.flush_tx(now),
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
                self.router.transmit_complete(now, report.lora == Leg::Sent);
                self.cad.reset();
                self.flush_tx(now)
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
        if msg.dest.is_no_lora() {
            return Err(SendError::Dest);
        }
        if msg.payload.len() > mesh_data::MAX_PAYLOAD {
            return Err(SendError::PayloadTooLong);
        }
        let bitfield = if msg.want_ack { 2 } else { 0 };
        let data = Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: msg.payload,
            want_response: false,
            dest: 0,
            source: 0,
            request_id: 0,
            reply_id: 0,
            emoji: 0,
            bitfield: Some(bitfield),
        };
        let mut encoded = [0u8; PAYLOAD_CAP];
        let n = data
            .encode(&mut encoded)
            .map_err(|_| SendError::PayloadTooLong)?;
        let bytes = encoded.get(..n).ok_or(SendError::PayloadTooLong)?;
        self.scratch
            .fill_from_slice(bytes)
            .map_err(|_| SendError::PayloadTooLong)?;

        let id = self.next_packet_id();
        let want_ack = msg.want_ack && !msg.dest.is_broadcast();
        let mut header = Header {
            to: msg.dest,
            from: self.num,
            id: Some(id),
            hop_limit: msg.hop_limit,
            hop_start: msg.hop_limit,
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
        self.router
            .originate(now, frame, Priority::DEFAULT, &mut self.rng)
            .map_err(|_| SendError::QueueFull)?;
        Ok(id)
    }

    pub fn next_wake(&self) -> Option<Instant> {
        self.cad.next_wake().or_else(|| self.router.next_wake())
    }

    fn on_received(&mut self, now: Instant, bytes: &[u8], signal: Signal) -> Option<Effect<'_>> {
        let frame = Frame::parse(bytes).ok()?;
        let header = frame.header().ok()?;
        if header.from == self.num {
            return None;
        }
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
                self.router
                    .hear_opaque(now, &frame, signal.snr, &mut self.rng);
                None
            }
            Some(_) => {
                let data = Data::decode(self.scratch.as_slice()).ok()?;
                let class = tx_class_for(&data);
                let first = if header.id.is_some() {
                    self.router
                        .hear(now, &frame, signal.snr, class, &mut self.rng)
                        == Receipt::Heard
                } else {
                    true
                };
                if first && should_deliver(&header, &data, self.num) {
                    Some(Effect::Deliver(Delivery {
                        header,
                        plaintext: self.scratch.as_slice(),
                    }))
                } else {
                    None
                }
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
        _ => TxClass::once(Priority::DEFAULT),
    }
}

fn should_deliver(header: &Header, data: &Data<'_>, us: NodeNum) -> bool {
    let for_us = header.to.is_broadcast() || header.to.as_u32() == us.get();
    let recent = header.hop_start.as_u8() > 0 || data.bitfield.is_some();
    for_us && recent
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn tick_clear_cad<'a, C, S, R, const H: usize>(
        n: &'a mut Node<C, S, R, H>,
        now: Instant,
    ) -> Option<Effect<'a>>
    where
        C: Cipher,
        S: NodeStore,
        R: Rng,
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
        let oversize = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: &big,
        };
        assert_eq!(n.send(now, &oversize), Err(SendError::PayloadTooLong));
        let no_lora = Outgoing {
            dest: Destination::BROADCAST_NO_LORA,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"hi",
        };
        assert_eq!(n.send(now, &no_lora), Err(SendError::Dest));
    }

    #[test]
    fn send_mixes_ten_bit_counter_with_rng() {
        let mut n = node();
        let now = Instant::from_millis(0);
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"hi",
        };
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
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"",
        };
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
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"hello",
        };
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
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"hi",
        };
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
            Some(Effect::Deliver(d)) => {
                let data = Data::decode(d.plaintext).expect("data");
                assert_eq!(data.portnum, PortNum::TEXT_MESSAGE_APP);
                assert_eq!(data.payload, b"hi");
                assert_eq!(data.bitfield, Some(0));
            }
            other => panic!("expected deliver, got {other:?}"),
        }
    }

    #[test]
    fn tx_report_busy_requeues_failed_and_inhibited_do_not() {
        let msg = Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: Hops::DEFAULT,
            want_ack: false,
            payload: b"tx",
        };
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
}
