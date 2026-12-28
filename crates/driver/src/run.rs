use core::future::{Future, pending, poll_fn};
use core::pin::pin;
use core::task::Poll;

use mesh_node::{Cipher, Effect, Event, Node, NodeStore, Rng};

use crate::{ClientInterface, Clock, Radio};

const TX_BURST: usize = 16;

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

fn take_tx(
    effect: Option<Effect<'_>>,
    client: &mut impl ClientInterface,
) -> Option<mesh_wire::Frame> {
    match effect {
        Some(Effect::Transmit(frame)) => Some(*frame),
        Some(Effect::Deliver(delivery)) => {
            client.deliver(delivery);
            None
        }
        None => None,
    }
}

async fn drain_tx<C, S, R, Rad, Clk, Cli, const HISTORY: usize>(
    node: &mut Node<C, S, R, HISTORY>,
    radio: &mut Rad,
    clock: &Clk,
    client: &mut Cli,
    mut pending_tx: Option<mesh_wire::Frame>,
) where
    C: Cipher,
    S: NodeStore,
    R: Rng,
    Rad: Radio,
    Clk: Clock,
    Cli: ClientInterface,
{
    for _ in 0..TX_BURST {
        let Some(frame) = pending_tx else {
            return;
        };
        match radio.start_transmit(&frame).await {
            Ok(()) => {
                pending_tx = take_tx(node.step(clock.now(), Event::TransmitDone), client);
            }
            Err(_) => {
                let _ = node.step(clock.now(), Event::ChannelBusy);
                return;
            }
        }
    }
}

/// Shared Embassy/host loop. One task owns `node`. TX errors become [`Event::ChannelBusy`].
pub async fn run_node<C, S, R, Rad, Clk, Cli, const HISTORY: usize>(
    node: &mut Node<C, S, R, HISTORY>,
    radio: &mut Rad,
    clock: &Clk,
    client: &mut Cli,
) -> Result<(), Rad::Error>
where
    C: Cipher,
    S: NodeStore,
    R: Rng,
    Rad: Radio,
    Clk: Clock,
    Cli: ClientInterface,
{
    loop {
        match select3(
            radio.next_event(),
            client.next_request(),
            sleep_wake(clock, node.next_wake()),
        )
        .await
        {
            Either3::First(Err(err)) => return Err(err),
            Either3::First(Ok(event)) => {
                let pending_tx = take_tx(node.step(clock.now(), event), client);
                drain_tx(node, radio, clock, client, pending_tx).await;
            }
            Either3::Second(outgoing) => {
                let result = node.send(clock.now(), &outgoing);
                client.on_request_result(result);
            }
            Either3::Third(()) => {
                let pending_tx = take_tx(node.step(clock.now(), Event::Tick), client);
                drain_tx(node, radio, clock, client, pending_tx).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::{ClientInterface, Clock, Radio};
    use core::cell::Cell;
    use core::future::pending;
    use mesh_node::{
        Delivery, Instant, Modem, Node, NodeNum, NoopCipher, Outgoing, PacketId, RamNodeStore,
        SendError, Signal, Snr,
    };
    use mesh_wire::{Destination, Frame, Hops};
    use std::future::Future;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake};
    use std::thread;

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
        sent: Option<Frame>,
        stop: bool,
    }

    impl Radio for TestRadio {
        type Error = ();

        async fn start_transmit(&mut self, frame: &Frame) -> Result<(), Self::Error> {
            self.sent = Some(*frame);
            self.stop = true;
            Ok(())
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.stop {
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
                return Outgoing {
                    dest: Destination::BROADCAST,
                    hop_limit: Hops::DEFAULT,
                    want_ack: false,
                    payload: self.payload,
                };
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
    }

    impl Radio for RxRadio {
        type Error = ();

        async fn start_transmit(&mut self, _frame: &Frame) -> Result<(), Self::Error> {
            Ok(())
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            if self.done {
                return Err(());
            }
            self.done = true;
            let bytes = self.bytes.get(..self.len).unwrap_or(&[]);
            Ok(Event::Received {
                bytes,
                signal: Signal {
                    snr: Snr::from_db(0),
                },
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

    #[test]
    fn run_node_sends_client_text_to_radio() {
        let mut node = sample_node(2);
        let mut radio = TestRadio {
            sent: None,
            stop: false,
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"hi",
            used: false,
            result: None,
            got: false,
        };
        let err = block_on(run_node(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(matches!(client.result, Some(Ok(_))));
        assert!(radio.sent.is_some());
    }

    #[test]
    fn run_node_delivers_received_broadcast() {
        let mut tx = sample_node(2);
        tx.send(
            Instant::ZERO,
            &Outgoing {
                dest: Destination::BROADCAST,
                hop_limit: Hops::DEFAULT,
                want_ack: false,
                payload: b"hi",
            },
        )
        .expect("send");
        let wake = tx.next_wake().expect("wake");
        let mut bytes = [0u8; mesh_wire::MAX_FRAME];
        let n = match tx.step(wake, Event::Tick) {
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
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = TestClient {
            payload: b"",
            used: true,
            result: None,
            got: false,
        };
        let err = block_on(run_node(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
        assert!(client.got);
    }

    #[test]
    fn run_node_exits_when_radio_fails() {
        let mut node = sample_node(2);
        let mut radio = RxRadio {
            bytes: [0; mesh_wire::MAX_FRAME],
            len: 0,
            done: true,
        };
        let clock = JumpClock { now: Cell::new(0) };
        let mut client = HangClient;
        let err = block_on(run_node(&mut node, &mut radio, &clock, &mut client));
        assert_eq!(err, Err(()));
    }
}
