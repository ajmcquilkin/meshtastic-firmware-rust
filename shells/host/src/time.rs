// SPDX-License-Identifier: MIT OR Apache-2.0
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mesh_node::{TimeQuality, TimeSource, UnixMillis};

pub const HOST_NTP_STRATUM: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostTime {
    quality: TimeQuality,
}

impl HostTime {
    pub const fn new() -> Self {
        Self::with_quality(TimeQuality::Ntp {
            stratum: HOST_NTP_STRATUM,
        })
    }

    pub const fn with_quality(quality: TimeQuality) -> Self {
        Self { quality }
    }
}

impl Default for HostTime {
    fn default() -> Self {
        Self::new()
    }
}

impl TimeSource for HostTime {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(unix_from_duration)
            .map(|unix| (unix, self.quality))
    }
}

fn unix_from_duration(d: Duration) -> Option<UnixMillis> {
    u64::try_from(d.as_millis())
        .ok()
        .map(UnixMillis::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_node::CoarseTime;

    #[test]
    fn unix_from_duration_table() {
        struct Case {
            name: &'static str,
            duration: Duration,
            want: Option<UnixMillis>,
        }
        let cases = [
            Case {
                name: "zero",
                duration: Duration::from_millis(0),
                want: Some(UnixMillis::EPOCH),
            },
            Case {
                name: "millis",
                duration: Duration::from_millis(1_700_000_000_123),
                want: Some(UnixMillis::from_millis(1_700_000_000_123)),
            },
            Case {
                name: "secs",
                duration: Duration::from_secs(1),
                want: Some(UnixMillis::from_millis(1_000)),
            },
            Case {
                name: "overflow_u64",
                duration: Duration::from_secs(u64::MAX),
                want: None,
            },
        ];
        for case in cases {
            assert_eq!(
                unix_from_duration(case.duration),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn host_time_quality_table() {
        struct Case {
            name: &'static str,
            time: HostTime,
            want_quality: TimeQuality,
            want_precise: Result<(), CoarseTime>,
        }
        let cases = [
            Case {
                name: "default_ntp",
                time: HostTime::new(),
                want_quality: TimeQuality::Ntp {
                    stratum: HOST_NTP_STRATUM,
                },
                want_precise: Ok(()),
            },
            Case {
                name: "gps",
                time: HostTime::with_quality(TimeQuality::Gps),
                want_quality: TimeQuality::Gps,
                want_precise: Ok(()),
            },
            Case {
                name: "client_set",
                time: HostTime::with_quality(TimeQuality::ClientSet),
                want_quality: TimeQuality::ClientSet,
                want_precise: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
            Case {
                name: "mesh",
                time: HostTime::with_quality(TimeQuality::Mesh),
                want_quality: TimeQuality::Mesh,
                want_precise: Err(CoarseTime::Quality(TimeQuality::Mesh)),
            },
            Case {
                name: "none",
                time: HostTime::with_quality(TimeQuality::None),
                want_quality: TimeQuality::None,
                want_precise: Err(CoarseTime::Quality(TimeQuality::None)),
            },
        ];
        for case in cases {
            assert_eq!(
                (
                    case.time.now_unix().map(|(_, q)| q),
                    case.time.require_precise().map(|_| ()),
                ),
                (Some(case.want_quality), case.want_precise),
                "{}",
                case.name
            );
        }
        assert_eq!(HostTime::default(), HostTime::new());
    }
}
