// SPDX-License-Identifier: MIT OR Apache-2.0
use core::fmt;

use mesh_node::Instant;

pub(crate) const KIND_WAKE_IDLE: u8 = 1;
pub(crate) const KIND_WAKE_RESCHEDULE: u8 = 2;
pub(crate) const KIND_WAKE_TICK: u8 = 3;
pub(crate) const KIND_TX_DONE: u8 = 4;
pub(crate) const KIND_RX: u8 = 5;
pub(crate) const KIND_DROP_LOSS: u8 = 6;
pub(crate) const KIND_DROP_COLLISION: u8 = 7;
pub(crate) const KIND_CAD: u8 = 8;
pub(crate) const KIND_DELIVER: u8 = 9;
pub(crate) const KIND_TX: u8 = 10;
pub(crate) const KIND_TRUNCATED: u8 = 11;
pub(crate) const KIND_CHURN_OFFLINE: u8 = 12;
pub(crate) const KIND_CHURN_ONLINE: u8 = 13;
pub(crate) const KIND_CHURN_LINK_DIRECTED: u8 = 14;
pub(crate) const KIND_CHURN_UNLINK_DIRECTED: u8 = 15;
pub(crate) const KIND_CHURN_LINK: u8 = 16;
pub(crate) const KIND_CHURN_UNLINK: u8 = 17;
pub(crate) const KIND_WAKE_OFFLINE: u8 = 18;
pub(crate) const KIND_RX_OFFLINE: u8 = 19;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// FNV-1a 64-bit digest of processed discrete-event records in heap-pop order (`at`, then `seq`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct EventLogHash(u64);

impl EventLogHash {
    pub const EMPTY: Self = Self(FNV_OFFSET);

    pub const fn from_u64(v: u64) -> Self {
        Self(v)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for EventLogHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EventLogHash(0x{:016x})", self.0)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LogEvent {
    pub at: Instant,
    pub seq: u64,
    pub node: usize,
    pub kind: u8,
    pub packet_id: u32,
    pub hop: u8,
    pub extra: u32,
}

impl LogEvent {
    pub fn new(at: Instant, seq: u64, node: usize, kind: u8) -> Self {
        Self {
            at,
            seq,
            node,
            kind,
            packet_id: 0,
            hop: 0,
            extra: 0,
        }
    }
}

pub(crate) struct EventLog {
    hash: u64,
}

impl EventLog {
    pub fn new() -> Self {
        Self { hash: FNV_OFFSET }
    }

    pub fn finish(&self) -> EventLogHash {
        EventLogHash(self.hash)
    }

    pub fn event(&mut self, rec: LogEvent) {
        self.write_u64(rec.at.as_millis());
        self.write_u64(rec.seq);
        self.write_u32(u32::try_from(rec.node).unwrap_or(u32::MAX));
        self.write_u8(rec.kind);
        self.write_u32(rec.packet_id);
        self.write_u8(rec.hop);
        self.write_u32(rec.extra);
    }

    pub fn payload(&mut self, bytes: &[u8]) {
        self.write_u16(u16::try_from(bytes.len()).unwrap_or(u16::MAX));
        self.write_bytes(bytes);
    }

    fn write_u8(&mut self, b: u8) {
        self.hash ^= u64::from(b);
        self.hash = self.hash.wrapping_mul(FNV_PRIME);
    }

    fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u8(*b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_empty_and_a() {
        assert_eq!(EventLog::new().finish(), EventLogHash::EMPTY);
        let mut h = EventLog::new();
        h.write_u8(b'a');
        assert_eq!(h.finish(), EventLogHash::from_u64(0xaf63_dc4c_8601_ec8c));
    }

    #[test]
    fn same_records_hash_equal_seq_change_differs() {
        let t = Instant::from_millis(12);
        let mut a = EventLog::new();
        a.event(LogEvent::new(t, 1, 0, KIND_WAKE_TICK));
        a.event(LogEvent {
            packet_id: 7,
            hop: 3,
            extra: 16,
            ..LogEvent::new(t, 2, 1, KIND_TX_DONE)
        });
        a.payload(&[1, 2, 3]);
        let mut b = EventLog::new();
        b.event(LogEvent::new(t, 1, 0, KIND_WAKE_TICK));
        b.event(LogEvent {
            packet_id: 7,
            hop: 3,
            extra: 16,
            ..LogEvent::new(t, 2, 1, KIND_TX_DONE)
        });
        b.payload(&[1, 2, 3]);
        let mut c = EventLog::new();
        c.event(LogEvent::new(t, 1, 0, KIND_WAKE_TICK));
        c.event(LogEvent {
            packet_id: 7,
            hop: 3,
            extra: 16,
            ..LogEvent::new(t, 3, 1, KIND_TX_DONE)
        });
        c.payload(&[1, 2, 3]);
        assert_eq!(a.finish(), b.finish());
        assert_ne!(a.finish(), c.finish());
        assert_ne!(a.finish(), EventLogHash::EMPTY);
    }
}
