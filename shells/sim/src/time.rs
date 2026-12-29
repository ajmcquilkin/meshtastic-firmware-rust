// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_node::{TimeQuality, TimeSource, UnixMillis};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimTime {
    unix: Option<UnixMillis>,
    quality: TimeQuality,
    error_ms: i64,
}

impl SimTime {
    pub const fn missing() -> Self {
        Self {
            unix: None,
            quality: TimeQuality::None,
            error_ms: 0,
        }
    }

    pub const fn new(unix: UnixMillis, quality: TimeQuality) -> Self {
        Self {
            unix: Some(unix),
            quality,
            error_ms: 0,
        }
    }

    pub const fn with_error_ms(self, error_ms: i64) -> Self {
        Self { error_ms, ..self }
    }

    pub fn set_error_ms(&mut self, error_ms: i64) {
        self.error_ms = error_ms;
    }

    pub fn set_unix(&mut self, unix: Option<UnixMillis>) {
        self.unix = unix;
    }

    pub fn set_quality(&mut self, quality: TimeQuality) {
        self.quality = quality;
    }

    pub const fn error_ms(self) -> i64 {
        self.error_ms
    }
}

impl Default for SimTime {
    fn default() -> Self {
        Self::missing()
    }
}

impl TimeSource for SimTime {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        self.unix.map(|unix| {
            (
                unix.saturating_add_signed_millis(self.error_ms),
                self.quality,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_node::CoarseTime;

    #[test]
    fn sim_time_error_and_quality_table() {
        struct Case {
            name: &'static str,
            time: SimTime,
            want: Option<(UnixMillis, TimeQuality)>,
            want_precise: Result<(UnixMillis, TimeQuality), CoarseTime>,
        }
        let t = UnixMillis::from_millis(1_000);
        let cases = [
            Case {
                name: "missing",
                time: SimTime::missing(),
                want: None,
                want_precise: Err(CoarseTime::Missing),
            },
            Case {
                name: "gps_zero_error",
                time: SimTime::new(t, TimeQuality::Gps),
                want: Some((t, TimeQuality::Gps)),
                want_precise: Ok((t, TimeQuality::Gps)),
            },
            Case {
                name: "gps_plus_50ms",
                time: SimTime::new(t, TimeQuality::Gps).with_error_ms(50),
                want: Some((UnixMillis::from_millis(1_050), TimeQuality::Gps)),
                want_precise: Ok((UnixMillis::from_millis(1_050), TimeQuality::Gps)),
            },
            Case {
                name: "ntp_minus_100ms",
                time: SimTime::new(t, TimeQuality::Ntp { stratum: 2 }).with_error_ms(-100),
                want: Some((
                    UnixMillis::from_millis(900),
                    TimeQuality::Ntp { stratum: 2 },
                )),
                want_precise: Ok((
                    UnixMillis::from_millis(900),
                    TimeQuality::Ntp { stratum: 2 },
                )),
            },
            Case {
                name: "error_saturates_at_epoch",
                time: SimTime::new(UnixMillis::from_millis(50), TimeQuality::Gps)
                    .with_error_ms(-100),
                want: Some((UnixMillis::EPOCH, TimeQuality::Gps)),
                want_precise: Ok((UnixMillis::EPOCH, TimeQuality::Gps)),
            },
            Case {
                name: "client_set_refused",
                time: SimTime::new(t, TimeQuality::ClientSet).with_error_ms(5),
                want: Some((UnixMillis::from_millis(1_005), TimeQuality::ClientSet)),
                want_precise: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
            Case {
                name: "mesh_refused",
                time: SimTime::new(t, TimeQuality::Mesh),
                want: Some((t, TimeQuality::Mesh)),
                want_precise: Err(CoarseTime::Quality(TimeQuality::Mesh)),
            },
            Case {
                name: "none_quality_refused",
                time: SimTime::new(t, TimeQuality::None),
                want: Some((t, TimeQuality::None)),
                want_precise: Err(CoarseTime::Quality(TimeQuality::None)),
            },
            Case {
                name: "error_ignored_when_missing",
                time: SimTime::missing().with_error_ms(1_000),
                want: None,
                want_precise: Err(CoarseTime::Missing),
            },
        ];
        for case in cases {
            assert_eq!(
                (case.time.now_unix(), case.time.require_precise()),
                (case.want, case.want_precise),
                "{}",
                case.name
            );
        }
        let mut t = SimTime::new(UnixMillis::from_millis(10), TimeQuality::Gps);
        t.set_error_ms(-3);
        t.set_quality(TimeQuality::Ntp { stratum: 1 });
        assert_eq!(
            (t.now_unix(), t.error_ms()),
            (
                Some((UnixMillis::from_millis(7), TimeQuality::Ntp { stratum: 1 })),
                -3
            )
        );
        t.set_unix(None);
        assert_eq!(t.now_unix(), None);
        assert_eq!(SimTime::default(), SimTime::missing());
    }
}
