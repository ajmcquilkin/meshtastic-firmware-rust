// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sans-IO node. `step` is shared by the simulator, Linux host, and Embassy.
#![no_std]
#![forbid(unsafe_code)]

mod cipher;
mod store;

use mesh_data::{Addressing, Data, HeardIds, HeardSlot, PortNum, RxMeta};
use mesh_router::{DEFAULT_HISTORY, Router};

pub use cipher::{ChannelCipher, Cipher, KeySlot, NoopCipher, PAYLOAD_CAP, PayloadBuf, SealError};
pub use mesh_data::{DecodeError, EncodeError, MAX_PAYLOAD as DATA_MAX_PAYLOAD};
pub use mesh_router::{Instant, Modem, Priority, QueueFull, Receipt, Rng, Snr, TxClass};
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
pub struct ClassifiedRx<'a> {
    pub addressing: Addressing,
    pub meta: RxMeta,
    pub header: Header,
    pub payload: &'a [u8],
    pub decrypted: bool,
}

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
    TransmitDone,
    ChannelBusy,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect<'a> {
    Transmit(&'a Frame),
    Received(ClassifiedRx<'a>),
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
            Event::TransmitDone => {
                self.router.transmit_done(now, &mut self.rng);
                self.flush_tx(now)
            }
            Event::ChannelBusy => {
                self.router.channel_busy(now, &mut self.rng);
                None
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
        self.router.next_wake()
    }

    fn on_received(&mut self, now: Instant, bytes: &[u8], signal: Signal) -> Option<Effect<'_>> {
        let frame = Frame::parse(bytes).ok()?;
        let header = frame.header().ok()?;
        if header.from == self.num {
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
            Some(_) => {
                let data = Data::decode(self.scratch.as_slice()).ok()?;
                let class = tx_class_for(&data);
                let duplicate = if header.id.is_some() {
                    self.router
                        .hear(now, &frame, signal.snr, class, &mut self.rng)
                        == Receipt::Duplicate
                } else {
                    false
                };
                let addressing = if header.to.as_u32() == self.num.get() {
                    Addressing::ToUs
                } else if header.to.is_broadcast() {
                    Addressing::Broadcast
                } else {
                    Addressing::Overheard
                };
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
        let frame = self.router.transmit_due(now)?;
        Some(Effect::Transmit(frame))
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
            Event::Received { .. } | Event::TransmitDone | Event::ChannelBusy | Event::Tick => {}
        }
        let _ = Effect::Transmit;
        let _ = SendError::QueueFull;
    }

    #[test]
    fn truncated_and_empty_rx_are_dropped() {
        let mut n = node();
        let now = Instant::from_millis(0);
        assert!(n.step(now, Event::Tick).is_none());
        assert!(n.step(now, Event::TransmitDone).is_none());
        assert!(n.step(now, Event::ChannelBusy).is_none());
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
        match n.step(wake, Event::Tick) {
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
        let n = match a.step(wake, Event::Tick) {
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
            Some(Effect::Received(rx)) => assert!(rx.meta.duplicate),
            other => panic!("{other:?}"),
        }
    }
}
