// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_router::Instant;

/// Primary LoRa channel index. Stock originate and `send_inner` use channel 0.
pub const PRIMARY_CHANNEL: u8 = 0;

/// Stock 2.7.26 `Default.h` `default_node_info_broadcast_secs` (CLIENT: `3 * 60 * 60`).
pub const NODEINFO_INTERVAL_MS: u64 = 10_800_000;
/// Stock 2.7.26 `NodeInfoModule.cpp:149` `getConfiguredOrDefaultMsScaled(0, 10 * 60, …)`.
pub const NODEINFO_THROTTLE_MS: u64 = 600_000;
/// Stock 2.7.26 `MeshService.cpp:99` `isTxAllowedChannelUtil(true)` / `airtime.h:71`.
pub const NODEINFO_UNKNOWN_UTIL_PERCENT: u8 = 25;
/// Stock 2.7.26 `MeshService.cpp:101` `hopsUsed > hop_limit + 2`.
pub const NODEINFO_UNKNOWN_HOP_SLACK: u8 = 2;
/// Stock 2.7.26 `Default.h` `default_broadcast_interval_secs` CLIENT: `60 * 60`.
pub const POSITION_INTERVAL_MS: u64 = 3_600_000;
/// Stock 2.7.26 `PositionModule.cpp:392` `RUNONCE_INTERVAL`.
pub const POSITION_RETRY_MS: u64 = 5_000;
/// Stock 2.7.26 `airtime.h:71` `polite_channel_util_percent` / `PositionModule.cpp:413`.
pub const POSITION_UTIL_PERCENT: u8 = 25;

/// Stock 2.7.26 `AirTime::isTxAllowedChannelUtil` / `isTxAllowedAirUtil`: util is allowed
/// strictly below `limit_percent`.
pub const fn util_ok(util_percent: u8, limit_percent: u8) -> bool {
    util_percent < limit_percent
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BroadcastPolicy {
    pub interval_ms: u64,
    pub throttle_ms: u64,
    pub channel: u8,
    pub unicast_util_percent: u8,
    pub hop_slack: Option<u8>,
    pub periodic_channel_util_percent: Option<u8>,
    pub periodic_air_util_percent: Option<u8>,
    pub unarmed_is_due: bool,
}

impl BroadcastPolicy {
    pub const NODEINFO: Self = Self {
        interval_ms: NODEINFO_INTERVAL_MS,
        throttle_ms: NODEINFO_THROTTLE_MS,
        channel: PRIMARY_CHANNEL,
        unicast_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT,
        hop_slack: Some(NODEINFO_UNKNOWN_HOP_SLACK),
        periodic_channel_util_percent: None,
        periodic_air_util_percent: None,
        unarmed_is_due: false,
    };

    pub const POSITION: Self = Self {
        interval_ms: POSITION_INTERVAL_MS,
        throttle_ms: 180_000,
        channel: PRIMARY_CHANNEL,
        unicast_util_percent: POSITION_UTIL_PERCENT,
        hop_slack: None,
        periodic_channel_util_percent: Some(POSITION_UTIL_PERCENT),
        periodic_air_util_percent: None,
        unarmed_is_due: true,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeriodicGates {
    pub channel: u8,
    pub channel_util_percent: u8,
    pub air_util_percent: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnicastGates {
    pub channel: u8,
    pub channel_util_percent: u8,
    pub hops_used: Option<u8>,
    pub hop_limit: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BroadcastSkip {
    NotDue,
    Throttle,
    ChannelUtil,
    AirUtil,
    Channel,
    Hops,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broadcast {
    policy: BroadcastPolicy,
    last: Option<Instant>,
    next: Option<Instant>,
}

impl Broadcast {
    pub const fn new(policy: BroadcastPolicy) -> Self {
        Self {
            policy,
            last: None,
            next: None,
        }
    }

    pub const fn next_wake(&self) -> Option<Instant> {
        self.next
    }

    pub fn due(&self, now: Instant) -> bool {
        match self.next {
            None => self.policy.unarmed_is_due,
            Some(at) => now >= at,
        }
    }

    pub fn arm(&mut self, at: Instant) {
        self.next = Some(at);
    }

    pub fn disarm(&mut self) {
        self.clear_next();
    }

    pub fn allow_periodic(&self, now: Instant, gates: PeriodicGates) -> Result<(), BroadcastSkip> {
        if gates.channel != self.policy.channel {
            return Err(BroadcastSkip::Channel);
        }
        if !self.due(now) {
            return Err(BroadcastSkip::NotDue);
        }
        if let Some(limit) = self.policy.periodic_channel_util_percent
            && !util_ok(gates.channel_util_percent, limit)
        {
            return Err(BroadcastSkip::ChannelUtil);
        }
        if let Some(limit) = self.policy.periodic_air_util_percent
            && !util_ok(gates.air_util_percent, limit)
        {
            return Err(BroadcastSkip::AirUtil);
        }
        Ok(())
    }

    /// Stock `PositionModule.cpp:392` `RUNONCE_INTERVAL` after a polite util skip.
    pub fn defer_util(&mut self, now: Instant) {
        self.arm(now.saturating_add_millis(POSITION_RETRY_MS));
    }

    pub fn allow_unicast(&self, now: Instant, gates: UnicastGates) -> Result<(), BroadcastSkip> {
        if gates.channel != self.policy.channel {
            return Err(BroadcastSkip::Channel);
        }
        if let Some(slack) = self.policy.hop_slack
            && gates
                .hops_used
                .is_some_and(|used| used > gates.hop_limit.saturating_add(slack))
        {
            return Err(BroadcastSkip::Hops);
        }
        if !util_ok(gates.channel_util_percent, self.policy.unicast_util_percent) {
            return Err(BroadcastSkip::ChannelUtil);
        }
        if self.last.is_some_and(|at| {
            now.as_millis().saturating_sub(at.as_millis()) < self.policy.throttle_ms
        }) {
            return Err(BroadcastSkip::Throttle);
        }
        Ok(())
    }

    pub fn mark(&mut self, now: Instant, dest_broadcast: bool) {
        self.last = Some(now);
        if dest_broadcast {
            self.next = Some(now.saturating_add_millis(self.policy.interval_ms));
        }
    }

    pub fn clear_next(&mut self) {
        self.next = None;
    }

    pub fn set_interval_ms(&mut self, interval_ms: u64) {
        self.policy.interval_ms = interval_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: PeriodicGates = PeriodicGates {
        channel: PRIMARY_CHANNEL,
        channel_util_percent: 0,
        air_util_percent: 0,
    };

    fn nodeinfo() -> Broadcast {
        Broadcast::new(BroadcastPolicy::NODEINFO)
    }

    #[test]
    fn nodeinfo_policy_matches_stock_constants() {
        assert_eq!(
            BroadcastPolicy::NODEINFO,
            BroadcastPolicy {
                interval_ms: NODEINFO_INTERVAL_MS,
                throttle_ms: NODEINFO_THROTTLE_MS,
                channel: PRIMARY_CHANNEL,
                unicast_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT,
                hop_slack: Some(NODEINFO_UNKNOWN_HOP_SLACK),
                periodic_channel_util_percent: None,
                periodic_air_util_percent: None,
                unarmed_is_due: false,
            }
        );
        assert_eq!(
            BroadcastPolicy::POSITION,
            BroadcastPolicy {
                interval_ms: POSITION_INTERVAL_MS,
                throttle_ms: 180_000,
                channel: PRIMARY_CHANNEL,
                unicast_util_percent: POSITION_UTIL_PERCENT,
                hop_slack: None,
                periodic_channel_util_percent: Some(POSITION_UTIL_PERCENT),
                periodic_air_util_percent: None,
                unarmed_is_due: true,
            }
        );
    }

    #[test]
    fn periodic_interval_channel_and_optional_util() {
        struct Case {
            name: &'static str,
            policy: BroadcastPolicy,
            mark_broadcast: bool,
            now_ms: u64,
            gates: PeriodicGates,
            want: Result<(), BroadcastSkip>,
        }
        let polite = BroadcastPolicy {
            periodic_channel_util_percent: Some(NODEINFO_UNKNOWN_UTIL_PERCENT),
            periodic_air_util_percent: Some(40),
            ..BroadcastPolicy::NODEINFO
        };
        let cases = [
            Case {
                name: "boot_not_due",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: false,
                now_ms: 0,
                gates: PRIMARY,
                want: Err(BroadcastSkip::NotDue),
            },
            Case {
                name: "before_interval",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS.saturating_sub(1),
                gates: PRIMARY,
                want: Err(BroadcastSkip::NotDue),
            },
            Case {
                name: "exactly_interval",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PRIMARY,
                want: Ok(()),
            },
            Case {
                name: "after_interval",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS.saturating_add(1),
                gates: PRIMARY,
                want: Ok(()),
            },
            Case {
                name: "non_primary_channel",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    channel: 1,
                    ..PRIMARY
                },
                want: Err(BroadcastSkip::Channel),
            },
            Case {
                name: "nodeinfo_ignores_high_util",
                policy: BroadcastPolicy::NODEINFO,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    channel_util_percent: 100,
                    air_util_percent: 100,
                    ..PRIMARY
                },
                want: Ok(()),
            },
            Case {
                name: "polite_channel_util_at_limit",
                policy: polite,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    channel_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT,
                    ..PRIMARY
                },
                want: Err(BroadcastSkip::ChannelUtil),
            },
            Case {
                name: "polite_channel_util_below_limit",
                policy: polite,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    channel_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT.saturating_sub(1),
                    ..PRIMARY
                },
                want: Ok(()),
            },
            Case {
                name: "air_util_at_limit",
                policy: polite,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    air_util_percent: 40,
                    ..PRIMARY
                },
                want: Err(BroadcastSkip::AirUtil),
            },
            Case {
                name: "air_util_below_limit",
                policy: polite,
                mark_broadcast: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: PeriodicGates {
                    air_util_percent: 39,
                    ..PRIMARY
                },
                want: Ok(()),
            },
        ];
        for case in cases {
            let mut b = Broadcast::new(case.policy);
            if case.mark_broadcast {
                b.mark(Instant::ZERO, true);
            }
            assert_eq!(
                b.allow_periodic(Instant::from_millis(case.now_ms), case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn mark_unicast_throttles_without_arming_interval() {
        let mut b = nodeinfo();
        b.mark(Instant::ZERO, false);
        assert_eq!(b.next_wake(), None);
        assert!(!b.due(Instant::from_millis(NODEINFO_INTERVAL_MS)));
        assert_eq!(
            b.allow_periodic(Instant::from_millis(NODEINFO_INTERVAL_MS), PRIMARY),
            Err(BroadcastSkip::NotDue)
        );
        let gates = UnicastGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            hops_used: Some(0),
            hop_limit: 3,
        };
        assert_eq!(
            b.allow_unicast(
                Instant::from_millis(NODEINFO_THROTTLE_MS.saturating_sub(1)),
                gates
            ),
            Err(BroadcastSkip::Throttle)
        );
        assert_eq!(
            b.allow_unicast(Instant::from_millis(NODEINFO_THROTTLE_MS), gates),
            Ok(())
        );
    }

    #[test]
    fn unicast_channel_util_hops_throttle() {
        struct Case {
            name: &'static str,
            last_ms: Option<u64>,
            now_ms: u64,
            gates: UnicastGates,
            want: Result<(), BroadcastSkip>,
        }
        let ok = UnicastGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            hops_used: Some(0),
            hop_limit: 3,
        };
        let cases = [
            Case {
                name: "first_unicast",
                last_ms: None,
                now_ms: 0,
                gates: ok,
                want: Ok(()),
            },
            Case {
                name: "throttle_inside_window",
                last_ms: Some(0),
                now_ms: NODEINFO_THROTTLE_MS.saturating_sub(1),
                gates: ok,
                want: Err(BroadcastSkip::Throttle),
            },
            Case {
                name: "throttle_at_window",
                last_ms: Some(0),
                now_ms: NODEINFO_THROTTLE_MS,
                gates: ok,
                want: Ok(()),
            },
            Case {
                name: "non_primary_channel",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates { channel: 1, ..ok },
                want: Err(BroadcastSkip::Channel),
            },
            Case {
                name: "util_at_polite_limit",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates {
                    channel_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT,
                    ..ok
                },
                want: Err(BroadcastSkip::ChannelUtil),
            },
            Case {
                name: "util_below_polite_limit",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates {
                    channel_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT.saturating_sub(1),
                    ..ok
                },
                want: Ok(()),
            },
            Case {
                name: "hops_over_limit_plus_slack",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates {
                    hops_used: Some(6),
                    hop_limit: 3,
                    ..ok
                },
                want: Err(BroadcastSkip::Hops),
            },
            Case {
                name: "hops_at_limit_plus_slack",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates {
                    hops_used: Some(5),
                    hop_limit: 3,
                    ..ok
                },
                want: Ok(()),
            },
            Case {
                name: "unknown_hops_allowed",
                last_ms: None,
                now_ms: 0,
                gates: UnicastGates {
                    hops_used: None,
                    hop_limit: 3,
                    ..ok
                },
                want: Ok(()),
            },
        ];
        for case in cases {
            let mut b = nodeinfo();
            if let Some(ms) = case.last_ms {
                b.mark(Instant::from_millis(ms), false);
            }
            assert_eq!(
                b.allow_unicast(Instant::from_millis(case.now_ms), case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn util_ok_matches_stock_strict_less_than() {
        struct Case {
            name: &'static str,
            util: u8,
            limit: u8,
            want: bool,
        }
        let cases = [
            Case {
                name: "polite_below",
                util: 24,
                limit: 25,
                want: true,
            },
            Case {
                name: "polite_at",
                util: 25,
                limit: 25,
                want: false,
            },
            Case {
                name: "max_below",
                util: 39,
                limit: 40,
                want: true,
            },
            Case {
                name: "max_at",
                util: 40,
                limit: 40,
                want: false,
            },
            Case {
                name: "zero",
                util: 0,
                limit: 25,
                want: true,
            },
        ];
        for case in cases {
            assert_eq!(util_ok(case.util, case.limit), case.want, "{}", case.name);
        }
    }

    #[test]
    fn hop_slack_none_skips_hops_gate() {
        let policy = BroadcastPolicy {
            hop_slack: None,
            ..BroadcastPolicy::NODEINFO
        };
        let mut b = Broadcast::new(policy);
        let gates = UnicastGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            hops_used: Some(7),
            hop_limit: 3,
        };
        assert_eq!(b.allow_unicast(Instant::ZERO, gates), Ok(()));
        b.mark(Instant::ZERO, true);
        assert_eq!(
            b.next_wake(),
            Some(Instant::from_millis(NODEINFO_INTERVAL_MS))
        );
    }
}
