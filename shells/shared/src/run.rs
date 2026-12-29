// SPDX-License-Identifier: MIT OR Apache-2.0
use core::future::{Future, pending, poll_fn};
use core::pin::pin;
use core::task::Poll;

use mesh_node::{Battery, Cipher, Effect, Event, Leg, Node, NodeStore, Rng, TxReport};
use mesh_wire::Frame;

use crate::{ClientInterface, Clock, Radio};

const TX_BURST: usize = 16;

struct Pending {
    tx: Option<Frame>,
    cad: bool,
}

impl Pending {
    const NONE: Self = Self {
        tx: None,
        cad: false,
    };

    fn is_some(&self) -> bool {
        self.cad || self.tx.is_some()
    }
}

enum Either3<A, B, C> {
    First(A),
    Second(B),
    Third(C),
}

async fn select3<FA, FB, FC>(a: FA, b: FB, c: FC) -> Either3<FA::Output, FB::Output, FC::Output>
where
    FA: Future,
    FB: Future,
    FC: Future,
{
    let mut a = pin!(a);
    let mut b = pin!(b);
    let mut c = pin!(c);
    poll_fn(|cx| {
        if let Poll::Ready(v) = a.as_mut().poll(cx) {
            return Poll::Ready(Either3::First(v));
        }
        if let Poll::Ready(v) = b.as_mut().poll(cx) {
            return Poll::Ready(Either3::Second(v));
        }
        if let Poll::Ready(v) = c.as_mut().poll(cx) {
            return Poll::Ready(Either3::Third(v));
        }
        Poll::Pending
    })
    .await
}

async fn sleep_wake<Clk: Clock>(clock: &Clk, wake: Option<mesh_node::Instant>) {
    match wake {
        Some(at) => clock.sleep_until(at).await,
        None => pending().await,
    }
}

fn take_tx(effect: Option<Effect<'_>>, client: &mut impl ClientInterface) -> Pending {
    match effect {
        Some(Effect::Transmit(frame)) => Pending {
            tx: Some(*frame),
            cad: false,
        },
        Some(Effect::Cad) => Pending {
            tx: None,
            cad: true,
        },
        Some(Effect::Received(rx)) => {
            client.hear(rx);
            if let Some(delivery) = rx.stock_delivery() {
                client.deliver(delivery);
            }
            Pending::NONE
        }
        None => Pending::NONE,
    }
}

/// TX at most `burst` frames. Returns leftover so a dequeued frame is never dropped.
#[cfg(test)]
async fn drain_pending<Rad: Radio>(
    radio: &mut Rad,
    mut pending_tx: Option<Frame>,
    burst: usize,
    mut on_done: impl FnMut() -> Option<Frame>,
    mut on_busy: impl FnMut(),
) -> Option<Frame> {
    for _ in 0..burst {
        let frame = pending_tx?;
        match radio.start_transmit(&frame).await {
            Ok(report) if report.merge() == Leg::Sent => pending_tx = on_done(),
            Ok(_) | Err(_) => {
                on_busy();
                return None;
            }
        }
    }
    pending_tx
}

async fn drain_tx<C, S, R, B, Rad, Clk, Cli, const HISTORY: usize>(
    node: &mut Node<C, S, R, B, HISTORY>,
    radio: &mut Rad,
    clock: &Clk,
    client: &mut Cli,
    mut pending: Pending,
) -> Pending
where
    C: Cipher,
    S: NodeStore,
    R: Rng,
    B: Battery,
    Rad: Radio,
    Clk: Clock,
    Cli: ClientInterface,
{
    for _ in 0..TX_BURST {
        if pending.cad {
            let event = match radio.detect_cad().await {
                Ok(busy) => Event::CadDone { busy },
                Err(_) => Event::CadFailed,
            };
            pending = take_tx(node.step(clock.now(), event), client);
            continue;
        }
        let Some(frame) = pending.tx else {
            return Pending::NONE;
        };
        pending = take_tx(
            node.step(
                clock.now(),
                Event::TxReport(match radio.start_transmit(&frame).await {
                    Ok(report) => report,
                    Err(_) => TxReport {
                        lora: Leg::Failed,
                        udp: Leg::Failed,
                    },
                }),
            ),
            client,
        );
    }
    pending
}

/// Select among radio RX, client request, and `next_wake`. No protocol logic.
pub async fn run<C, S, R, B, Rad, Clk, Cli, const HISTORY: usize>(
    node: &mut Node<C, S, R, B, HISTORY>,
    radio: &mut Rad,
    clock: &Clk,
    client: &mut Cli,
) -> Result<(), Rad::Error>
where
    C: Cipher,
    S: NodeStore,
    R: Rng,
    B: Battery,
    Rad: Radio,
    Clk: Clock,
    Cli: ClientInterface,
{
    node.boot(clock.now());
    let mut leftover = Pending::NONE;
    loop {
        if let Some(settings) = client.node_config() {
            node.set_max_hop_limit(settings.max_hop_limit);
            node.set_owner(settings.owner);
            node.set_tx_enabled(settings.tx_enabled);
            node.set_neighbor_info(clock.now(), settings.neighbor_info);
            node.set_telemetry_config(clock.now(), settings.telemetry);
            node.set_position(settings.position);
        }
        leftover = drain_tx(node, radio, clock, client, leftover).await;
        if leftover.is_some() {
            continue;
        }
        match select3(
            radio.next_event(),
            client.next_request(),
            sleep_wake(clock, node.next_wake()),
        )
        .await
        {
            Either3::First(Err(err)) => return Err(err),
            Either3::First(Ok(event)) => {
                leftover = take_tx(node.step(clock.now(), event), client);
            }
            Either3::Second(outgoing) => {
                let result = node.send(clock.now(), &outgoing);
                client.on_request_result(result);
            }
            Either3::Third(()) => {
                leftover = take_tx(node.step(clock.now(), Event::Tick), client);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::contract::{assert_clock_contract, assert_radio_cancel_safety};
    use crate::{ClientInterface, Clock, Radio};
    use core::cell::Cell;
    use core::future::pending;
    use mesh_node::{
        Delivery, Instant, Leg, Modem, Node, NodeNum, NoopCipher, Outgoing, PacketId, RamNodeStore,
        SendError, Signal, Snr, TxReport,
    };
    use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops};
    use std::future::Future;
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

    struct JumpClock {
        now: Cell<u64>,
    }

    impl Clock for JumpClock {
        fn now(&self) -> Instant {
            Instant::from_millis(self.now.get())
        }

        async fn sleep_until(&self, at: Instant) {
            let ms = at.as_millis();
            if ms > self.now.get() {
                self.now.set(ms);
            }
        }
    }

    struct TestRadio {
        sent: Vec<Frame>,
        stop_after: usize,
    }

    impl Radio for TestRadio {
        type Error = ();

        async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error> {
            self.sent.push(*frame);
            Ok(TxReport::lora_only(Leg::Sent))
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.sent.len() >= self.stop_after {
                return Err(());
            }
            pending().await
        }
    }

    struct TestClient {
        payload: &'static [u8],
        used: bool,
        result: Option<Result<PacketId, SendError>>,
        got: bool,
    }

    impl ClientInterface for TestClient {
        async fn next_request(&mut self) -> Outgoing<'_> {
            if !self.used {
                self.used = true;
                return Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, self.payload);
            }
            pending().await
        }

        fn on_request_result(&mut self, result: Result<PacketId, SendError>) {
            self.result = Some(result);
        }

        fn deliver(&mut self, _delivery: Delivery<'_>) {
            self.got = true;
        }
    }

    struct RxRadio {
        bytes: [u8; mesh_wire::MAX_FRAME],
        len: usize,
        done: bool,
        cancelled: Cell<bool>,
        polled: Cell<u32>,
    }

    impl Radio for RxRadio {
        type Error = ();

        async fn start_transmit(&mut self, _frame: &Frame) -> Result<TxReport, Self::Error> {
            Ok(TxReport::lora_only(Leg::Sent))
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            self.polled.set(self.polled.get().saturating_add(1));
            if self.done {
                return Err(());
            }
            struct CancelFlag<'a>(&'a Cell<bool>);
            impl Drop for CancelFlag<'_> {
                fn drop(&mut self) {
                    self.0.set(true);
                }
            }
            let _cancel = CancelFlag(&self.cancelled);
            self.done = true;
            let bytes = self.bytes.get(..self.len).unwrap_or(&[]);
            Ok(Event::Received {
                bytes,
                signal: Signal::from_snr(Snr::from_db(0)),
            })
        }
    }

    struct HangClient;

    impl ClientInterface for HangClient {
        async fn next_request(&mut self) -> Outgoing<'_> {
            pending().await
        }

        fn on_request_result(&mut self, _result: Result<PacketId, SendError>) {}

        fn deliver(&mut self, _delivery: Delivery<'_>) {}
    }

    struct ReadyTimerAndRx {
        bytes: [u8; mesh_wire::MAX_FRAME],
        len: usize,
        served: bool,
        tx: u32,
    }

    impl Radio for ReadyTimerAndRx {
        type Error = ();

        async fn start_transmit(&mut self, _frame: &Frame) -> Result<TxReport, Self::Error> {
            self.tx = self.tx.saturating_add(1);
            Ok(TxReport::lora_only(Leg::Sent))
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.served {
                return Err(());
            }
            self.served = true;
            let bytes = self.bytes.get(..self.len).unwrap_or(&[]);
            Ok(Event::Received {
                bytes,
                signal: Signal::from_snr(Snr::from_db(0)),
            })
        }
    }

    fn sample_node(num: u32) -> Node<NoopCipher, RamNodeStore<16>, Seq> {
        let num = NodeNum::new(num).expect("node");
        Node::new(
            num,
            Modem::LONG_FAST,
            NoopCipher,
            RamNodeStore::new(),
            Seq(0xABCD_0000),
        )
    }

    fn sample_frame() -> Frame {
        let header = Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(2).expect("node"),
            id: PacketId::new(1),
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
    fn run_sends_client_text_to_radio() {
        let mut node = sample_node(2);
        let mut radio = TestRadio {
            sent: Vec::new(),
            stop_after: 2,
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"hi",
            used: false,
            result: None,
            got: false,
        };
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(matches!(client.result, Some(Ok(_))));
        assert_eq!(radio.sent.len(), 2);
    }

    #[test]
    fn run_delivers_received_broadcast() {
        let mut tx = sample_node(2);
        tx.send(
            Instant::ZERO,
            &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi"),
        )
        .expect("send");
        let wake = tx.next_wake().expect("wake");
        let mut bytes = [0u8; mesh_wire::MAX_FRAME];
        assert!(matches!(
            tx.step(wake, Event::Tick),
            Some(Effect::Cad) | None
        ));
        let n = match tx.step(wake, Event::CadDone { busy: false }) {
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

        let mut node = sample_node(3);
        let mut radio = RxRadio {
            bytes,
            len: n,
            done: false,
            cancelled: Cell::new(false),
            polled: Cell::new(0),
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"",
            used: true,
            result: None,
            got: false,
        };
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(client.got);
    }

    #[test]
    fn run_exits_when_radio_fails() {
        let mut node = sample_node(2);
        let mut radio = RxRadio {
            bytes: [0; mesh_wire::MAX_FRAME],
            len: 0,
            done: true,
            cancelled: Cell::new(false),
            polled: Cell::new(0),
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = HangClient;
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
    }

    #[test]
    fn drain_does_not_drop_dequeued_frame_past_burst() {
        let frame = sample_frame();
        let mut radio = TestRadio {
            sent: Vec::new(),
            stop_after: 100,
        };
        let total = 7usize;
        let remaining = Cell::new(total.saturating_sub(1));
        let leftover = block_on(drain_pending(
            &mut radio,
            Some(frame),
            3,
            || {
                let left = remaining.get();
                if left == 0 {
                    None
                } else {
                    remaining.set(left.saturating_sub(1));
                    Some(frame)
                }
            },
            || {},
        ));
        assert_eq!(radio.sent.len(), 3);
        assert!(leftover.is_some());
        let leftover = block_on(drain_pending(
            &mut radio,
            leftover,
            3,
            || {
                let left = remaining.get();
                if left == 0 {
                    None
                } else {
                    remaining.set(left.saturating_sub(1));
                    Some(frame)
                }
            },
            || {},
        ));
        assert_eq!(radio.sent.len(), 6);
        assert!(leftover.is_some());
        let leftover = block_on(drain_pending(
            &mut radio,
            leftover,
            3,
            || {
                let left = remaining.get();
                if left == 0 {
                    None
                } else {
                    remaining.set(left.saturating_sub(1));
                    Some(frame)
                }
            },
            || {},
        ));
        assert_eq!(radio.sent.len(), total);
        assert!(leftover.is_none());
    }

    #[test]
    fn back_to_back_tx_drains_queue() {
        let mut node = sample_node(2);
        let now = Instant::ZERO;
        let msg = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"ab");
        node.send(now, &msg).expect("a");
        node.send(now, &msg).expect("b");
        node.send(now, &msg).expect("c");
        let mut radio = TestRadio {
            sent: Vec::new(),
            stop_after: 4,
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = HangClient;
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert_eq!(radio.sent.len(), 4);
    }

    #[test]
    fn simultaneous_timer_and_rx_prefers_radio() {
        let mut tx = sample_node(2);
        tx.send(
            Instant::ZERO,
            &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"hi"),
        )
        .expect("send");
        let wake = tx.next_wake().expect("wake");
        let mut bytes = [0u8; mesh_wire::MAX_FRAME];
        assert!(matches!(
            tx.step(wake, Event::Tick),
            Some(Effect::Cad) | None
        ));
        let n = match tx.step(wake, Event::CadDone { busy: false }) {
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

        let mut node = sample_node(3);
        node.send(
            Instant::ZERO,
            &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"yy"),
        )
        .expect("queued");
        let mut radio = ReadyTimerAndRx {
            bytes,
            len: n,
            served: false,
            tx: 0,
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"",
            used: true,
            result: None,
            got: false,
        };
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(client.got);
    }

    struct CancelRadio {
        cancelled: Cell<bool>,
        sent: Cell<usize>,
    }

    impl Radio for CancelRadio {
        type Error = ();

        async fn start_transmit(&mut self, _frame: &Frame) -> Result<TxReport, Self::Error> {
            self.sent.set(self.sent.get().saturating_add(1));
            Ok(TxReport::lora_only(Leg::Sent))
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.sent.get() > 1 {
                return Err(());
            }
            struct Flag<'a>(&'a Cell<bool>);
            impl Drop for Flag<'_> {
                fn drop(&mut self) {
                    self.0.set(true);
                }
            }
            let _flag = Flag(&self.cancelled);
            pending().await
        }
    }

    #[test]
    fn select_cancel_drops_losing_arm() {
        let mut radio = CancelRadio {
            cancelled: Cell::new(false),
            sent: Cell::new(0),
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"hi",
            used: false,
            result: None,
            got: false,
        };
        let mut node = sample_node(2);
        let err = block_on(run(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(radio.cancelled.get());
        assert!(matches!(client.result, Some(Ok(_))));
        assert!(radio.sent.get() >= 1);
    }

    #[test]
    fn clock_and_radio_contracts_hold_on_mocks() {
        let clock = JumpClock { now: Cell::new(4) };
        block_on(assert_clock_contract(&clock)).expect("clock");
        let mut radio = RxRadio {
            bytes: [0; mesh_wire::MAX_FRAME],
            len: 0,
            done: false,
            cancelled: Cell::new(false),
            polled: Cell::new(0),
        };
        block_on(assert_radio_cancel_safety(&mut radio)).expect("radio");
        assert!(radio.cancelled.get());
    }
}
