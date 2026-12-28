//! Managed-flood router signature.
#![no_std]
#![forbid(unsafe_code)]

mod time;

use core::marker::PhantomData;
use core::num::NonZeroU8;

use mesh_wire::Frame;

pub use time::{Instant, Snr};

/// Floor for `Router` history. Below this, `Router::new` fails to compile.
pub const MIN_HISTORY: usize = 100;
/// nRF52840 packet-history size.
pub const DEFAULT_HISTORY: usize = 240;
pub const TX_QUEUE: usize = 16;
pub const OPAQUE_SEEN: usize = 32;

pub trait Rng {
    fn next_u32(&mut self) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Priority(u8);

impl Priority {
    pub const DEFAULT: Self = Self(64);
    pub const RELIABLE: Self = Self(70);
    pub const RESPONSE: Self = Self(80);
    pub const HIGH: Self = Self(100);
    pub const ACK: Self = Self(120);

    pub const fn from_u8(v: u8) -> Self {
        Self(v)
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxClass {
    pub priority: Priority,
    pub cancel_after: NonZeroU8,
}

impl TxClass {
    pub fn text() -> Self {
        Self {
            priority: Priority::DEFAULT,
            cancel_after: NonZeroU8::new(2).unwrap_or(NonZeroU8::MIN),
        }
    }

    pub fn once(priority: Priority) -> Self {
        Self {
            priority,
            cancel_after: NonZeroU8::MIN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modem {
    pub spreading_factor: u8,
    pub bandwidth_hz: u32,
    pub coding_rate: u8,
    pub preamble_symbols: u16,
    pub cad_symbols: u16,
}

impl Modem {
    /// LongFast SX126x. Slot time is 44 ms.
    pub const LONG_FAST: Self = Self {
        spreading_factor: 11,
        bandwidth_hz: 250_000,
        coding_rate: 5,
        preamble_symbols: 8,
        cad_symbols: 2,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    Ignored,
    Heard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFull;

pub struct Router<const HISTORY: usize = DEFAULT_HISTORY> {
    _history: PhantomData<[u8; HISTORY]>,
}

impl<const HISTORY: usize> Router<HISTORY> {
    pub const fn new() -> Self {
        const {
            assert!(HISTORY >= MIN_HISTORY, "HISTORY must be >= 100");
        }
        Self {
            _history: PhantomData,
        }
    }

    pub fn hear(
        &mut self,
        _now: Instant,
        _frame: &Frame,
        _snr: Snr,
        _class: TxClass,
        _rng: &mut impl Rng,
    ) -> Receipt {
        Receipt::Ignored
    }

    pub fn hear_opaque(&mut self, _now: Instant, _frame: &Frame, _snr: Snr, _rng: &mut impl Rng) {}

    pub fn originate(
        &mut self,
        _now: Instant,
        _frame: Frame,
        _priority: Priority,
        _rng: &mut impl Rng,
    ) -> Result<(), QueueFull> {
        Ok(())
    }

    pub fn transmit_due(&mut self, _now: Instant) -> Option<&Frame> {
        None
    }

    pub fn transmit_done(&mut self, _now: Instant, _rng: &mut impl Rng) {}

    pub fn channel_busy(&mut self, _now: Instant, _rng: &mut impl Rng) {}

    pub fn channel_was_used(&mut self, _now: Instant, _len: usize, _rng: &mut impl Rng) {}

    pub fn next_wake(&self) -> Option<Instant> {
        None
    }
}

impl<const HISTORY: usize> Default for Router<HISTORY> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_wire::{ChannelHash, Destination, Header, Hops, NodeNum, PacketId};

    struct Seq(u32);

    impl Rng for Seq {
        fn next_u32(&mut self) -> u32 {
            let v = self.0;
            self.0 = self.0.wrapping_add(1);
            v
        }
    }

    fn frame() -> Frame {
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
    fn instant_is_monotonic_millis() {
        let a = Instant::from_millis(10);
        let b = a.saturating_add_millis(5);
        assert!(a < b);
        assert_eq!(b.as_millis(), 15);
        let max = Instant::from_millis(u64::MAX);
        assert_eq!(max.saturating_add_millis(1).as_millis(), u64::MAX);
    }

    #[test]
    fn snr_from_db_is_quarter_db() {
        assert_eq!(Snr::from_db(1).quarter_db(), 4);
        assert_eq!(Snr::from_db(-2).quarter_db(), -8);
        assert_eq!(Snr::from_quarter_db(7).quarter_db(), 7);
        assert_eq!(Snr::from_db(40).quarter_db(), i8::MAX);
    }

    #[test]
    fn priority_constants_match_upstream() {
        assert_eq!(Priority::DEFAULT.as_u8(), 64);
        assert_eq!(Priority::RELIABLE.as_u8(), 70);
        assert_eq!(Priority::RESPONSE.as_u8(), 80);
        assert_eq!(Priority::HIGH.as_u8(), 100);
        assert_eq!(Priority::ACK.as_u8(), 120);
        assert!(Priority::ACK > Priority::DEFAULT);
    }

    #[test]
    fn tx_class_text_cancels_after_two() {
        let t = TxClass::text();
        assert_eq!(t.priority, Priority::DEFAULT);
        assert_eq!(t.cancel_after.get(), 2);
        assert_eq!(TxClass::once(Priority::ACK).cancel_after.get(), 1);
    }

    #[test]
    fn long_fast_modem_fields_are_set() {
        let m = Modem::LONG_FAST;
        assert_eq!(m.spreading_factor, 11);
        assert_eq!(m.bandwidth_hz, 250_000);
        assert_eq!(m.coding_rate, 5);
    }

    #[test]
    fn router_default_history_constructs_and_stubs() {
        let mut router = Router::<DEFAULT_HISTORY>::new();
        let mut rng = Seq(1);
        let now = Instant::from_millis(0);
        let f = frame();
        assert_eq!(
            router.hear(now, &f, Snr::from_db(0), TxClass::text(), &mut rng),
            Receipt::Ignored
        );
        router.hear_opaque(now, &f, Snr::from_db(0), &mut rng);
        assert_eq!(
            router.originate(now, f, Priority::DEFAULT, &mut rng),
            Ok(())
        );
        assert!(router.transmit_due(now).is_none());
        router.transmit_done(now, &mut rng);
        router.channel_busy(now, &mut rng);
        router.channel_was_used(now, 16, &mut rng);
        assert!(router.next_wake().is_none());
    }

    #[test]
    fn rng_trait_is_object_safe_enough_for_generics() {
        fn draw(rng: &mut impl Rng) -> u32 {
            rng.next_u32()
        }
        let mut rng = Seq(9);
        assert_eq!(draw(&mut rng), 9);
        assert_eq!(draw(&mut rng), 10);
    }
}
