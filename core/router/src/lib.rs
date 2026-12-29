// SPDX-License-Identifier: MIT OR Apache-2.0
//! Managed-flood router: history, TX queue, SNR backoff.
#![no_std]
#![forbid(unsafe_code)]

mod cad;
mod history;
mod modem;
mod queue;
mod time;
mod tx;

use core::num::NonZeroU8;

use mesh_wire::{Frame, NodeNum, RelayByte};

use history::History;
use queue::{TxQueue, TxSlot};

pub use cad::{CAD_BACKOFF_MS, CAD_SCAN_ROUNDS, CAD_TX_ROUNDS, CadAction, CadTx};
pub use modem::{
    CLIENT_RELAY_OFFSET_SLOTS, CW_MAX, CW_MIN, SNR_MAP_MAX_DB, SNR_MAP_MIN_DB, UTIL_BINS,
    UTIL_WINDOW_MS, cw_from_snr, cw_from_util_percent, map_i32, pow2_cw,
};
pub use time::{Instant, Snr};
pub use tx::{Leg, TxReport};

/// Floor for `Router` history. Below this, `Router::new` fails to compile.
pub const MIN_HISTORY: usize = 100;
/// nRF52840 packet-history size.
pub const DEFAULT_HISTORY: usize = 240;
pub const TX_QUEUE: usize = 16;
pub const AIRTIME_LIMIT_PERCENT: u8 = 40;
/// Stock 2.7.26 `ReliableRouter.cpp:18-27` starts retransmission only on originator
/// `want_ack`. `ReliableRouter.cpp:43-70` implicit-ACK cancel is `p->from == getNodeNum()`
/// only. Relays do not retry (`FloodingRouter.cpp:139` `perhapsCancelDupe` drops a queued
/// relay, it does not retransmit after TX). Opt-in missing-echo retry is a named divergence.
pub const RELAY_ECHO_SLOTS: u8 = 3;
pub const RELAY_RETRY_MIN_SLOTS: u8 = 4;
pub const RELAY_RETRY_MAX_SLOTS: u8 = 8;
pub const RELAY_RETRY_SLOT_SPAN: u32 = (RELAY_RETRY_MAX_SLOTS - RELAY_RETRY_MIN_SLOTS) as u32 + 1;
/// Stock 2.7.26 `airtime.h:71` `polite_channel_util_percent = 25`.
pub const RELAY_RETRY_UTIL_PERCENT: u8 = 25;

pub trait Rng {
    fn next_u32(&mut self) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Priority(u8);

impl Priority {
    /// Stock 2.7.26 `mesh.proto` `MeshPacket.Priority.BACKGROUND`.
    pub const BACKGROUND: Self = Self(10);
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
    /// LongFast SX126x. Slot time is 44 ms (`cad_symbols = 4`).
    pub const LONG_FAST: Self = Self {
        spreading_factor: 11,
        bandwidth_hz: 250_000,
        coding_rate: 5,
        preamble_symbols: 8,
        cad_symbols: 4,
    };

    /// `(max(2.25, cad+0.5))*Ts + 7.6 ms`, truncated. LongFast SX126x is 44.
    pub fn slot_time_ms(&self) -> u32 {
        let sf = u32::from(self.spreading_factor);
        let Some(sym) = 1u32.checked_shl(sf) else {
            return 44;
        };
        let bw = if self.bandwidth_hz == 0 {
            1
        } else {
            self.bandwidth_hz
        };
        let cad = u32::from(self.cad_symbols);
        let cad_quarters = cad.saturating_mul(4).saturating_add(2).max(9);
        let num = u64::from(cad_quarters) * u64::from(sym) * 1_000_000;
        let den = 4u64 * u64::from(bw);
        let cad_usec = num.checked_div(den).unwrap_or(0);
        let total_usec = cad_usec.saturating_add(7_600);
        u32::try_from(total_usec / 1_000).unwrap_or(u32::MAX)
    }

    pub fn airtime_ms(&self, frame_len: usize) -> u32 {
        let slot = self.slot_time_ms();
        let chunks = u32::try_from(frame_len / 16).unwrap_or(u32::MAX);
        slot.saturating_mul(2u32.saturating_add(chunks))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    Ignored,
    Heard,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFull;

#[derive(Clone, Copy)]
struct AirSample {
    at: u64,
    ms: u32,
}

#[derive(Clone, Copy)]
struct EchoWait {
    from: u32,
    id: u32,
    frame: Frame,
    snr: Snr,
    priority: Priority,
    echo_by: Instant,
}

pub struct Router<const HISTORY: usize = DEFAULT_HISTORY> {
    self_num: NodeNum,
    modem: Modem,
    history: History<HISTORY>,
    queue: TxQueue,
    air: [AirSample; UTIL_BINS],
    air_head: usize,
    tx: [AirSample; UTIL_BINS],
    tx_head: usize,
    relay_retry: bool,
    echo: [Option<EchoWait>; TX_QUEUE],
}

impl<const HISTORY: usize> Router<HISTORY> {
    pub const fn new(self_num: NodeNum, modem: Modem) -> Self {
        const {
            assert!(HISTORY >= MIN_HISTORY, "HISTORY must be >= 100");
        }
        Self {
            self_num,
            modem,
            history: History::new(),
            queue: TxQueue::new(),
            air: [AirSample { at: 0, ms: 0 }; UTIL_BINS],
            air_head: 0,
            tx: [AirSample { at: 0, ms: 0 }; UTIL_BINS],
            tx_head: 0,
            relay_retry: false,
            echo: [None; TX_QUEUE],
        }
    }

    pub fn set_relay_retry(&mut self, enabled: bool) {
        self.relay_retry = enabled;
    }

    pub fn relay_retry(&self) -> bool {
        self.relay_retry
    }

    pub fn self_num(&self) -> NodeNum {
        self.self_num
    }

    pub fn modem(&self) -> Modem {
        self.modem
    }

    pub fn hear(
        &mut self,
        now: Instant,
        frame: &Frame,
        snr: Snr,
        class: TxClass,
        rng: &mut impl Rng,
    ) -> Receipt {
        self.record_air(now, frame.len());
        let Ok(header) = frame.header() else {
            return Receipt::Ignored;
        };
        let Some(id) = header.id else {
            return Receipt::Ignored;
        };
        if header.to.is_no_lora() {
            return Receipt::Ignored;
        }
        if header.from == self.self_num {
            return Receipt::Ignored;
        }
        let from = header.from.get();
        let pid = id.get();

        if self.history.find(from, pid).is_some() {
            self.on_duplicate(now, frame, snr, class, rng);
            return Receipt::Duplicate;
        }

        self.history.record(
            from,
            pid,
            header.hop_limit.as_u8(),
            RelayByte::to_wire(header.next_hop),
        );
        self.enqueue_relay(now, frame, snr, class, rng);
        Receipt::Heard
    }

    pub fn opaque_seen(&self, from: u32, id: u32) -> bool {
        self.history.find(from, id).is_some()
    }

    pub fn hear_opaque(&mut self, now: Instant, frame: &Frame, snr: Snr, rng: &mut impl Rng) {
        self.record_air(now, frame.len());
        let Ok(header) = frame.header() else {
            return;
        };
        let Some(id) = header.id else {
            return;
        };
        if header.to.is_no_lora() || header.from == self.self_num {
            return;
        }
        let from = header.from.get();
        let pid = id.get();
        let class = TxClass::once(Priority::DEFAULT);
        if self.history.find(from, pid).is_some() {
            self.on_duplicate(now, frame, snr, class, rng);
            return;
        }
        self.history.record(
            from,
            pid,
            header.hop_limit.as_u8(),
            RelayByte::to_wire(header.next_hop),
        );
        self.enqueue_relay(now, frame, snr, class, rng);
    }

    pub fn originate(
        &mut self,
        now: Instant,
        frame: Frame,
        priority: Priority,
        rng: &mut impl Rng,
    ) -> Result<(), QueueFull> {
        let Ok(header) = frame.header() else {
            return Err(QueueFull);
        };
        if let Some(id) = header.id {
            self.history.record(
                header.from.get(),
                id.get(),
                header.hop_limit.as_u8(),
                RelayByte::to_wire(header.next_hop),
            );
        }
        let delay = self.local_delay(now, rng);
        let slot = TxSlot {
            frame,
            from: header.from.get(),
            id: header.id.map(mesh_wire::PacketId::get).unwrap_or(0),
            hop_limit: header.hop_limit.as_u8(),
            priority,
            cancel_after: 1,
            heard: 0,
            is_relay: false,
            never_cancel: true,
            echo_retry: false,
            snr: Snr::from_db(0),
            seq: 0,
            on_air: false,
            tx_after: now.saturating_add_millis(delay),
        };
        self.queue.push(slot).map_err(|()| QueueFull)?;
        Ok(())
    }

    pub fn has_due(&self, now: Instant) -> bool {
        !self.queue.on_air() && self.queue.best_waiting().is_some_and(|s| now >= s.tx_after)
    }

    pub fn transmit_due(&mut self, now: Instant) -> Option<&Frame> {
        self.queue.take_due(now)
    }

    pub fn transmit_done(&mut self, now: Instant, rng: &mut impl Rng) {
        self.transmit_complete(now, true, rng);
    }

    pub fn transmit_complete(&mut self, now: Instant, count_air: bool, _rng: &mut impl Rng) {
        if let Some(done) = self.queue.finish_on_air() {
            if count_air {
                self.record_air(now, done.frame.len());
                self.record_tx(now, done.frame.len());
            }
            self.schedule_echo(now, &done);
        }
    }

    pub fn arm_echo_retries(&mut self, now: Instant, rng: &mut impl Rng) {
        for i in 0..TX_QUEUE {
            let due = self
                .echo
                .get(i)
                .and_then(Option::as_ref)
                .is_some_and(|w| now >= w.echo_by);
            if !due {
                continue;
            }
            let Some(wait) = self.echo.get_mut(i).and_then(Option::take) else {
                continue;
            };
            if self.util_percent(now) >= RELAY_RETRY_UTIL_PERCENT {
                continue;
            }
            if self.queue.contains(wait.from, wait.id) {
                continue;
            }
            let extra = modem::random_below(rng, RELAY_RETRY_SLOT_SPAN);
            let slots = u32::from(RELAY_RETRY_MIN_SLOTS).saturating_add(extra);
            let delay = u64::from(slots) * u64::from(self.modem.slot_time_ms());
            let hop_limit = wait
                .frame
                .header()
                .map(|h| h.hop_limit.as_u8())
                .unwrap_or(0);
            let slot = TxSlot {
                frame: wait.frame,
                from: wait.from,
                id: wait.id,
                hop_limit,
                priority: wait.priority,
                cancel_after: 1,
                heard: 0,
                is_relay: true,
                never_cancel: false,
                echo_retry: true,
                snr: wait.snr,
                seq: 0,
                on_air: false,
                tx_after: now.saturating_add_millis(delay),
            };
            let _ = self.queue.push(slot);
        }
    }

    pub fn transmit_failed(&mut self) {
        let _ = self.queue.finish_on_air();
    }

    pub fn clear_on_air(&mut self) {
        let _ = self.queue.release_on_air();
    }

    pub fn channel_busy(&mut self, now: Instant, rng: &mut impl Rng) {
        let meta = self
            .queue
            .release_on_air()
            .map(|s| (s.is_relay, s.snr))
            .or_else(|| self.queue.best_waiting().map(|s| (s.is_relay, s.snr)));
        let Some((is_relay, snr)) = meta else {
            return;
        };
        let delay = if is_relay {
            self.relay_delay(snr, rng)
        } else {
            self.local_delay(now, rng)
        };
        if let Some(slot) = self.queue.best_waiting_mut() {
            slot.tx_after = now.saturating_add_millis(delay);
        }
    }

    pub fn channel_was_used(&mut self, now: Instant, len: usize, _rng: &mut impl Rng) {
        self.record_air(now, len);
    }

    pub fn channel_util_percent(&self, now: Instant) -> u8 {
        self.util_percent(now)
    }

    pub fn tx_util_percent(&self, now: Instant) -> u8 {
        let pct = self.tx_used_ms(now).saturating_mul(100) / UTIL_WINDOW_MS;
        u8::try_from(pct.min(100)).unwrap_or(100)
    }

    pub fn air_used_ms(&self, now: Instant) -> u64 {
        used_ms(&self.air, now)
    }

    pub fn tx_used_ms(&self, now: Instant) -> u64 {
        used_ms(&self.tx, now)
    }

    pub fn next_wake(&self) -> Option<Instant> {
        let queue_wake = if self.queue.on_air() || self.queue.is_empty() {
            None
        } else {
            self.queue.best_waiting().map(|s| s.tx_after)
        };
        let echo_wake = self.echo.iter().flatten().map(|w| w.echo_by).min();
        match (queue_wake, echo_wake) {
            (None, w) | (w, None) => w,
            (Some(a), Some(b)) => Some(if a <= b { a } else { b }),
        }
    }

    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    fn on_duplicate(
        &mut self,
        now: Instant,
        frame: &Frame,
        snr: Snr,
        class: TxClass,
        rng: &mut impl Rng,
    ) {
        let Ok(header) = frame.header() else {
            return;
        };
        let Some(id) = header.id else {
            return;
        };
        let from = header.from.get();
        let pid = id.get();
        let hop = header.hop_limit.as_u8();
        let originator_retry =
            header.hop_start.as_u8() > 0 && header.hop_start.as_u8() == header.hop_limit.as_u8();
        let Some(prev) = self.history.find(from, pid) else {
            return;
        };
        let we_were = self.we_were_next_hop(prev.next_hop);
        let fallback = self.is_flood_fallback(prev.next_hop, header.next_hop);
        if hop > prev.hop {
            self.history
                .record(from, pid, hop, RelayByte::to_wire(header.next_hop));
            if self.should_relay(header.next_hop) {
                let mut relayed = *frame;
                let replaced = match relayed.relay_mutate(
                    self.self_num.relay_byte(),
                    self.outgoing_next_hop(header.next_hop),
                ) {
                    Some(hops) => {
                        self.queue
                            .replace_if_higher_hops(from, pid, relayed, hops.as_u8())
                    }
                    None => false,
                };
                if !replaced {
                    self.enqueue_relay(now, frame, snr, class, rng);
                }
            }
        } else if (originator_retry || fallback) && !self.queue.contains(from, pid) {
            self.enqueue_relay(now, frame, snr, class, rng);
        } else if !originator_retry && !we_were {
            let _ = self.queue.note_dupe(from, pid);
        }
        self.cancel_echo(from, pid, header.relay_node);
    }

    fn we_were_next_hop(&self, stored: u8) -> bool {
        stored != 0 && stored == self.self_num.relay_byte().get()
    }

    fn is_flood_fallback(&self, stored: u8, incoming: Option<RelayByte>) -> bool {
        stored != 0 && !self.we_were_next_hop(stored) && incoming.is_none()
    }

    fn enqueue_relay(
        &mut self,
        now: Instant,
        frame: &Frame,
        snr: Snr,
        class: TxClass,
        rng: &mut impl Rng,
    ) {
        let Ok(header) = frame.header() else {
            return;
        };
        if header.hop_limit.as_u8() == 0 {
            return;
        }
        if header.to.as_u32() == self.self_num.get() {
            return;
        }
        if header.to.is_no_lora() {
            return;
        }
        let Some(id) = header.id else {
            return;
        };
        if self.queue.contains(header.from.get(), id.get()) {
            return;
        }
        if !self.should_relay(header.next_hop) {
            return;
        }
        let mut relayed = *frame;
        if relayed
            .relay_mutate(
                self.self_num.relay_byte(),
                self.outgoing_next_hop(header.next_hop),
            )
            .is_none()
        {
            return;
        }
        let hop = relayed.header().map(|h| h.hop_limit.as_u8()).unwrap_or(0);
        let delay = self.relay_delay(snr, rng);
        let slot = TxSlot {
            frame: relayed,
            from: header.from.get(),
            id: id.get(),
            hop_limit: hop,
            priority: class.priority,
            cancel_after: class.cancel_after.get(),
            heard: 0,
            is_relay: true,
            never_cancel: false,
            echo_retry: false,
            snr,
            seq: 0,
            on_air: false,
            tx_after: now.saturating_add_millis(delay),
        };
        let _ = self.queue.push(slot);
    }

    fn schedule_echo(&mut self, now: Instant, done: &TxSlot) {
        if !self.relay_retry || !done.is_relay || done.echo_retry || done.hop_limit == 0 {
            return;
        }
        let Ok(header) = done.frame.header() else {
            return;
        };
        if header.next_hop.is_some() {
            return;
        }
        let Some(slot) = self.echo.iter_mut().find(|s| s.is_none()) else {
            return;
        };
        let slot_ms = u64::from(self.modem.slot_time_ms());
        *slot = Some(EchoWait {
            from: done.from,
            id: done.id,
            frame: done.frame,
            snr: done.snr,
            priority: done.priority,
            echo_by: now.saturating_add_millis(u64::from(RELAY_ECHO_SLOTS).saturating_mul(slot_ms)),
        });
    }

    fn cancel_echo(&mut self, from: u32, id: u32, relay: Option<RelayByte>) {
        if relay == Some(self.self_num.relay_byte()) {
            return;
        }
        for slot in self.echo.iter_mut() {
            if slot.as_ref().is_some_and(|w| w.from == from && w.id == id) {
                *slot = None;
            }
        }
    }

    fn should_relay(&self, next_hop: Option<RelayByte>) -> bool {
        match next_hop {
            None => true,
            Some(nh) => nh == self.self_num.relay_byte(),
        }
    }

    fn outgoing_next_hop(&self, incoming: Option<RelayByte>) -> Option<RelayByte> {
        match incoming {
            None => None,
            Some(nh) if nh == self.self_num.relay_byte() => None,
            Some(_) => incoming,
        }
    }

    fn local_delay(&self, now: Instant, rng: &mut impl Rng) -> u64 {
        let cw = cw_from_util_percent(self.util_percent(now));
        let slots = modem::random_below(rng, pow2_cw(cw));
        u64::from(slots) * u64::from(self.modem.slot_time_ms())
    }

    fn relay_delay(&self, snr: Snr, rng: &mut impl Rng) -> u64 {
        let cw = cw_from_snr(snr);
        let extra = modem::random_below(rng, pow2_cw(cw));
        u64::from(CLIENT_RELAY_OFFSET_SLOTS.saturating_add(extra))
            * u64::from(self.modem.slot_time_ms())
    }

    fn record_air(&mut self, now: Instant, len: usize) {
        push_air(
            &mut self.air,
            &mut self.air_head,
            now,
            self.modem.airtime_ms(len),
        );
    }

    fn record_tx(&mut self, now: Instant, len: usize) {
        push_air(
            &mut self.tx,
            &mut self.tx_head,
            now,
            self.modem.airtime_ms(len),
        );
    }

    fn util_percent(&self, now: Instant) -> u8 {
        let pct = self.air_used_ms(now).saturating_mul(100) / UTIL_WINDOW_MS;
        u8::try_from(pct.min(100)).unwrap_or(100)
    }
}

fn used_ms(samples: &[AirSample; UTIL_BINS], now: Instant) -> u64 {
    let now_ms = now.as_millis();
    let start = now_ms.saturating_sub(UTIL_WINDOW_MS);
    let mut used: u64 = 0;
    for sample in samples {
        if sample.ms == 0 || sample.at < start {
            continue;
        }
        used = used.saturating_add(u64::from(sample.ms));
    }
    used
}

fn push_air(samples: &mut [AirSample; UTIL_BINS], head: &mut usize, now: Instant, ms: u32) {
    if let Some(slot) = samples.get_mut(*head) {
        *slot = AirSample {
            at: now.as_millis(),
            ms,
        };
    }
    *head = match head.checked_add(1) {
        Some(h) if h < UTIL_BINS => h,
        _ => 0,
    };
}

impl<const HISTORY: usize> Default for Router<HISTORY> {
    fn default() -> Self {
        Self::new(NodeNum::ONE, Modem::LONG_FAST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_wire::{ChannelHash, Destination, Header, Hops, PacketId, RelayByte};

    struct Seq(u32);

    impl Rng for Seq {
        fn next_u32(&mut self) -> u32 {
            let v = self.0;
            self.0 = self.0.wrapping_add(1);
            v
        }
    }

    fn node(n: u32) -> NodeNum {
        NodeNum::new(n).expect("node")
    }

    fn frame_from(from: u32, id: u32, hop: u8) -> Frame {
        frame_hops(from, id, hop, hop, None)
    }

    fn frame_hops(
        from: u32,
        id: u32,
        hop_limit: u8,
        hop_start: u8,
        relay_node: Option<RelayByte>,
    ) -> Frame {
        let header = Header {
            to: Destination::BROADCAST,
            from: node(from),
            id: PacketId::new(id),
            hop_limit: Hops::new(hop_limit).expect("hop_limit"),
            hop_start: Hops::new(hop_start).expect("hop_start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node,
        };
        Frame::new(&header, b"x").expect("frame")
    }

    fn router() -> Router<DEFAULT_HISTORY> {
        Router::new(node(1), Modem::LONG_FAST)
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
    fn snr_window_matches_unclamped_c_map() {
        assert_eq!(Snr::from_db(-20).window(), 3);
        assert_eq!(Snr::from_db(10).window(), 8);
        assert_eq!(Snr::from_db(0).window(), 6);
        assert_eq!(Snr::from_db(-32).window(), 1);
        assert_eq!(Snr::from_db(40).window(), 11);
    }

    #[test]
    fn priority_constants_match_upstream() {
        assert_eq!(Priority::BACKGROUND.as_u8(), 10);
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
    fn long_fast_modem_fields_and_slot_time() {
        let m = Modem::LONG_FAST;
        assert_eq!(m.spreading_factor, 11);
        assert_eq!(m.bandwidth_hz, 250_000);
        assert_eq!(m.coding_rate, 5);
        assert_eq!(m.cad_symbols, 4);
        assert_eq!(m.slot_time_ms(), 44);
    }

    #[test]
    fn hear_enqueues_relay_and_decrements_hops() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        assert_eq!(
            r.hear(
                Instant::from_millis(0),
                &f,
                Snr::from_db(-10),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(r.queued(), 1);
        let due_at = r.next_wake().expect("wake");
        let tx = r.transmit_due(due_at).expect("due");
        let h = tx.header().expect("header");
        assert_eq!(h.hop_limit.as_u8(), 2);
        assert_eq!(h.hop_start.as_u8(), 3);
        assert_eq!(h.from, node(2));
        assert_eq!(h.next_hop, None);
        assert_eq!(h.relay_node, Some(node(1).relay_byte()));
        assert_eq!(tx.payload(), b"x");
    }

    #[test]
    fn higher_hop_copy_replaces_queued_relay_after_mutate() {
        let mut r = router();
        let mut rng = Seq(1);
        let now = Instant::ZERO;
        let first = frame_hops(2, 11, 2, 3, RelayByte::from_wire(0xAA));
        assert_eq!(
            r.hear(now, &first, Snr::from_db(-10), TxClass::text(), &mut rng),
            Receipt::Heard
        );
        assert_eq!(r.queued(), 1);
        let later = frame_hops(2, 11, 3, 3, None);
        assert_eq!(
            r.hear(now, &later, Snr::from_db(-4), TxClass::text(), &mut rng),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 1);
        let due_at = r.next_wake().expect("wake");
        let tx = r.transmit_due(due_at).expect("due");
        let h = tx.header().expect("header");
        assert_eq!(h.hop_limit.as_u8(), 2);
        assert_eq!(h.hop_start.as_u8(), 3);
        assert_eq!(h.from, node(2));
        assert_eq!(h.relay_node, Some(node(1).relay_byte()));
        assert_eq!(tx.payload(), b"x");
    }

    #[test]
    fn hop_limit_zero_is_not_relayed() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 1, 0);
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &f,
                Snr::from_db(0),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(r.queued(), 0);
        assert!(r.next_wake().is_none());
    }

    #[test]
    fn duplicate_id_zero_never_records() {
        let mut r = router();
        let mut rng = Seq(1);
        let header = Header {
            to: Destination::BROADCAST,
            from: node(2),
            id: None,
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        let f = Frame::new(&header, b"x").expect("frame");
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &f,
                Snr::from_db(0),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Ignored
        );
        assert_eq!(r.queued(), 0);
    }

    #[test]
    fn text_survives_one_dupe_then_cancels() {
        let mut r = router();
        let mut rng = Seq(3);
        let f = frame_from(2, 9, 3);
        let now = Instant::ZERO;
        assert_eq!(
            r.hear(now, &f, Snr::from_db(-5), TxClass::text(), &mut rng),
            Receipt::Heard
        );
        assert_eq!(r.queued(), 1);
        let mut relay = f;
        let _ = relay.relay_mutate(RelayByte::from_wire(0xAA).expect("r"), None);
        assert_eq!(
            r.hear(now, &relay, Snr::from_db(0), TxClass::text(), &mut rng),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 1);
        let mut relay2 = f;
        let _ = relay2.relay_mutate(RelayByte::from_wire(0xBB).expect("r"), None);
        assert_eq!(
            r.hear(now, &relay2, Snr::from_db(0), TxClass::text(), &mut rng),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 0);
    }

    #[test]
    fn once_cancels_on_first_dupe() {
        let mut r = router();
        let mut rng = Seq(3);
        let f = frame_from(2, 9, 3);
        let class = TxClass::once(Priority::DEFAULT);
        assert_eq!(
            r.hear(Instant::ZERO, &f, Snr::from_db(-5), class, &mut rng),
            Receipt::Heard
        );
        let mut relay = f;
        let _ = relay.relay_mutate(RelayByte::from_wire(0xAA).expect("r"), None);
        assert_eq!(
            r.hear(Instant::ZERO, &relay, Snr::from_db(0), class, &mut rng),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 0);
    }

    #[test]
    fn opaque_cancels_on_first_dupe() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 4, 3);
        r.hear_opaque(Instant::ZERO, &f, Snr::from_db(-8), &mut rng);
        assert_eq!(r.queued(), 1);
        let mut relay = f;
        let _ = relay.relay_mutate(RelayByte::from_wire(0xAA).expect("r"), None);
        r.hear_opaque(Instant::ZERO, &relay, Snr::from_db(0), &mut rng);
        assert_eq!(r.queued(), 0);
    }

    #[test]
    fn relay_cancel_rules() {
        #[derive(Debug, PartialEq, Eq)]
        struct Want {
            after_first: usize,
            after_dupe: usize,
        }
        struct Case {
            name: &'static str,
            first: Frame,
            dupe: Frame,
            opaque: bool,
            class: TxClass,
            want: Want,
        }
        let us = node(1).relay_byte();
        let other = RelayByte::from_wire(0xAA).expect("other");
        let flood = frame_hops(2, 20, 2, 3, None);
        let mut flood_dupe = flood;
        let _ = flood_dupe.relay_mutate(other, None);
        let named_us = frame_to_next(2, Destination::BROADCAST, 21, 3, Some(us));
        let mut named_us_dupe = named_us;
        let _ = named_us_dupe.relay_mutate(other, None);
        let named_other = frame_to_next(2, Destination::BROADCAST, 22, 3, Some(other));
        let fallback_flood = frame_hops(2, 22, 2, 3, None);
        let cases = [
            Case {
                name: "text_survives_one",
                first: flood,
                dupe: flood_dupe,
                opaque: false,
                class: TxClass::text(),
                want: Want {
                    after_first: 1,
                    after_dupe: 1,
                },
            },
            Case {
                name: "once_cancels",
                first: flood,
                dupe: flood_dupe,
                opaque: false,
                class: TxClass::once(Priority::DEFAULT),
                want: Want {
                    after_first: 1,
                    after_dupe: 0,
                },
            },
            Case {
                name: "opaque_cancels",
                first: flood,
                dupe: flood_dupe,
                opaque: true,
                class: TxClass::once(Priority::DEFAULT),
                want: Want {
                    after_first: 1,
                    after_dupe: 0,
                },
            },
            Case {
                name: "named_us_does_not_cancel",
                first: named_us,
                dupe: named_us_dupe,
                opaque: false,
                class: TxClass::once(Priority::DEFAULT),
                want: Want {
                    after_first: 1,
                    after_dupe: 1,
                },
            },
            Case {
                name: "fallback_to_flood_reenqueues",
                first: named_other,
                dupe: fallback_flood,
                opaque: false,
                class: TxClass::once(Priority::DEFAULT),
                want: Want {
                    after_first: 0,
                    after_dupe: 1,
                },
            },
        ];
        for case in cases {
            let mut r = router();
            let mut rng = Seq(1);
            if case.opaque {
                r.hear_opaque(Instant::ZERO, &case.first, Snr::from_db(-8), &mut rng);
            } else {
                let _ = r.hear(
                    Instant::ZERO,
                    &case.first,
                    Snr::from_db(-8),
                    case.class,
                    &mut rng,
                );
            }
            let after_first = r.queued();
            if case.opaque {
                r.hear_opaque(Instant::ZERO, &case.dupe, Snr::from_db(0), &mut rng);
            } else {
                let _ = r.hear(
                    Instant::ZERO,
                    &case.dupe,
                    Snr::from_db(0),
                    case.class,
                    &mut rng,
                );
            }
            assert_eq!(
                Want {
                    after_first,
                    after_dupe: r.queued(),
                },
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn originate_records_and_schedules() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(1, 3, 3);
        assert_eq!(
            r.originate(Instant::ZERO, f, Priority::DEFAULT, &mut rng),
            Ok(())
        );
        assert!(r.next_wake().is_some());
        assert_eq!(r.queued(), 1);
    }

    #[test]
    fn queue_full_is_reported() {
        let mut r = router();
        let mut rng = Seq(1);
        for i in 1..=TX_QUEUE {
            let f = frame_from(1, u32::try_from(i).expect("id"), 3);
            assert_eq!(
                r.originate(Instant::ZERO, f, Priority::DEFAULT, &mut rng),
                Ok(())
            );
        }
        let f = frame_from(1, 99, 3);
        assert_eq!(
            r.originate(Instant::ZERO, f, Priority::DEFAULT, &mut rng),
            Err(QueueFull)
        );
    }

    #[test]
    fn relay_delay_uses_sixteen_slot_offset() {
        let r = router();
        let mut rng = Seq(0);
        let delay = r.relay_delay(Snr::from_db(-20), &mut rng);
        assert_eq!(delay, u64::from(CLIENT_RELAY_OFFSET_SLOTS) * 44);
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

    #[test]
    fn to_us_is_not_relayed() {
        let mut r = Router::<DEFAULT_HISTORY>::new(node(5), Modem::LONG_FAST);
        let mut rng = Seq(1);
        let header = Header {
            to: Destination::from(node(5)),
            from: node(2),
            id: PacketId::new(1),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        };
        let f = Frame::new(&header, b"x").expect("frame");
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &f,
                Snr::from_db(0),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(r.queued(), 0);
    }

    fn frame_to(from: u32, to: Destination, id: u32, hop: u8) -> Frame {
        frame_to_next(from, to, id, hop, None)
    }

    fn frame_to_next(
        from: u32,
        to: Destination,
        id: u32,
        hop: u8,
        next_hop: Option<RelayByte>,
    ) -> Frame {
        let header = Header {
            to,
            from: node(from),
            id: PacketId::new(id),
            hop_limit: Hops::new(hop).expect("hop"),
            hop_start: Hops::new(hop).expect("start"),
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop,
            relay_node: None,
        };
        Frame::new(&header, b"x").expect("frame")
    }

    #[derive(Debug, PartialEq, Eq)]
    struct NextHopWant {
        receipt: Receipt,
        queued: usize,
        tx_next_hop: Option<Option<RelayByte>>,
    }

    #[test]
    fn next_hop_honor_and_preserve() {
        let us = node(1).relay_byte();
        let other = RelayByte::from_wire(0xAA).expect("other");
        let dest = Destination::from(node(9));
        struct Case {
            name: &'static str,
            frame: Frame,
            want: NextHopWant,
        }
        let cases = [
            Case {
                name: "flood_broadcast",
                frame: frame_from(2, 10, 3),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 1,
                    tx_next_hop: Some(None),
                },
            },
            Case {
                name: "named_us_broadcast",
                frame: frame_to_next(2, Destination::BROADCAST, 11, 3, Some(us)),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 1,
                    tx_next_hop: Some(None),
                },
            },
            Case {
                name: "named_other_broadcast",
                frame: frame_to_next(2, Destination::BROADCAST, 12, 3, Some(other)),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 0,
                    tx_next_hop: None,
                },
            },
            Case {
                name: "named_us_unicast",
                frame: frame_to_next(2, dest, 13, 3, Some(us)),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 1,
                    tx_next_hop: Some(None),
                },
            },
            Case {
                name: "named_other_unicast",
                frame: frame_to_next(2, dest, 14, 3, Some(other)),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 0,
                    tx_next_hop: None,
                },
            },
            Case {
                name: "flood_unicast",
                frame: frame_to_next(2, dest, 15, 3, None),
                want: NextHopWant {
                    receipt: Receipt::Heard,
                    queued: 1,
                    tx_next_hop: Some(None),
                },
            },
        ];
        for case in cases {
            let mut r = router();
            let mut rng = Seq(1);
            let receipt = r.hear(
                Instant::ZERO,
                &case.frame,
                Snr::from_db(-10),
                TxClass::text(),
                &mut rng,
            );
            let tx_next_hop = if r.queued() == 0 {
                None
            } else {
                let due = r.next_wake().expect("wake");
                Some(
                    r.transmit_due(due)
                        .expect("due")
                        .header()
                        .expect("header")
                        .next_hop,
                )
            };
            assert_eq!(
                NextHopWant {
                    receipt,
                    queued: r.queued(),
                    tx_next_hop,
                },
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn hear_table_ignores_self_no_lora_and_id_zero() {
        struct Case {
            name: &'static str,
            frame: Frame,
            want: Receipt,
            queued: usize,
        }
        let cases = [
            Case {
                name: "from_self",
                frame: frame_from(1, 4, 3),
                want: Receipt::Ignored,
                queued: 0,
            },
            Case {
                name: "no_lora",
                frame: frame_to(2, Destination::BROADCAST_NO_LORA, 5, 3),
                want: Receipt::Ignored,
                queued: 0,
            },
        ];
        for case in cases {
            let mut r = router();
            let mut rng = Seq(1);
            assert_eq!(
                r.hear(
                    Instant::ZERO,
                    &case.frame,
                    Snr::from_db(0),
                    TxClass::text(),
                    &mut rng
                ),
                case.want,
                "case: {}",
                case.name
            );
            assert_eq!(r.queued(), case.queued, "case: {}", case.name);
        }
        assert_eq!(Router::<DEFAULT_HISTORY>::default().self_num(), node(1));
        assert_eq!(router().modem(), Modem::LONG_FAST);
        assert_eq!(Priority::from_u8(64), Priority::DEFAULT);
    }

    #[test]
    fn originator_retry_reenqueues_after_cancel() {
        let mut r = router();
        let mut rng = Seq(3);
        let f = frame_from(2, 9, 3);
        let now = Instant::ZERO;
        assert_eq!(
            r.hear(
                now,
                &f,
                Snr::from_db(-5),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Heard
        );
        let mut relay = f;
        let _ = relay.relay_mutate(RelayByte::from_wire(0xAA).expect("r"), None);
        assert_eq!(
            r.hear(
                now,
                &relay,
                Snr::from_db(0),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 0);
        assert_eq!(
            r.hear(
                now,
                &f,
                Snr::from_db(-5),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Duplicate
        );
        assert_eq!(r.queued(), 1);
    }

    #[test]
    fn opaque_seen_uses_main_history() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 4, 3);
        assert!(!r.opaque_seen(2, 4));
        r.hear_opaque(Instant::ZERO, &f, Snr::from_db(-8), &mut rng);
        assert!(r.opaque_seen(2, 4));
        r.hear_opaque(
            Instant::ZERO,
            &frame_to(1, Destination::BROADCAST, 8, 3),
            Snr::from_db(0),
            &mut rng,
        );
        r.hear_opaque(
            Instant::ZERO,
            &frame_to(3, Destination::BROADCAST_NO_LORA, 8, 3),
            Snr::from_db(0),
            &mut rng,
        );
        for i in 0..32 {
            let id = 100 + u32::try_from(i).expect("id");
            r.hear_opaque(
                Instant::ZERO,
                &frame_from(7, id, 0),
                Snr::from_db(0),
                &mut rng,
            );
        }
        assert!(
            r.opaque_seen(2, 4),
            "32 extra records must not evict; table is HISTORY not 32"
        );
        for i in 0..DEFAULT_HISTORY {
            let id = 200 + u32::try_from(i).expect("id");
            r.hear_opaque(
                Instant::ZERO,
                &frame_from(8, id, 0),
                Snr::from_db(0),
                &mut rng,
            );
        }
        assert!(!r.opaque_seen(2, 4));
    }

    #[test]
    fn decoded_and_opaque_share_one_history() {
        #[derive(Debug, PartialEq, Eq)]
        struct Want {
            second: Option<Receipt>,
            queued: usize,
            seen: bool,
        }
        struct Case {
            name: &'static str,
            opaque_first: bool,
            want: Want,
        }
        let f = frame_hops(2, 11, 2, 3, None);
        let cases = [
            Case {
                name: "opaque_then_decoded",
                opaque_first: true,
                want: Want {
                    second: Some(Receipt::Duplicate),
                    queued: 0,
                    seen: true,
                },
            },
            Case {
                name: "decoded_then_opaque",
                opaque_first: false,
                want: Want {
                    second: None,
                    queued: 1,
                    seen: true,
                },
            },
        ];
        for case in cases {
            let mut r = router();
            let mut rng = Seq(1);
            let second = if case.opaque_first {
                r.hear_opaque(Instant::ZERO, &f, Snr::from_db(-8), &mut rng);
                Some(r.hear(
                    Instant::ZERO,
                    &f,
                    Snr::from_db(-4),
                    TxClass::text(),
                    &mut rng,
                ))
            } else {
                assert_eq!(
                    r.hear(
                        Instant::ZERO,
                        &f,
                        Snr::from_db(-4),
                        TxClass::text(),
                        &mut rng
                    ),
                    Receipt::Heard
                );
                r.hear_opaque(Instant::ZERO, &f, Snr::from_db(-8), &mut rng);
                None
            };
            assert_eq!(
                Want {
                    second,
                    queued: r.queued(),
                    seen: r.opaque_seen(2, 11),
                },
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn history_evicts_oldest_after_capacity() {
        let mut r = router();
        let mut rng = Seq(1);
        let first = frame_from(2, 1, 3);
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &first,
                Snr::from_db(0),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Heard
        );
        for i in 2..=DEFAULT_HISTORY + 1 {
            let f = frame_from(2, u32::try_from(i).expect("id"), 0);
            assert_eq!(
                r.hear(
                    Instant::ZERO,
                    &f,
                    Snr::from_db(0),
                    TxClass::once(Priority::DEFAULT),
                    &mut rng
                ),
                Receipt::Heard,
                "id {i}"
            );
        }
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &first,
                Snr::from_db(0),
                TxClass::once(Priority::DEFAULT),
                &mut rng
            ),
            Receipt::Heard
        );
    }

    #[test]
    fn transmit_due_before_wake_is_none() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &f,
                Snr::from_db(-10),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(r.transmit_due(Instant::ZERO), None);
        let due = r.next_wake().expect("wake");
        assert!(r.transmit_due(due).is_some());
    }

    #[test]
    fn modem_airtime_and_map_helpers() {
        assert_eq!(Modem::LONG_FAST.airtime_ms(0), 88);
        assert_eq!(Modem::LONG_FAST.airtime_ms(16), 132);
        assert_eq!(map_i32(50, 0, 100, CW_MIN, CW_MAX), 5);
        assert_eq!(map_i32(0, 0, 0, 3, 8), 3);
        assert_eq!(pow2_cw(0), 1);
        assert_eq!(pow2_cw(3), 8);
        assert_eq!(pow2_cw(-1), 1);
        assert_eq!(cw_from_util_percent(0), CW_MIN);
        assert_eq!(cw_from_util_percent(100), CW_MAX);
        let mut rng = Seq(0);
        assert_eq!(crate::modem::random_below(&mut rng, 0), 0);
        let zero_bw = Modem {
            spreading_factor: 11,
            bandwidth_hz: 0,
            coding_rate: 5,
            preamble_symbols: 8,
            cad_symbols: 4,
        };
        assert_ne!(zero_bw.slot_time_ms(), 0);
    }

    #[test]
    fn tx_after_set_once_at_enqueue() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        assert_eq!(
            r.hear(
                Instant::ZERO,
                &f,
                Snr::from_db(-10),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        let first = r.next_wake().expect("wake");
        let later = frame_from(3, 8, 3);
        assert_eq!(
            r.hear(
                Instant::from_millis(5),
                &later,
                Snr::from_db(-10),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Heard
        );
        assert_eq!(r.next_wake(), Some(first));
        assert_eq!(r.queued(), 2);
    }

    #[test]
    fn tx_after_not_rerolled_on_overhear() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        r.hear(
            Instant::ZERO,
            &f,
            Snr::from_db(-10),
            TxClass::text(),
            &mut rng,
        );
        let first = r.next_wake().expect("wake");
        let mut relay = f;
        let _ = relay.relay_mutate(RelayByte::from_wire(0xAA).expect("r"), None);
        assert_eq!(
            r.hear(
                Instant::from_millis(10),
                &relay,
                Snr::from_db(0),
                TxClass::text(),
                &mut rng
            ),
            Receipt::Duplicate
        );
        assert_eq!(r.next_wake(), Some(first));
        assert_eq!(r.queued(), 1);
    }

    #[test]
    fn busy_channel_requeues() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(1, 3, 3);
        r.originate(Instant::ZERO, f, Priority::DEFAULT, &mut rng)
            .expect("orig");
        let due = r.next_wake().expect("wake");
        assert!(r.transmit_due(due).is_some());
        assert_eq!(r.queued(), 1);
        r.channel_busy(due, &mut rng);
        assert_eq!(r.queued(), 1);
        assert!(r.next_wake().is_some());
        assert!(!r.has_due(due));
    }

    #[test]
    fn channel_util_counts_rx_and_tx() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        let now = Instant::ZERO;
        assert_eq!(r.air_used_ms(now), 0);
        r.hear(now, &f, Snr::from_db(-10), TxClass::text(), &mut rng);
        let after_rx = r.air_used_ms(now);
        assert!(after_rx > 0, "RX airtime must count");
        let due = r.next_wake().expect("wake");
        let _ = r.transmit_due(due);
        r.transmit_done(due, &mut rng);
        assert!(r.air_used_ms(due) >= after_rx);
        assert!(r.channel_util_percent(due) <= 100);
    }

    #[test]
    fn air_samples_older_than_window_are_pruned() {
        let mut r = router();
        let mut rng = Seq(1);
        let f = frame_from(2, 7, 3);
        r.hear(
            Instant::ZERO,
            &f,
            Snr::from_db(0),
            TxClass::once(Priority::DEFAULT),
            &mut rng,
        );
        assert!(r.air_used_ms(Instant::ZERO) > 0);
        let later = Instant::from_millis(UTIL_WINDOW_MS.saturating_add(1));
        let newer = frame_from(3, 9, 0);
        r.hear(
            later,
            &newer,
            Snr::from_db(0),
            TxClass::once(Priority::DEFAULT),
            &mut rng,
        );
        assert_eq!(
            r.air_used_ms(later),
            u64::from(r.modem.airtime_ms(newer.len()))
        );
    }

    #[test]
    fn relay_retry_on_missing_echo_table() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct EchoRetryGot {
            flag: bool,
            tx_hop: u8,
            queued_after_done: usize,
            echo_wake_ms: Option<u64>,
            queued_after_window: usize,
            retry_wake_ms: Option<u64>,
            queued_after_retry_tx: usize,
            wake_after_retry_tx_ms: Option<u64>,
        }

        struct Case {
            name: &'static str,
            retry: bool,
            incoming_hop: u8,
            hear_echo: bool,
            air_len: Option<usize>,
            want: EchoRetryGot,
        }

        let slot = u64::from(Modem::LONG_FAST.slot_time_ms());
        let due_ms = 748;
        let echo_ms = due_ms + u64::from(RELAY_ECHO_SLOTS) * slot;
        let retry_ms = echo_ms + 6 * slot;
        let skip = EchoRetryGot {
            flag: true,
            tx_hop: 2,
            queued_after_done: 0,
            echo_wake_ms: Some(echo_ms),
            queued_after_window: 0,
            retry_wake_ms: None,
            queued_after_retry_tx: 0,
            wake_after_retry_tx_ms: None,
        };
        let cases = [
            Case {
                name: "flag_off_stock_unchanged",
                retry: false,
                incoming_hop: 3,
                hear_echo: false,
                air_len: None,
                want: EchoRetryGot {
                    flag: false,
                    tx_hop: 2,
                    queued_after_done: 0,
                    echo_wake_ms: None,
                    queued_after_window: 0,
                    retry_wake_ms: None,
                    queued_after_retry_tx: 0,
                    wake_after_retry_tx_ms: None,
                },
            },
            Case {
                name: "echo_heard_cancels_retry",
                retry: true,
                incoming_hop: 3,
                hear_echo: true,
                air_len: None,
                want: skip,
            },
            Case {
                name: "no_echo_single_retry_4_to_8_slots",
                retry: true,
                incoming_hop: 3,
                hear_echo: false,
                air_len: None,
                want: EchoRetryGot {
                    flag: true,
                    tx_hop: 2,
                    queued_after_done: 0,
                    echo_wake_ms: Some(echo_ms),
                    queued_after_window: 1,
                    retry_wake_ms: Some(retry_ms),
                    queued_after_retry_tx: 0,
                    wake_after_retry_tx_ms: None,
                },
            },
            Case {
                name: "hop_limit_exhausted_skips_retry",
                retry: true,
                incoming_hop: 1,
                hear_echo: false,
                air_len: None,
                want: EchoRetryGot {
                    flag: true,
                    tx_hop: 0,
                    queued_after_done: 0,
                    echo_wake_ms: None,
                    queued_after_window: 0,
                    retry_wake_ms: None,
                    queued_after_retry_tx: 0,
                    wake_after_retry_tx_ms: None,
                },
            },
            Case {
                name: "channel_util_at_least_25_skips_retry",
                retry: true,
                incoming_hop: 3,
                hear_echo: false,
                air_len: Some(10_000),
                want: skip,
            },
        ];

        for case in cases {
            let mut r = router();
            r.set_relay_retry(case.retry);
            let mut rng = Seq(1);
            let f = frame_from(2, 7, case.incoming_hop);
            assert_eq!(
                r.hear(
                    Instant::ZERO,
                    &f,
                    Snr::from_db(-10),
                    TxClass::text(),
                    &mut rng
                ),
                Receipt::Heard,
                "{}",
                case.name
            );
            let due = r.next_wake().expect("due");
            let tx_hop = r
                .transmit_due(due)
                .and_then(|tx| tx.header().ok())
                .map(|h| h.hop_limit.as_u8())
                .unwrap_or(0);
            r.transmit_done(due, &mut rng);
            if let Some(len) = case.air_len {
                r.channel_was_used(due, len, &mut rng);
            }
            let queued_after_done = r.queued();
            let echo_wake_ms = r.next_wake().map(Instant::as_millis);
            if case.hear_echo {
                let neighbor_hop = tx_hop.saturating_sub(1);
                let neighbor = frame_hops(
                    2,
                    7,
                    neighbor_hop,
                    case.incoming_hop,
                    RelayByte::from_wire(0x33),
                );
                let _ = r.hear(due, &neighbor, Snr::from_db(0), TxClass::text(), &mut rng);
            }
            let window = due.saturating_add_millis(u64::from(RELAY_ECHO_SLOTS) * slot);
            r.arm_echo_retries(window, &mut rng);
            let queued_after_window = r.queued();
            let retry_wake_ms = r.next_wake().map(Instant::as_millis);
            let (queued_after_retry_tx, wake_after_retry_tx_ms) = if queued_after_window == 0 {
                (0, None)
            } else {
                let retry_at = r.next_wake().expect("retry");
                assert!(r.transmit_due(retry_at).is_some(), "{}", case.name);
                r.transmit_done(retry_at, &mut rng);
                (r.queued(), r.next_wake().map(Instant::as_millis))
            };
            let actual = EchoRetryGot {
                flag: r.relay_retry(),
                tx_hop,
                queued_after_done,
                echo_wake_ms,
                queued_after_window,
                retry_wake_ms,
                queued_after_retry_tx,
                wake_after_retry_tx_ms,
            };
            assert_eq!(actual, case.want, "case: {}", case.name);
        }
    }
}
