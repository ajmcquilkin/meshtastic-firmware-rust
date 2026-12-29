// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_router::Modem;

pub fn slot_time_ms() -> u32 {
    Modem::LONG_FAST.slot_time_ms()
}

/// GPS PPS ~1 us. `Instant` is 1 ms, so this truncates to 0 ms of grid offset.
pub const GPS_PPS_ERROR_US: i32 = 1;
pub const NTP_ERROR_US: i32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeClock {
    Unslotted,
    Slotted { error_us: i32 },
}

impl NodeClock {
    pub const GPS: Self = Self::Slotted {
        error_us: GPS_PPS_ERROR_US,
    };
    pub const NTP: Self = Self::Slotted {
        error_us: NTP_ERROR_US,
    };

    pub fn error_us(self) -> i32 {
        match self {
            Self::Unslotted => 0,
            Self::Slotted { error_us } => error_us,
        }
    }

    pub fn is_slotted(self) -> bool {
        matches!(self, Self::Slotted { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlottedTxSpec {
    pub enabled: bool,
    pub unslotted_permille: u16,
    pub ntp_permille: u16,
    pub gps_error_us: i32,
    pub ntp_error_us: i32,
}

impl SlottedTxSpec {
    pub const OFF: Self = Self {
        enabled: false,
        unslotted_permille: 0,
        ntp_permille: 0,
        gps_error_us: GPS_PPS_ERROR_US,
        ntp_error_us: NTP_ERROR_US,
    };

    pub const ALL_GPS: Self = Self {
        enabled: true,
        unslotted_permille: 0,
        ntp_permille: 0,
        gps_error_us: GPS_PPS_ERROR_US,
        ntp_error_us: NTP_ERROR_US,
    };

    pub const ALL_NTP: Self = Self {
        enabled: true,
        unslotted_permille: 0,
        ntp_permille: 1000,
        gps_error_us: GPS_PPS_ERROR_US,
        ntp_error_us: NTP_ERROR_US,
    };

    pub const ALL_UNSLOTTED: Self = Self {
        enabled: true,
        unslotted_permille: 1000,
        ntp_permille: 0,
        gps_error_us: GPS_PPS_ERROR_US,
        ntp_error_us: NTP_ERROR_US,
    };

    pub const MIX_50: Self = Self {
        enabled: true,
        unslotted_permille: 500,
        ntp_permille: 0,
        gps_error_us: GPS_PPS_ERROR_US,
        ntp_error_us: NTP_ERROR_US,
    };

    pub fn clock_for(self, i: usize, seed: u32) -> NodeClock {
        if !self.enabled {
            return NodeClock::Unslotted;
        }
        let mix = clock_mix(i, seed);
        if mix < u32::from(self.unslotted_permille.min(1000)) {
            return NodeClock::Unslotted;
        }
        let ntp_mix = clock_mix(i, seed ^ 0xC0FF_EE00);
        if ntp_mix < u32::from(self.ntp_permille.min(1000)) {
            NodeClock::Slotted {
                error_us: self.ntp_error_us,
            }
        } else {
            NodeClock::Slotted {
                error_us: self.gps_error_us,
            }
        }
    }
}

pub fn mix_permille(i: usize, seed: u32) -> u32 {
    clock_mix(i, seed)
}

fn clock_mix(i: usize, seed: u32) -> u32 {
    let mut x = seed ^ (i as u32).wrapping_mul(0x9E37_79B9) | 1;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x % 1000
}

pub fn next_slot_ms(true_ms: u64, error_us: i32, slot_ms: u32) -> u64 {
    let slot = u64::from(slot_ms.max(1));
    let error_ms = i64::from(error_us / 1000);
    let true_ms = i64::try_from(true_ms).unwrap_or(i64::MAX);
    let local = true_ms.saturating_add(error_ms);
    let local_nn = u64::try_from(local.max(0)).unwrap_or(u64::MAX);
    let rem = local_nn % slot;
    let wait = if rem == 0 {
        0
    } else {
        slot.saturating_sub(rem)
    };
    let local_aligned = local_nn.saturating_add(wait);
    let true_aligned = i64::try_from(local_aligned)
        .map(|v| v.saturating_sub(error_ms))
        .unwrap_or(i64::MAX);
    u64::try_from(true_aligned.max(true_ms).max(0)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_fast_slot_is_cad_backoff_slot() {
        assert_eq!(slot_time_ms(), 44);
        assert_eq!(slot_time_ms(), Modem::LONG_FAST.slot_time_ms());
    }

    #[test]
    fn next_slot_ms_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            true_ms: u64,
            error_us: i32,
            slot_ms: u32,
            want: u64,
        }
        let cases = [
            Case {
                name: "already_on_gps_grid",
                true_ms: 0,
                error_us: GPS_PPS_ERROR_US,
                slot_ms: 44,
                want: 0,
            },
            Case {
                name: "gps_1us_off_grid_snaps_up",
                true_ms: 5,
                error_us: GPS_PPS_ERROR_US,
                slot_ms: 44,
                want: 44,
            },
            Case {
                name: "gps_1us_mid_slot",
                true_ms: 44,
                error_us: GPS_PPS_ERROR_US,
                slot_ms: 44,
                want: 44,
            },
            Case {
                name: "ntp_10ms_fast_at_zero",
                true_ms: 0,
                error_us: NTP_ERROR_US,
                slot_ms: 44,
                want: 34,
            },
            Case {
                name: "ntp_10ms_fast_on_its_grid",
                true_ms: 34,
                error_us: NTP_ERROR_US,
                slot_ms: 44,
                want: 34,
            },
            Case {
                name: "ntp_10ms_fast_just_after_its_grid",
                true_ms: 35,
                error_us: NTP_ERROR_US,
                slot_ms: 44,
                want: 78,
            },
            Case {
                name: "ntp_10ms_slow_at_zero",
                true_ms: 0,
                error_us: -NTP_ERROR_US,
                slot_ms: 44,
                want: 10,
            },
            Case {
                name: "unslotted_error_zero_still_snaps",
                true_ms: 5,
                error_us: 0,
                slot_ms: 44,
                want: 44,
            },
            Case {
                name: "slot_one",
                true_ms: 7,
                error_us: 0,
                slot_ms: 1,
                want: 7,
            },
        ];
        for case in cases {
            assert_eq!(
                next_slot_ms(case.true_ms, case.error_us, case.slot_ms),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn clock_for_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            spec: SlottedTxSpec,
            want: NodeClock,
        }
        let cases = [
            Case {
                name: "flag_off",
                spec: SlottedTxSpec::OFF,
                want: NodeClock::Unslotted,
            },
            Case {
                name: "all_gps",
                spec: SlottedTxSpec::ALL_GPS,
                want: NodeClock::GPS,
            },
            Case {
                name: "all_ntp",
                spec: SlottedTxSpec::ALL_NTP,
                want: NodeClock::NTP,
            },
            Case {
                name: "all_unslotted",
                spec: SlottedTxSpec::ALL_UNSLOTTED,
                want: NodeClock::Unslotted,
            },
        ];
        for case in cases {
            for i in 0..32 {
                assert_eq!(case.spec.clock_for(i, 7), case.want, "{} i={i}", case.name);
            }
        }
    }

    #[test]
    fn off_equals_default_struct() {
        assert_eq!(
            SlottedTxSpec::OFF,
            SlottedTxSpec {
                enabled: false,
                unslotted_permille: 0,
                ntp_permille: 0,
                gps_error_us: 1,
                ntp_error_us: 10_000,
            }
        );
    }
}
