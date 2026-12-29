// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

use crate::{DecodeError, EncodeError, encode_pb, map_decode};

/// Stock 2.7.26 `DeviceTelemetry.cpp:19` `MAGIC_USB_BATTERY_LEVEL`.
pub const USB_BATTERY_LEVEL: u32 = 101;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceMetrics {
    pub battery_level: u32,
    pub voltage_mv: u32,
    pub channel_utilization_percent: u8,
    pub air_util_tx_percent: u8,
    pub uptime_seconds: u32,
}

impl DeviceMetrics {
    pub const EMPTY: Self = Self {
        battery_level: 0,
        voltage_mv: 0,
        channel_utilization_percent: 0,
        air_util_tx_percent: 0,
        uptime_seconds: 0,
    };
}

pub fn encode_device_metrics(metrics: DeviceMetrics, out: &mut [u8]) -> Result<usize, EncodeError> {
    encode_pb(
        &pb::Telemetry {
            time: 0,
            variant: Some(pb::Telemetry_::Variant::DeviceMetrics(pb::DeviceMetrics {
                battery_level: Some(metrics.battery_level),
                voltage: Some(mv_to_volts(metrics.voltage_mv)),
                channel_utilization: Some(f32::from(metrics.channel_utilization_percent)),
                air_util_tx: Some(f32::from(metrics.air_util_tx_percent)),
                uptime_seconds: Some(metrics.uptime_seconds),
            })),
        },
        out,
    )
}

pub fn decode_device_metrics(bytes: &[u8]) -> Result<DeviceMetrics, DecodeError> {
    let mut msg = pb::Telemetry::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    match msg.variant {
        Some(pb::Telemetry_::Variant::DeviceMetrics(m)) => Ok(DeviceMetrics {
            battery_level: m.battery_level.unwrap_or(0),
            voltage_mv: volts_to_mv(m.voltage.unwrap_or(0.0)),
            channel_utilization_percent: percent_u8(m.channel_utilization.unwrap_or(0.0)),
            air_util_tx_percent: percent_u8(m.air_util_tx.unwrap_or(0.0)),
            uptime_seconds: m.uptime_seconds.unwrap_or(0),
        }),
        _ => Err(DecodeError::BadWireType),
    }
}

fn mv_to_volts(mv: u32) -> f32 {
    (mv as f32) / 1000.0
}

fn volts_to_mv(volts: f32) -> u32 {
    if !volts.is_finite() || volts <= 0.0 {
        return 0;
    }
    (volts * 1000.0 + 0.5) as u32
}

fn percent_u8(percent: f32) -> u8 {
    if !percent.is_finite() || percent <= 0.0 {
        return 0;
    }
    let rounded = percent + 0.5;
    if rounded >= 100.0 { 100 } else { rounded as u8 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// nanopb/protobuf: `Telemetry.device_metrics` with battery 101, 3.7 V, 12% util, 1% TX, 60 s.
    const GOLDEN_DEVICE_METRICS: &[u8] = &[
        0x12, 0x13, 0x08, 0x65, 0x15, 0xCD, 0xCC, 0x6C, 0x40, 0x1D, 0x00, 0x00, 0x40, 0x41, 0x25,
        0x00, 0x00, 0x80, 0x3F, 0x28, 0x3C,
    ];

    fn sample() -> DeviceMetrics {
        DeviceMetrics {
            battery_level: USB_BATTERY_LEVEL,
            voltage_mv: 3700,
            channel_utilization_percent: 12,
            air_util_tx_percent: 1,
            uptime_seconds: 60,
        }
    }

    #[test]
    fn golden_device_metrics_round_trip() {
        let want = sample();
        assert_eq!(
            decode_device_metrics(GOLDEN_DEVICE_METRICS).expect("decode"),
            want
        );
        let mut buf = [0u8; 64];
        let n = encode_device_metrics(want, &mut buf).expect("encode");
        assert_eq!(buf.get(..n).expect("slice"), GOLDEN_DEVICE_METRICS);
        assert_eq!(
            decode_device_metrics(buf.get(..n).expect("slice")).expect("rt"),
            want
        );
    }

    #[test]
    fn encode_decode_table() {
        struct Case {
            name: &'static str,
            metrics: DeviceMetrics,
        }
        let cases = [
            Case {
                name: "empty",
                metrics: DeviceMetrics::EMPTY,
            },
            Case {
                name: "usb_plugged",
                metrics: DeviceMetrics {
                    battery_level: USB_BATTERY_LEVEL,
                    voltage_mv: 5000,
                    channel_utilization_percent: 0,
                    air_util_tx_percent: 0,
                    uptime_seconds: 0,
                },
            },
            Case {
                name: "lipo_mid",
                metrics: sample(),
            },
            Case {
                name: "max_util",
                metrics: DeviceMetrics {
                    battery_level: 42,
                    voltage_mv: 4200,
                    channel_utilization_percent: 100,
                    air_util_tx_percent: 40,
                    uptime_seconds: u32::MAX,
                },
            },
        ];
        for case in cases {
            let mut buf = [0u8; 64];
            let n = encode_device_metrics(case.metrics, &mut buf).expect(case.name);
            assert_eq!(
                decode_device_metrics(buf.get(..n).expect(case.name)).expect(case.name),
                case.metrics,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn decode_rejects_truncated_and_non_device() {
        struct Case {
            name: &'static str,
            bytes: &'static [u8],
            want: Result<DeviceMetrics, DecodeError>,
        }
        let cases = [
            Case {
                name: "empty",
                bytes: &[],
                want: Err(DecodeError::BadWireType),
            },
            Case {
                name: "truncated_len",
                bytes: &[0x12, 0x13, 0x08],
                want: Err(DecodeError::Truncated),
            },
            Case {
                name: "environment_tag",
                bytes: &[0x1A, 0x00],
                want: Err(DecodeError::BadWireType),
            },
        ];
        for case in cases {
            assert_eq!(
                decode_device_metrics(case.bytes),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
