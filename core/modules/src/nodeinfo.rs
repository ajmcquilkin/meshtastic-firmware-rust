// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{DecodeError, EncodeError, Owner, PortNum, decode_user_public_key, encode_user};
use mesh_router::Instant;
use mesh_wire::{Destination, NodeNum};

use crate::broadcast::{Broadcast, BroadcastPolicy, PeriodicGates, UnicastGates};
use crate::port::{PortEvent, PortGates, PortModule, PortTx};

pub struct NodeInfo {
    num: NodeNum,
    owner: Owner,
    broadcast: Broadcast,
}

impl NodeInfo {
    pub const fn new(num: NodeNum) -> Self {
        Self {
            num,
            owner: Owner::EMPTY,
            broadcast: Broadcast::new(BroadcastPolicy::NODEINFO),
        }
    }

    pub fn set_owner(&mut self, owner: Owner) {
        self.owner = owner;
    }

    pub const fn owner(&self) -> Owner {
        self.owner
    }

    pub fn set_interval_ms(&mut self, interval_ms: u64) {
        self.broadcast.set_interval_ms(if interval_ms == 0 {
            BroadcastPolicy::NODEINFO.interval_ms
        } else {
            interval_ms
        });
    }
}

impl PortModule for NodeInfo {
    type Decoded = [u8; 32];

    fn portnum(&self) -> PortNum {
        PortNum::NODEINFO_APP
    }

    fn encode(&self, buf: &mut [u8]) -> Result<usize, EncodeError> {
        encode_user(self.num.get(), self.owner, buf)
    }

    fn decode(payload: &[u8]) -> Result<Self::Decoded, DecodeError> {
        decode_user_public_key(payload)
    }

    fn handle(&mut self, now: Instant, event: PortEvent, gates: PortGates) -> Option<PortTx> {
        match event {
            PortEvent::Boot => Some(PortTx {
                dest: Destination::BROADCAST,
                want_response: false,
            }),
            PortEvent::Tick => self
                .broadcast
                .allow_periodic(
                    now,
                    PeriodicGates {
                        channel: gates.channel,
                        channel_util_percent: gates.channel_util_percent,
                        air_util_percent: gates.air_util_percent,
                    },
                )
                .ok()
                .map(|_| PortTx {
                    dest: Destination::BROADCAST,
                    want_response: false,
                }),
            PortEvent::Unknown { from } => self
                .broadcast
                .allow_unicast(
                    now,
                    UnicastGates {
                        channel: gates.channel,
                        channel_util_percent: gates.channel_util_percent,
                        hops_used: gates.hops_used,
                        hop_limit: gates.hop_limit,
                    },
                )
                .ok()
                .map(|_| PortTx {
                    dest: Destination::from(from),
                    want_response: true,
                }),
        }
    }

    fn next_wake(&self) -> Option<Instant> {
        self.broadcast.next_wake()
    }

    fn mark(&mut self, now: Instant, dest_broadcast: bool) {
        self.broadcast.mark(now, dest_broadcast);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broadcast::{
        NODEINFO_INTERVAL_MS, NODEINFO_THROTTLE_MS, NODEINFO_UNKNOWN_HOP_SLACK,
        NODEINFO_UNKNOWN_UTIL_PERCENT, PRIMARY_CHANNEL,
    };

    fn num() -> NodeNum {
        NodeNum::new(2).expect("node")
    }

    fn peer() -> NodeNum {
        NodeNum::new(9).expect("peer")
    }

    fn quiet() -> PortGates {
        PortGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            air_util_percent: 0,
            hop_limit: 3,
            hops_used: Some(0),
        }
    }

    #[test]
    fn encode_decode_round_trip_public_key() {
        let mut info = NodeInfo::new(num());
        let owner = Owner::from_bytes(b"ab", b"Ada", &[0x42; 32]).expect("owner");
        info.set_owner(owner);
        assert_eq!(info.owner(), owner);
        assert_eq!(info.portnum(), PortNum::NODEINFO_APP);
        let mut got = [0u8; 128];
        let mut want = [0u8; 128];
        let n = info.encode(&mut got).expect("encode");
        let wn = encode_user(num().get(), owner, &mut want).expect("want");
        assert_eq!(got.get(..n), want.get(..wn));
        assert_eq!(
            NodeInfo::decode(got.get(..n).expect("payload")).expect("decode"),
            [0x42; 32]
        );
    }

    #[test]
    fn handle_boot_tick_unknown() {
        struct Case {
            name: &'static str,
            event: PortEvent,
            after_boot_mark: bool,
            now_ms: u64,
            gates: PortGates,
            want: Option<PortTx>,
        }
        let bcast = PortTx {
            dest: Destination::BROADCAST,
            want_response: false,
        };
        let uni = PortTx {
            dest: Destination::from(peer()),
            want_response: true,
        };
        let cases = [
            Case {
                name: "boot_always",
                event: PortEvent::Boot,
                after_boot_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "tick_not_due",
                event: PortEvent::Tick,
                after_boot_mark: true,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_at_interval",
                event: PortEvent::Tick,
                after_boot_mark: true,
                now_ms: NODEINFO_INTERVAL_MS,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "unknown_unicast",
                event: PortEvent::Unknown { from: peer() },
                after_boot_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: Some(uni),
            },
            Case {
                name: "unknown_throttled_after_mark",
                event: PortEvent::Unknown { from: peer() },
                after_boot_mark: true,
                now_ms: NODEINFO_THROTTLE_MS.saturating_sub(1),
                gates: quiet(),
                want: None,
            },
            Case {
                name: "unknown_hops",
                event: PortEvent::Unknown { from: peer() },
                after_boot_mark: false,
                now_ms: 0,
                gates: PortGates {
                    hops_used: Some(
                        3u8.saturating_add(NODEINFO_UNKNOWN_HOP_SLACK)
                            .saturating_add(1),
                    ),
                    ..quiet()
                },
                want: None,
            },
            Case {
                name: "unknown_util",
                event: PortEvent::Unknown { from: peer() },
                after_boot_mark: false,
                now_ms: 0,
                gates: PortGates {
                    channel_util_percent: NODEINFO_UNKNOWN_UTIL_PERCENT,
                    ..quiet()
                },
                want: None,
            },
        ];
        for case in cases {
            let mut info = NodeInfo::new(num());
            if case.after_boot_mark {
                info.mark(Instant::ZERO, true);
            }
            assert_eq!(
                info.handle(Instant::from_millis(case.now_ms), case.event, case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn mark_broadcast_arms_wake() {
        let mut info = NodeInfo::new(num());
        assert_eq!(info.next_wake(), None);
        info.mark(Instant::ZERO, false);
        assert_eq!(info.next_wake(), None);
        info.mark(Instant::ZERO, true);
        assert_eq!(
            info.next_wake(),
            Some(Instant::from_millis(NODEINFO_INTERVAL_MS))
        );
        info.set_interval_ms(15_000);
        info.mark(Instant::ZERO, true);
        assert_eq!(info.next_wake(), Some(Instant::from_millis(15_000)));
        info.set_interval_ms(0);
        info.mark(Instant::ZERO, true);
        assert_eq!(
            info.next_wake(),
            Some(Instant::from_millis(NODEINFO_INTERVAL_MS))
        );
    }
}
