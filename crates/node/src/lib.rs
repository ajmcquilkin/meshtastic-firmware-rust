//! Sans-IO node. `step` is shared by the simulator, Linux host, and Embassy.
#![no_std]
#![forbid(unsafe_code)]

mod cipher;
mod store;

use mesh_router::{DEFAULT_HISTORY, Router};

pub use cipher::{Cipher, KeySlot, NoopCipher, PAYLOAD_CAP, PayloadBuf, SealError};
pub use mesh_router::{Instant, Modem, Priority, QueueFull, Receipt, Rng, Snr, TxClass};
pub use mesh_wire::{
    ChannelHash, Destination, Frame, HEADER_LEN, Header, Hops, MAX_FRAME, MAX_PAYLOAD, NodeNum,
    PacketId, RelayByte, WireError,
};
pub use store::{NodeRecord, NodeStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub snr: Snr,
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
            router: Router::new(),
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

    pub fn step(&mut self, _now: Instant, _event: Event<'_>) -> Option<Effect<'_>> {
        self.scratch.clear();
        None
    }

    pub fn send(&mut self, _now: Instant, msg: &Outgoing<'_>) -> Result<PacketId, SendError> {
        if msg.dest.is_no_lora() {
            return Err(SendError::Dest);
        }
        if msg.payload.len() > mesh_wire::MAX_PAYLOAD {
            return Err(SendError::PayloadTooLong);
        }
        Ok(self.next_packet_id())
    }

    pub fn next_wake(&self) -> Option<Instant> {
        self.router.next_wake()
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
            signal: Signal {
                snr: Snr::from_db(0),
            },
        };
        match ev {
            Event::Received { .. } | Event::TransmitDone | Event::ChannelBusy | Event::Tick => {}
        }
        let _ = Effect::Transmit;
        let _ = SendError::QueueFull;
    }

    #[test]
    fn step_is_noop_until_routing_lands() {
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
                    signal: Signal {
                        snr: Snr::from_db(1),
                    },
                }
            )
            .is_none()
        );
        assert!(n.next_wake().is_none());
    }

    #[test]
    fn send_rejects_no_lora_and_oversize() {
        let mut n = node();
        let now = Instant::from_millis(1);
        let big = [0u8; mesh_wire::MAX_PAYLOAD + 1];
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
}
