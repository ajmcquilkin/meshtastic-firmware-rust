// SPDX-License-Identifier: MIT OR Apache-2.0

//! One `Radio` over LoRa + UDP. Router history is the echo/dedup gate.

use core::future::Future;
use core::pin::pin;
use core::task::Poll;

use mesh_node::{Event, Leg, TxReport};
use mesh_wire::Frame;

use crate::Radio;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuxError<L, U> {
    Lora(L),
    Udp(U),
    Both { lora: L, udp: U },
}

pub struct MuxRadio<L, U> {
    pub lora: L,
    pub udp: U,
    frame: [u8; mesh_wire::MAX_FRAME],
    frame_len: usize,
    signal: mesh_node::Signal,
}

impl<L, U> MuxRadio<L, U> {
    pub fn new(lora: L, udp: U) -> Self {
        Self {
            lora,
            udp,
            frame: [0; mesh_wire::MAX_FRAME],
            frame_len: 0,
            signal: mesh_node::Signal::from_snr(mesh_router::Snr::from_db(0)),
        }
    }

    fn store(&mut self, bytes: &[u8], signal: mesh_node::Signal) -> bool {
        let Some(dst) = self.frame.get_mut(..bytes.len()) else {
            return false;
        };
        dst.copy_from_slice(bytes);
        self.frame_len = bytes.len();
        self.signal = signal;
        true
    }
}

enum Either<A, B> {
    First(A),
    Second(B),
}

async fn select2<FA, FB>(a: FA, b: FB) -> Either<FA::Output, FB::Output>
where
    FA: Future,
    FB: Future,
{
    let mut a = pin!(a);
    let mut b = pin!(b);
    core::future::poll_fn(|cx| {
        if let Poll::Ready(v) = a.as_mut().poll(cx) {
            return Poll::Ready(Either::First(v));
        }
        if let Poll::Ready(v) = b.as_mut().poll(cx) {
            return Poll::Ready(Either::Second(v));
        }
        Poll::Pending
    })
    .await
}

impl<L: Radio, U: Radio> Radio for MuxRadio<L, U> {
    type Error = MuxError<L::Error, U::Error>;

    async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
        let lora = match self.lora.start_transmit(frame).await {
            Ok(r) => r.lora,
            Err(_) => Leg::Failed,
        };
        let udp = match self.udp.start_transmit(frame).await {
            Ok(r) => r.udp,
            Err(_) => Leg::Failed,
        };
        Ok(TxReport { lora, udp })
    }

    async fn detect_cad(&mut self) -> Result<bool, Self::Error> {
        match self.lora.detect_cad().await {
            Ok(busy) => Ok(busy),
            Err(e) => Err(MuxError::Lora(e)),
        }
    }

    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
        loop {
            let mut tmp = [0u8; mesh_wire::MAX_FRAME];
            let (n, signal) = match select2(self.lora.next_event(), self.udp.next_event()).await {
                Either::First(Err(e)) => return Err(MuxError::Lora(e)),
                Either::Second(Err(e)) => return Err(MuxError::Udp(e)),
                Either::First(Ok(Event::Received { bytes, signal }))
                | Either::Second(Ok(Event::Received { bytes, signal })) => {
                    let n = bytes.len();
                    let Some(dst) = tmp.get_mut(..n) else {
                        continue;
                    };
                    dst.copy_from_slice(bytes);
                    (n, signal)
                }
                Either::First(Ok(_)) | Either::Second(Ok(_)) => continue,
            };
            if self.store(tmp.get(..n).unwrap_or(&[]), signal) {
                break;
            }
        }
        let bytes = self.frame.get(..self.frame_len).unwrap_or(&[]);
        Ok(Event::Received {
            bytes,
            signal: self.signal,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::contract::assert_radio_cancel_safety;
    use mesh_node::{
        Effect, Event, Header, Instant, Leg, Modem, Node, NodeNum, NoopCipher, RamNodeStore,
        Receipt, Rng, Signal, Snr, TxClass, TxReport,
    };
    use mesh_wire::{ChannelHash, Destination, Frame, Hops, PacketId};
    use std::collections::VecDeque;
    use std::future::pending;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake};
    use std::thread;
    use std::vec::Vec;

    struct ThreadWaker(thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Arc::new(ThreadWaker(thread::current())).into();
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(future);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(v) => return v,
                Poll::Pending => thread::park(),
            }
        }
    }

    struct Seq(u32);
    impl Rng for Seq {
        fn next_u32(&mut self) -> u32 {
            let v = self.0;
            self.0 = self.0.wrapping_add(1);
            v
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Fail;

    struct RxFake {
        cad_busy: bool,
        tx_inhibit: bool,
        udp: bool,
        sent: Vec<Frame>,
        queue: VecDeque<(Vec<u8>, Signal)>,
        cur: [u8; mesh_wire::MAX_FRAME],
        cur_len: usize,
        cur_sig: Signal,
        done: bool,
    }

    impl RxFake {
        fn new() -> Self {
            Self {
                cad_busy: false,
                tx_inhibit: false,
                udp: false,
                sent: Vec::new(),
                queue: VecDeque::new(),
                cur: [0; mesh_wire::MAX_FRAME],
                cur_len: 0,
                cur_sig: Signal::from_snr(Snr::from_db(0)),
                done: false,
            }
        }

        fn udp() -> Self {
            let mut s = Self::new();
            s.udp = true;
            s
        }

        fn report(&self, leg: Leg) -> TxReport {
            if self.udp {
                TxReport::udp_only(leg)
            } else {
                TxReport::lora_only(leg)
            }
        }

        fn push_rx(&mut self, bytes: &[u8], signal: Signal) {
            self.queue.push_back((bytes.to_vec(), signal));
        }
    }

    impl Radio for RxFake {
        type Error = Fail;

        async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
            if self.tx_inhibit {
                return Ok(self.report(Leg::Inhibited));
            }
            if self.cad_busy {
                return Ok(self.report(Leg::Busy));
            }
            self.sent.push(*frame);
            Ok(self.report(Leg::Sent))
        }

        async fn detect_cad(&mut self) -> Result<bool, Self::Error> {
            Ok(self.cad_busy)
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.done {
                pending().await
            }
            let Some((bytes, signal)) = self.queue.pop_front() else {
                self.done = true;
                pending().await
            };
            let n = core::cmp::min(bytes.len(), self.cur.len());
            if let (Some(dst), Some(src)) = (self.cur.get_mut(..n), bytes.get(..n)) {
                dst.copy_from_slice(src);
                self.cur_len = n;
                self.cur_sig = signal;
            }
            let out = self.cur.get(..self.cur_len).unwrap_or(&[]);
            Ok(Event::Received {
                bytes: out,
                signal: self.cur_sig,
            })
        }
    }

    fn sample_frame(from: u32, id: u32) -> Frame {
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(from).expect("node"),
            id: PacketId::new(id),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        Frame::new(&header, b"x").expect("frame")
    }

    #[test]
    fn fanout_sends_on_both_interfaces() {
        let lora = RxFake::new();
        let udp = RxFake::udp();
        let mut mux = MuxRadio::new(lora, udp);
        let frame = sample_frame(2, 1);
        let report = block_on(async { mux.start_transmit(&frame).await.expect("tx") });
        assert_eq!(report.lora, Leg::Sent);
        assert_eq!(report.udp, Leg::Sent);
        assert_eq!(mux.lora.sent.len(), 1);
        assert_eq!(mux.udp.sent.len(), 1);
        assert_eq!(mux.lora.sent.first(), Some(&frame));
        assert_eq!(mux.udp.sent.first(), Some(&frame));
    }

    #[test]
    fn tx_inhibit_skips_lora_but_udp_sends() {
        let mut lora = RxFake::new();
        lora.tx_inhibit = true;
        let udp = RxFake::udp();
        let mut mux = MuxRadio::new(lora, udp);
        let frame = sample_frame(2, 2);
        let report = block_on(async { mux.start_transmit(&frame).await.expect("tx") });
        assert_eq!(report.lora, Leg::Inhibited);
        assert_eq!(report.udp, Leg::Sent);
        assert_eq!(report.merge(), Leg::Sent);
        assert!(mux.lora.sent.is_empty());
        assert_eq!(mux.udp.sent.len(), 1);
    }

    #[test]
    fn per_leg_report_keeps_lora_busy_when_udp_sends() {
        let mut lora = RxFake::new();
        lora.cad_busy = true;
        let udp = RxFake::udp();
        let mut mux = MuxRadio::new(lora, udp);
        let frame = sample_frame(2, 3);
        let report = block_on(async { mux.start_transmit(&frame).await.expect("report") });
        assert_eq!(report.lora, Leg::Busy);
        assert_eq!(report.udp, Leg::Sent);
        assert_eq!(report.merge(), Leg::Busy);
        assert!(mux.lora.sent.is_empty());
        assert_eq!(mux.udp.sent.len(), 1);
    }

    #[test]
    fn inhibited_tx_is_not_sent() {
        let mut lora = RxFake::new();
        lora.tx_inhibit = true;
        let mut udp = RxFake::udp();
        udp.tx_inhibit = true;
        let mut mux = MuxRadio::new(lora, udp);
        let frame = sample_frame(2, 4);
        let report = block_on(async { mux.start_transmit(&frame).await.expect("report") });
        assert_eq!(report.lora, Leg::Inhibited);
        assert_eq!(report.udp, Leg::Inhibited);
        assert_ne!(report.merge(), Leg::Sent);
        assert!(mux.lora.sent.is_empty());
        assert!(mux.udp.sent.is_empty());
    }

    #[test]
    fn rssi_snr_from_lora_rx_is_preserved() {
        let mut lora = RxFake::new();
        let sig = Signal {
            snr: Snr::from_quarter_db(12),
            rssi_dbm: -87,
        };
        let frame = sample_frame(9, 7);
        lora.push_rx(frame.as_bytes(), sig);
        let udp = RxFake::udp();
        let mut mux = MuxRadio::new(lora, udp);
        let ev = block_on(async { mux.next_event().await.expect("rx") });
        match ev {
            Event::Received { bytes, signal } => {
                assert_eq!(bytes, frame.as_bytes());
                assert_eq!(signal.rssi_dbm, -87);
                assert_eq!(signal.snr.quarter_db(), 12);
            }
            other => panic!("expected rx, got {other:?}"),
        }
    }

    #[test]
    fn router_dedups_same_frame_from_both_radios() {
        let num = NodeNum::new(1).expect("n");
        let mut node: Node<NoopCipher, RamNodeStore<16>, Seq> = Node::new(
            num,
            Modem::LONG_FAST,
            NoopCipher,
            RamNodeStore::new(),
            Seq(1),
        );
        let frame = sample_frame(2, 11);
        let bytes = frame.as_bytes();
        let lora_sig = Signal {
            snr: Snr::from_db(-8),
            rssi_dbm: -110,
        };
        let udp_sig = Signal::from_snr(Snr::from_db(0));
        let first = node.step(
            Instant::ZERO,
            Event::Received {
                bytes,
                signal: lora_sig,
            },
        );
        match first {
            Some(Effect::Received(ref rx)) if !rx.meta.duplicate => {}
            other => panic!("first copy: {other:?}"),
        }
        let second = node.step(
            Instant::from_millis(1),
            Event::Received {
                bytes,
                signal: udp_sig,
            },
        );
        match second {
            Some(Effect::Received(rx)) if rx.meta.duplicate => {}
            other => panic!("second copy: {other:?}"),
        }
        let mut rng = Seq(1);
        let mut router: mesh_router::Router = mesh_router::Router::new(num, Modem::LONG_FAST);
        assert_eq!(
            router.hear(
                Instant::ZERO,
                &frame,
                lora_sig.snr,
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(
            router.hear(
                Instant::from_millis(1),
                &frame,
                udp_sig.snr,
                TxClass::text(),
                &mut rng
            ),
            Receipt::Duplicate
        );
    }

    #[test]
    fn mux_radio_matches_cancel_safety_contract() {
        let mut lora = RxFake::new();
        lora.push_rx(&[0u8; 16], Signal::from_snr(Snr::from_db(0)));
        let udp = RxFake::udp();
        let mut mux = MuxRadio::new(lora, udp);
        block_on(async {
            assert_radio_cancel_safety(&mut mux).await.expect("cancel");
        });
    }
}
