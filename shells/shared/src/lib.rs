// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared `#![no_std]` async shell: radio/clock/client traits, select-pump, contracts.
#![no_std]
#![forbid(unsafe_code)]

pub mod contract;
pub mod control;
pub mod mux;
mod run;
pub mod sx1262;

use mesh_node::{Delivery, Event, Outgoing, SendError};
use mesh_router::Instant;
use mesh_wire::{Frame, PacketId};

pub use mesh_router::{Leg, TxReport};
pub use mux::MuxRadio;
pub use run::run;

pub trait Radio {
    type Error;

    /// TX one frame. CAD is [`Radio::detect_cad`]; this must not map every failure to busy.
    #[expect(
        async_fn_in_trait,
        reason = "Embassy's executor is not Send. Host and Embassy share one async fn signature."
    )]
    async fn start_transmit(&mut self, frame: &Frame) -> Result<TxReport, Self::Error>;

    /// `true` if the channel is occupied. UDP/host default: clear.
    #[expect(
        async_fn_in_trait,
        reason = "Embassy's executor is not Send. Host and Embassy share one async fn signature."
    )]
    async fn detect_cad(&mut self) -> Result<bool, Self::Error> {
        Ok(false)
    }

    /// Cancel-safe: dropping the future must not lose a later datagram.
    #[expect(
        async_fn_in_trait,
        reason = "Embassy's executor is not Send. Host and Embassy share one async fn signature."
    )]
    async fn next_event(&mut self) -> Result<Event<'_>, Self::Error>;
}

pub trait Clock {
    fn now(&self) -> Instant;
    #[expect(
        async_fn_in_trait,
        reason = "Embassy's executor is not Send. Host and Embassy share one async fn signature."
    )]
    async fn sleep_until(&self, at: Instant);
}

pub trait ClientInterface {
    #[expect(
        async_fn_in_trait,
        reason = "Embassy's executor is not Send. Host and Embassy share one async fn signature."
    )]
    async fn next_request(&mut self) -> Outgoing<'_>;
    fn on_request_result(&mut self, result: Result<PacketId, SendError>);
    fn deliver(&mut self, delivery: Delivery<'_>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_node::{Header, NodeNum};
    use mesh_wire::{ChannelHash, Destination, Hops};

    struct StubRadio;

    impl Radio for StubRadio {
        type Error = ();

        async fn start_transmit(&mut self, _frame: &Frame) -> Result<TxReport, Self::Error> {
            Ok(TxReport::lora_only(mesh_router::Leg::Sent))
        }

        async fn next_event(&mut self) -> Result<Event<'_>, Self::Error> {
            Ok(Event::Tick)
        }
    }

    struct StubClock(Instant);
    impl Clock for StubClock {
        fn now(&self) -> Instant {
            self.0
        }
        async fn sleep_until(&self, _at: Instant) {}
    }

    struct StubClient {
        last: Option<Result<PacketId, SendError>>,
        got: bool,
    }
    impl ClientInterface for StubClient {
        async fn next_request(&mut self) -> Outgoing<'_> {
            Outgoing {
                dest: Destination::BROADCAST,
                hop_limit: Hops::DEFAULT,
                want_ack: false,
                payload: b"",
            }
        }
        fn on_request_result(&mut self, result: Result<PacketId, SendError>) {
            self.last = Some(result);
        }
        fn deliver(&mut self, _delivery: Delivery<'_>) {
            self.got = true;
        }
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

    fn assert_radio<R: Radio>(_: &mut R) {}
    fn assert_clock<C: Clock>(_: &C) {}
    fn assert_client<I: ClientInterface>(_: &mut I) {}

    #[test]
    fn radio_clock_and_client_traits_are_implementable() {
        let mut radio = StubRadio;
        let clock = StubClock(Instant::from_millis(4));
        let mut client = StubClient {
            last: None,
            got: false,
        };
        assert_radio(&mut radio);
        assert_clock(&clock);
        assert_client(&mut client);
        assert_eq!(clock.now().as_millis(), 4);
        client.on_request_result(Ok(PacketId::ONE));
        assert_eq!(client.last, Some(Ok(PacketId::ONE)));
        let frame = sample_frame();
        client.deliver(Delivery {
            header: frame.header().expect("header"),
            plaintext: b"x",
        });
        assert!(client.got);
    }
}
