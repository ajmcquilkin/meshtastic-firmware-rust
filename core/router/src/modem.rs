// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::Snr;

pub const CW_MIN: i32 = 3;
pub const CW_MAX: i32 = 8;
pub const SNR_MAP_MIN_DB: i32 = -20;
pub const SNR_MAP_MAX_DB: i32 = 10;
pub const CLIENT_RELAY_OFFSET_SLOTS: u32 = 16;
pub const UTIL_WINDOW_MS: u64 = 60_000;
pub const UTIL_BINS: usize = 32;

/// Arduino `map()`. Truncates toward zero. Unclamped.
pub const fn map_i32(x: i32, in_min: i32, in_max: i32, out_min: i32, out_max: i32) -> i32 {
    let in_span = in_max.wrapping_sub(in_min);
    if in_span == 0 {
        return out_min;
    }
    x.wrapping_sub(in_min)
        .wrapping_mul(out_max.wrapping_sub(out_min))
        / in_span
        + out_min
}

pub const fn pow2_cw(cw: i32) -> u32 {
    let exp = if cw < 0 {
        0
    } else if cw > 16 {
        16
    } else {
        cw as u32
    };
    1u32 << exp
}

pub(crate) fn random_below(rng: &mut impl crate::Rng, max_exclusive: u32) -> u32 {
    if max_exclusive == 0 {
        0
    } else {
        rng.next_u32() % max_exclusive
    }
}

pub fn cw_from_snr(snr: Snr) -> i32 {
    snr.window()
}

pub fn cw_from_util_percent(util: u8) -> i32 {
    map_i32(i32::from(util), 0, 100, CW_MIN, CW_MAX)
}
