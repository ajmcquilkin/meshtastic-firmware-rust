// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{
    DecodeError, DeviceMetrics, EncodeError, PortNum, TelemetryConfig, decode_device_metrics,
    encode_device_metrics,
};
use mesh_router::Instant;
use mesh_wire::Destination;

use crate::broadcast::{Broadcast, BroadcastPolicy, BroadcastSkip, PRIMARY_CHANNEL, PeriodicGates};
use crate::port::{PortEvent, PortGates, PortModule, PortTx};

/// Stock 2.7.26 `Default.h:18` `default_telemetry_broadcast_interval_secs` CLIENT `60 * 60`.
pub const TELEMETRY_INTERVAL_MS: u64 = 3_600_000;
/// Stock 2.7.26 `MeshModule.h:12` `MESHMODULE_MIN_BROADCAST_DELAY_MS`.
pub const TELEMETRY_START_DELAY_MS: u64 = 30_000;
/// Stock 2.7.26 `airtime.h:71` `polite_channel_util_percent`.
pub const TELEMETRY_POLITE_UTIL_PERCENT: u8 = 25;

impl BroadcastPolicy {
    pub const TELEMETRY: Self = Self {
        interval_ms: TELEMETRY_INTERVAL_MS,
        throttle_ms: 0,
        channel: PRIMARY_CHANNEL,
        unicast_util_percent: TELEMETRY_POLITE_UTIL_PERCENT,
        hop_slack: None,
        periodic_channel_util_percent: Some(TELEMETRY_POLITE_UTIL_PERCENT),
        periodic_air_util_percent: None,
        unarmed_is_due: false,
    };
}

pub struct DeviceTelemetry {
    enabled: bool,
    metrics: DeviceMetrics,
    broadcast: Broadcast,
}

impl DeviceTelemetry {
    pub const fn new() -> Self {
        Self {
            enabled: true,
            metrics: DeviceMetrics::EMPTY,
            broadcast: Broadcast::new(BroadcastPolicy::TELEMETRY),
        }
    }

    pub fn set_config(&mut self, now: Instant, cfg: TelemetryConfig) {
        self.enabled = cfg.enabled;
        let interval_ms = interval_ms(cfg.device_update_interval_secs);
        self.broadcast.set_interval_ms(interval_ms);
        if !self.enabled {
            self.broadcast.clear_next();
        } else if self.broadcast.next_wake().is_none() {
            self.broadcast
                .arm(now.saturating_add_millis(TELEMETRY_START_DELAY_MS));
        }
    }

    pub fn set_metrics(&mut self, metrics: DeviceMetrics) {
        self.metrics = metrics;
    }

    pub const fn metrics(&self) -> DeviceMetrics {
        self.metrics
    }
}

impl Default for DeviceTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl PortModule for DeviceTelemetry {
    type Decoded = DeviceMetrics;

    fn portnum(&self) -> PortNum {
        PortNum::TELEMETRY_APP
    }

    fn encode(&self, buf: &mut [u8]) -> Result<usize, EncodeError> {
        encode_device_metrics(self.metrics, buf)
    }

    fn decode(payload: &[u8]) -> Result<Self::Decoded, DecodeError> {
        decode_device_metrics(payload)
    }

    fn handle(&mut self, now: Instant, event: PortEvent, gates: PortGates) -> Option<PortTx> {
        if !self.enabled {
            return None;
        }
        match event {
            PortEvent::Boot => {
                self.broadcast
                    .arm(now.saturating_add_millis(TELEMETRY_START_DELAY_MS));
                None
            }
            PortEvent::Tick => match self.broadcast.allow_periodic(
                now,
                PeriodicGates {
                    channel: gates.channel,
                    channel_util_percent: gates.channel_util_percent,
                    air_util_percent: gates.air_util_percent,
                },
            ) {
                Ok(()) => Some(PortTx {
                    dest: Destination::BROADCAST,
                    want_response: false,
                }),
                Err(BroadcastSkip::ChannelUtil | BroadcastSkip::AirUtil) => {
                    self.broadcast.defer_util(now);
                    None
                }
                Err(_) => None,
            },
            PortEvent::Unknown { .. } => None,
        }
    }

    fn next_wake(&self) -> Option<Instant> {
        if self.enabled {
            self.broadcast.next_wake()
        } else {
            None
        }
    }

    fn mark(&mut self, now: Instant, dest_broadcast: bool) {
        self.broadcast.mark(now, dest_broadcast);
    }
}

fn interval_ms(configured_secs: u32) -> u64 {
    if configured_secs == 0 {
        TELEMETRY_INTERVAL_MS
    } else {
        u64::from(configured_secs).saturating_mul(1_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_data::USB_BATTERY_LEVEL;

    fn quiet() -> PortGates {
        PortGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            air_util_percent: 0,
            hop_limit: 3,
            hops_used: Some(0),
        }
    }

    fn sample_metrics() -> DeviceMetrics {
        DeviceMetrics {
            battery_level: USB_BATTERY_LEVEL,
            voltage_mv: 3700,
            channel_utilization_percent: 12,
            air_util_tx_percent: 1,
            uptime_seconds: 60,
        }
    }

    #[test]
    fn policy_matches_stock_constants() {
        assert_eq!(
            BroadcastPolicy::TELEMETRY,
            BroadcastPolicy {
                interval_ms: TELEMETRY_INTERVAL_MS,
                throttle_ms: 0,
                channel: PRIMARY_CHANNEL,
                unicast_util_percent: TELEMETRY_POLITE_UTIL_PERCENT,
                hop_slack: None,
                periodic_channel_util_percent: Some(TELEMETRY_POLITE_UTIL_PERCENT),
                periodic_air_util_percent: None,
                unarmed_is_due: false,
            }
        );
    }

    #[test]
    fn encode_decode_round_trip() {
        let mut tel = DeviceTelemetry::new();
        let want = sample_metrics();
        tel.set_metrics(want);
        assert_eq!(tel.portnum(), PortNum::TELEMETRY_APP);
        assert_eq!(tel.metrics(), want);
        let mut buf = [0u8; 64];
        let n = tel.encode(&mut buf).expect("encode");
        assert_eq!(
            DeviceTelemetry::decode(buf.get(..n).expect("payload")).expect("decode"),
            want
        );
    }

    #[test]
    fn handle_boot_tick_gates_and_config() {
        struct Case {
            name: &'static str,
            cfg: Option<TelemetryConfig>,
            event: PortEvent,
            mark_first: bool,
            now_ms: u64,
            gates: PortGates,
            want: Option<PortTx>,
        }
        let bcast = PortTx {
            dest: Destination::BROADCAST,
            want_response: false,
        };
        let cases = [
            Case {
                name: "boot_arms_no_tx",
                cfg: None,
                event: PortEvent::Boot,
                mark_first: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_before_start_delay",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: false,
                now_ms: TELEMETRY_START_DELAY_MS.saturating_sub(1),
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_at_start_delay",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: false,
                now_ms: TELEMETRY_START_DELAY_MS,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "tick_after_mark_before_interval",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: true,
                now_ms: TELEMETRY_INTERVAL_MS.saturating_sub(1),
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_at_interval",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: true,
                now_ms: TELEMETRY_INTERVAL_MS,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "polite_util_at_limit",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: false,
                now_ms: TELEMETRY_START_DELAY_MS,
                gates: PortGates {
                    channel_util_percent: TELEMETRY_POLITE_UTIL_PERCENT,
                    ..quiet()
                },
                want: None,
            },
            Case {
                name: "polite_util_below_limit",
                cfg: None,
                event: PortEvent::Tick,
                mark_first: false,
                now_ms: TELEMETRY_START_DELAY_MS,
                gates: PortGates {
                    channel_util_percent: TELEMETRY_POLITE_UTIL_PERCENT.saturating_sub(1),
                    ..quiet()
                },
                want: Some(bcast),
            },
            Case {
                name: "disabled",
                cfg: Some(TelemetryConfig {
                    enabled: false,
                    device_update_interval_secs: 0,
                }),
                event: PortEvent::Tick,
                mark_first: false,
                now_ms: TELEMETRY_START_DELAY_MS,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "unknown_is_not_unicast",
                cfg: None,
                event: PortEvent::Unknown {
                    from: mesh_wire::NodeNum::new(9).expect("peer"),
                },
                mark_first: false,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
        ];
        for case in cases {
            let mut tel = DeviceTelemetry::new();
            tel.handle(Instant::ZERO, PortEvent::Boot, quiet());
            if let Some(cfg) = case.cfg {
                tel.set_config(Instant::ZERO, cfg);
            }
            if case.mark_first {
                tel.mark(Instant::ZERO, true);
            }
            assert_eq!(
                tel.handle(Instant::from_millis(case.now_ms), case.event, case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn configured_interval_and_wake() {
        let mut tel = DeviceTelemetry::new();
        assert_eq!(tel.next_wake(), None);
        tel.handle(Instant::ZERO, PortEvent::Boot, quiet());
        assert_eq!(
            tel.next_wake(),
            Some(Instant::from_millis(TELEMETRY_START_DELAY_MS))
        );
        tel.mark(Instant::from_millis(TELEMETRY_START_DELAY_MS), true);
        assert_eq!(
            tel.next_wake(),
            Some(Instant::from_millis(
                TELEMETRY_START_DELAY_MS.saturating_add(TELEMETRY_INTERVAL_MS)
            ))
        );
        tel.set_config(
            Instant::from_millis(TELEMETRY_START_DELAY_MS),
            TelemetryConfig {
                enabled: true,
                device_update_interval_secs: 90,
            },
        );
        tel.mark(Instant::from_millis(TELEMETRY_START_DELAY_MS), true);
        assert_eq!(
            tel.next_wake(),
            Some(Instant::from_millis(
                TELEMETRY_START_DELAY_MS.saturating_add(90_000)
            ))
        );
        tel.set_config(
            Instant::ZERO,
            TelemetryConfig {
                enabled: false,
                device_update_interval_secs: 90,
            },
        );
        assert_eq!(tel.next_wake(), None);
        assert_eq!(interval_ms(0), TELEMETRY_INTERVAL_MS);
        assert_eq!(interval_ms(60), 60_000);
    }
}
