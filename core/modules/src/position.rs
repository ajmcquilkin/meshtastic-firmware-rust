// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{
    DecodeError, DecodedPosition, EncodeError, PortNum, SavedPosition, decode_position,
    encode_position,
};
use mesh_router::Instant;
use mesh_wire::Destination;

use crate::broadcast::{
    Broadcast, BroadcastPolicy, BroadcastSkip, POSITION_RETRY_MS, PeriodicGates,
};
use crate::port::{PortEvent, PortGates, PortModule, PortTx};

pub trait PositionSource {
    fn snapshot(&self) -> Option<SavedPosition>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedPosition {
    saved: Option<SavedPosition>,
}

impl FixedPosition {
    pub const EMPTY: Self = Self { saved: None };

    pub const fn get(self) -> Option<SavedPosition> {
        self.saved
    }

    pub fn set(&mut self, saved: Option<SavedPosition>) {
        self.saved = saved;
    }
}

impl PositionSource for FixedPosition {
    fn snapshot(&self) -> Option<SavedPosition> {
        self.saved
    }
}

pub struct Position {
    source: FixedPosition,
    broadcast: Broadcast,
}

impl Position {
    pub const fn new() -> Self {
        Self {
            source: FixedPosition::EMPTY,
            broadcast: Broadcast::new(BroadcastPolicy::POSITION),
        }
    }

    pub fn set_saved(&mut self, saved: Option<SavedPosition>) {
        self.source.set(saved);
        if self.can_send() {
            if self.broadcast.next_wake().is_none() {
                self.broadcast.arm(Instant::ZERO);
            }
        } else {
            self.broadcast.disarm();
        }
    }

    pub const fn saved(&self) -> Option<SavedPosition> {
        self.source.get()
    }

    pub fn set_interval_ms(&mut self, interval_ms: u64) {
        self.broadcast.set_interval_ms(if interval_ms == 0 {
            BroadcastPolicy::POSITION.interval_ms
        } else {
            interval_ms
        });
    }

    fn can_send(&self) -> bool {
        self.source.snapshot().is_some_and(SavedPosition::can_send)
    }

    fn periodic_tx(&self, now: Instant, gates: PortGates) -> Result<PortTx, BroadcastSkip> {
        if !self.can_send() {
            return Err(BroadcastSkip::NotDue);
        }
        self.broadcast
            .allow_periodic(
                now,
                PeriodicGates {
                    channel: gates.channel,
                    channel_util_percent: gates.channel_util_percent,
                    air_util_percent: gates.air_util_percent,
                },
            )
            .map(|_| PortTx {
                dest: Destination::BROADCAST,
                want_response: false,
            })
    }
}

impl Default for Position {
    fn default() -> Self {
        Self::new()
    }
}

impl PortModule for Position {
    type Decoded = DecodedPosition;

    fn portnum(&self) -> PortNum {
        PortNum::POSITION_APP
    }

    fn encode(&self, buf: &mut [u8]) -> Result<usize, EncodeError> {
        let pos = self.source.snapshot().ok_or(EncodeError::PayloadTooLong)?;
        encode_position(pos, buf)
    }

    fn decode(payload: &[u8]) -> Result<Self::Decoded, DecodeError> {
        decode_position(payload)
    }

    fn handle(&mut self, now: Instant, event: PortEvent, gates: PortGates) -> Option<PortTx> {
        match event {
            PortEvent::Boot => {
                if self.can_send() {
                    self.broadcast.arm(now);
                }
                None
            }
            PortEvent::Tick => match self.periodic_tx(now, gates) {
                Ok(tx) => Some(tx),
                Err(BroadcastSkip::ChannelUtil | BroadcastSkip::AirUtil) => {
                    self.broadcast
                        .arm(now.saturating_add_millis(POSITION_RETRY_MS));
                    None
                }
                Err(_) => None,
            },
            PortEvent::Unknown { .. } => None,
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
    use crate::broadcast::{POSITION_INTERVAL_MS, POSITION_UTIL_PERCENT, PRIMARY_CHANNEL};
    use mesh_data::{LocSource, apply_precision};

    fn quiet() -> PortGates {
        PortGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            air_util_percent: 0,
            hop_limit: 3,
            hops_used: Some(0),
        }
    }

    fn sf() -> SavedPosition {
        SavedPosition {
            latitude_i: 375_118_047,
            longitude_i: -1_220_800_000,
            altitude: None,
            precision_bits: 13,
            location_source: LocSource::MANUAL,
        }
    }

    #[test]
    fn encode_decode_applies_precision() {
        let mut pos = Position::new();
        pos.set_saved(Some(sf()));
        assert_eq!(pos.portnum(), PortNum::POSITION_APP);
        assert_eq!(pos.saved(), Some(sf()));
        let mut got = [0u8; 64];
        let n = pos.encode(&mut got).expect("encode");
        let want = apply_precision(sf()).expect("prec");
        assert_eq!(
            Position::decode(got.get(..n).expect("payload")).expect("decode"),
            DecodedPosition {
                latitude_i: Some(want.latitude_i),
                longitude_i: Some(want.longitude_i),
                altitude: None,
                precision_bits: 13,
                location_source: LocSource::MANUAL,
            }
        );
    }

    #[test]
    fn handle_interval_and_gates() {
        struct Case {
            name: &'static str,
            saved: Option<SavedPosition>,
            event: PortEvent,
            after_mark: bool,
            now_ms: u64,
            gates: PortGates,
            want: Option<PortTx>,
        }
        let bcast = PortTx {
            dest: Destination::BROADCAST,
            want_response: false,
        };
        let zero = SavedPosition {
            latitude_i: 0,
            longitude_i: 0,
            ..sf()
        };
        let stripped = SavedPosition {
            precision_bits: 0,
            ..sf()
        };
        let cases = [
            Case {
                name: "boot_arms_no_tx",
                saved: Some(sf()),
                event: PortEvent::Boot,
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_first_send",
                saved: Some(sf()),
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "tick_not_due",
                saved: Some(sf()),
                event: PortEvent::Tick,
                after_mark: true,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_at_interval",
                saved: Some(sf()),
                event: PortEvent::Tick,
                after_mark: true,
                now_ms: POSITION_INTERVAL_MS,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "util_at_polite_limit",
                saved: Some(sf()),
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: PortGates {
                    channel_util_percent: POSITION_UTIL_PERCENT,
                    ..quiet()
                },
                want: None,
            },
            Case {
                name: "util_below_polite_limit",
                saved: Some(sf()),
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: PortGates {
                    channel_util_percent: POSITION_UTIL_PERCENT.saturating_sub(1),
                    ..quiet()
                },
                want: Some(bcast),
            },
            Case {
                name: "no_fix",
                saved: None,
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "zero_lat_lon",
                saved: Some(zero),
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "precision_zero",
                saved: Some(stripped),
                event: PortEvent::Tick,
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "unknown_ignored",
                saved: Some(sf()),
                event: PortEvent::Unknown {
                    from: mesh_wire::NodeNum::new(9).expect("peer"),
                },
                after_mark: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
        ];
        for case in cases {
            let mut pos = Position::new();
            pos.set_saved(case.saved);
            if case.after_mark {
                pos.mark(Instant::ZERO, true);
            } else if case.saved.is_some_and(SavedPosition::can_send)
                && matches!(case.event, PortEvent::Tick)
            {
                pos.handle(Instant::ZERO, PortEvent::Boot, quiet());
            }
            assert_eq!(
                pos.handle(Instant::from_millis(case.now_ms), case.event, case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn mark_broadcast_arms_interval() {
        let mut pos = Position::new();
        pos.set_saved(Some(sf()));
        pos.handle(Instant::ZERO, PortEvent::Boot, quiet());
        assert_eq!(pos.next_wake(), Some(Instant::ZERO));
        pos.mark(Instant::ZERO, true);
        assert_eq!(
            pos.next_wake(),
            Some(Instant::from_millis(POSITION_INTERVAL_MS))
        );
        pos.set_interval_ms(10_000);
        pos.mark(Instant::ZERO, true);
        assert_eq!(pos.next_wake(), Some(Instant::from_millis(10_000)));
        pos.set_interval_ms(0);
        pos.mark(Instant::ZERO, true);
        assert_eq!(
            pos.next_wake(),
            Some(Instant::from_millis(POSITION_INTERVAL_MS))
        );
    }

    #[test]
    fn util_defer_uses_runonce_interval() {
        let mut pos = Position::new();
        pos.set_saved(Some(sf()));
        pos.handle(Instant::ZERO, PortEvent::Boot, quiet());
        let busy = PortGates {
            channel_util_percent: POSITION_UTIL_PERCENT,
            ..quiet()
        };
        assert_eq!(pos.handle(Instant::ZERO, PortEvent::Tick, busy), None);
        assert_eq!(
            pos.next_wake(),
            Some(Instant::from_millis(POSITION_RETRY_MS))
        );
    }
}
