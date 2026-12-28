//! Deterministic discrete-event multi-node virtual RF simulator.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use mesh_node::{ChannelCipher, Delivery, Effect, Event, Node, Outgoing, RamNodeStore, Signal};
use mesh_router::{Modem, Rng};

pub use mesh_data::{Data, PortNum};
pub use mesh_node::{Instant, MAX_FRAME, MAX_PAYLOAD, SendError, Snr};
pub use mesh_wire::{Destination, Frame, Header, Hops, NodeNum, PacketId, RelayByte};

const STORE: usize = 16;
const EVENT_CAP: u64 = 50_000;

pub struct XorShift32(u32);

impl XorShift32 {
    pub fn new(seed: u32) -> Self {
        Self(seed | 1)
    }
}

impl Rng for XorShift32 {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub peer: usize,
    pub snr: Snr,
    pub loss_percent: u8,
    pub delay_ms: u64,
}

#[derive(Clone, Debug)]
pub struct LoggedDelivery {
    pub node: NodeNum,
    pub header: Header,
    pub plaintext: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct LoggedTx {
    pub sender: NodeNum,
    pub header: Header,
}

struct HeapEvent {
    at: Instant,
    seq: u64,
    kind: Kind,
}

impl PartialEq for HeapEvent {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.seq == other.seq
    }
}

impl Eq for HeapEvent {}

impl PartialOrd for HeapEvent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapEvent {
    fn cmp(&self, other: &Self) -> Ordering {
        other.at.cmp(&self.at).then(other.seq.cmp(&self.seq))
    }
}

enum Kind {
    Wake(usize),
    TxDone {
        sender: usize,
        bytes: Vec<u8>,
    },
    Rx {
        node: usize,
        bytes: Vec<u8>,
        snr: Snr,
    },
}

type SimNode = Node<ChannelCipher, RamNodeStore<STORE>, XorShift32>;

pub struct Sim {
    nodes: Vec<SimNode>,
    links: Vec<Vec<Link>>,
    heap: BinaryHeap<HeapEvent>,
    seq: u64,
    loss_rng: XorShift32,
    pub deliveries: Vec<LoggedDelivery>,
    pub txs: Vec<LoggedTx>,
    events: u64,
}

impl Sim {
    pub fn new(seed: u32) -> Self {
        Self {
            nodes: Vec::new(),
            links: Vec::new(),
            heap: BinaryHeap::new(),
            seq: 0,
            loss_rng: XorShift32::new(seed ^ 0xA5A5_A5A5),
            deliveries: Vec::new(),
            txs: Vec::new(),
            events: 0,
        }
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
            RamNodeStore::new(),
            XorShift32::new(seed),
        );
        let idx = self.nodes.len();
        self.nodes.push(node);
        self.links.push(Vec::new());
        Ok(idx)
    }

    pub fn link(&mut self, a: usize, b: usize, snr: Snr, loss_percent: u8, delay_ms: u64) {
        if a == b {
            return;
        }
        if let Some(list) = self.links.get_mut(a) {
            list.push(Link {
                peer: b,
                snr,
                loss_percent,
                delay_ms,
            });
        }
        if let Some(list) = self.links.get_mut(b) {
            list.push(Link {
                peer: a,
                snr,
                loss_percent,
                delay_ms,
            });
        }
    }

    pub fn node(&self, i: usize) -> Option<&SimNode> {
        self.nodes.get(i)
    }

    pub fn send_text(
        &mut self,
        i: usize,
        now: Instant,
        dest: Destination,
        hop_limit: Hops,
        text: &[u8],
    ) -> Result<PacketId, SendError> {
        let node = self.nodes.get_mut(i).ok_or(SendError::Dest)?;
        let id = node.send(
            now,
            &Outgoing {
                dest,
                hop_limit,
                want_ack: false,
                payload: text,
            },
        )?;
        self.schedule_wake(i, now);
        Ok(id)
    }

    pub fn inject_rx(&mut self, i: usize, now: Instant, bytes: &[u8], snr: Snr) {
        self.apply(
            i,
            now,
            Event::Received {
                bytes,
                signal: Signal { snr },
            },
        );
    }

    pub fn run_until(&mut self, until: Instant) {
        while let Some(ev) = self.heap.pop() {
            if ev.at > until {
                self.heap.push(ev);
                break;
            }
            self.events = self.events.saturating_add(1);
            if self.events > EVENT_CAP {
                break;
            }
            match ev.kind {
                Kind::Wake(i) => self.apply(i, ev.at, Event::Tick),
                Kind::TxDone { sender, bytes } => {
                    self.apply(sender, ev.at, Event::TransmitDone);
                    self.spread(sender, ev.at, &bytes);
                }
                Kind::Rx { node, bytes, snr } => self.apply(
                    node,
                    ev.at,
                    Event::Received {
                        bytes: &bytes,
                        signal: Signal { snr },
                    },
                ),
            }
        }
    }

    pub fn tx_count(&self) -> usize {
        self.txs.len()
    }

    pub fn deliveries_for(&self, num: NodeNum) -> impl Iterator<Item = &LoggedDelivery> {
        self.deliveries.iter().filter(move |d| d.node == num)
    }

    fn spread(&mut self, sender: usize, now: Instant, bytes: &[u8]) {
        let Some(links) = self.links.get(sender).cloned() else {
            return;
        };
        for link in links {
            if link.loss_percent > 0
                && self.loss_rng.next_u32() % 100 < u32::from(link.loss_percent)
            {
                continue;
            }
            let at = now.saturating_add_millis(link.delay_ms);
            if link.delay_ms == 0 {
                self.apply(
                    link.peer,
                    at,
                    Event::Received {
                        bytes,
                        signal: Signal { snr: link.snr },
                    },
                );
            } else {
                self.push(
                    at,
                    Kind::Rx {
                        node: link.peer,
                        bytes: bytes.to_vec(),
                        snr: link.snr,
                    },
                );
            }
        }
    }

    fn apply(&mut self, i: usize, now: Instant, event: Event<'_>) {
        let Some(node) = self.nodes.get_mut(i) else {
            return;
        };
        let sender = node.num();
        let modem = node.modem();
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
            None,
        }
        let pending = match node.step(now, event) {
            Some(Effect::Transmit(frame)) => Pending::Tx {
                bytes: frame.as_bytes().to_vec(),
                air: modem.airtime_ms(frame.len()),
                header: frame.header().ok(),
                sender,
            },
            Some(Effect::Deliver(Delivery { header, plaintext })) => Pending::Deliver {
                header,
                plaintext: plaintext.to_vec(),
                node: sender,
            },
            None => Pending::None,
        };
        match pending {
            Pending::Tx {
                bytes,
                air,
                header,
                sender,
            } => {
                if let Some(header) = header {
                    self.txs.push(LoggedTx { sender, header });
                }
                let done_at = now.saturating_add_millis(u64::from(air));
                self.push(done_at, Kind::TxDone { sender: i, bytes });
            }
            Pending::Deliver {
                header,
                plaintext,
                node,
            } => {
                self.deliveries.push(LoggedDelivery {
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
        if let Some(w) = node.next_wake()
            && w >= now
        {
            self.push(w, Kind::Wake(i));
        }
    }

    fn push(&mut self, at: Instant, kind: Kind) {
        self.seq = self.seq.saturating_add(1);
        self.heap.push(HeapEvent {
            at,
            seq: self.seq,
            kind,
        });
    }
}

pub fn decode_text(plaintext: &[u8]) -> Option<&[u8]> {
    let data = Data::decode(plaintext).ok()?;
    if data.portnum != PortNum::TEXT_MESSAGE_APP {
        return None;
    }
    Some(data.payload)
}

pub fn relay_byte(num: NodeNum) -> RelayByte {
    num.relay_byte()
}

pub fn parse_frame(bytes: &[u8]) -> Option<Frame> {
    Frame::parse(bytes).ok()
}
