// SPDX-License-Identifier: MIT OR Apache-2.0
/// Monotonic timestamp in milliseconds. Never wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(u64);

impl Instant {
    pub const ZERO: Self = Self(0);

    pub const fn from_millis(ms: u64) -> Self {
        Self(ms)
    }

    pub const fn as_millis(self) -> u64 {
        self.0
    }

    pub const fn saturating_add_millis(self, ms: u64) -> Self {
        Self(self.0.saturating_add(ms))
    }
}

/// Quarter-dB SNR. `from_db(d)` is `d * 4`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Snr(i8);

impl Snr {
    pub const fn from_quarter_db(q: i8) -> Self {
        Self(q)
    }

    pub const fn from_db(db: i8) -> Self {
        Self(db.saturating_mul(4))
    }

    pub const fn quarter_db(self) -> i8 {
        self.0
    }

    /// Unclamped C `map(snr_db, -20, 10, 3, 8)`.
    pub const fn window(self) -> i32 {
        let db = (self.0 as i32) / 4;
        crate::modem::map_i32(db, -20, 10, 3, 8)
    }
}
