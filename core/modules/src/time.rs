// SPDX-License-Identifier: MIT OR Apache-2.0

/// Milliseconds since Unix epoch. Distinct from monotonic [`mesh_router::Instant`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixMillis(u64);

impl UnixMillis {
    pub const EPOCH: Self = Self(0);

    pub const fn from_millis(ms: u64) -> Self {
        Self(ms)
    }

    /// Stock `AdminMessage.set_time_only` is proto `fixed32` Unix seconds.
    pub fn from_secs(secs: u32) -> Self {
        Self(u64::from(secs).saturating_mul(1_000))
    }

    pub const fn as_millis(self) -> u64 {
        self.0
    }

    pub const fn saturating_add_millis(self, ms: u64) -> Self {
        Self(self.0.saturating_add(ms))
    }

    pub fn saturating_add_signed_millis(self, delta: i64) -> Self {
        match u64::try_from(delta) {
            Ok(ms) => self.saturating_add_millis(ms),
            Err(_) => Self(self.0.saturating_sub(delta.unsigned_abs())),
        }
    }
}

/// Stock 2.7.26 `src/gps/RTC.h:11` `RTCQuality` (None/Device/FromNet/NTP/GPS).
/// Device hardware RTC is omitted; phone-set time is [`Self::ClientSet`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeQuality {
    Gps,
    Ntp {
        stratum: u8,
    },
    ClientSet,
    Mesh,
    #[default]
    None,
}

impl TimeQuality {
    pub const fn is_precise(self) -> bool {
        matches!(self, Self::Gps | Self::Ntp { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoarseTime {
    Missing,
    Quality(TimeQuality),
}

pub fn require_precise(
    sample: Option<(UnixMillis, TimeQuality)>,
) -> Result<(UnixMillis, TimeQuality), CoarseTime> {
    match sample {
        None => Err(CoarseTime::Missing),
        Some((_, quality)) if !quality.is_precise() => Err(CoarseTime::Quality(quality)),
        Some(ok) => Ok(ok),
    }
}

pub trait TimeSource {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)>;

    fn require_precise(&self) -> Result<(UnixMillis, TimeQuality), CoarseTime> {
        require_precise(self.now_unix())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoopTime;

impl TimeSource for NoopTime {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        None
    }
}

/// Phone `AdminMessage.set_time_only`. Stock 2.7.26 `AdminModule.cpp:448`
/// calls `perhapsSetRTC(RTCQualityNTP)`; we tag [`TimeQuality::ClientSet`]
/// so [`require_precise`] refuses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientTime {
    unix: Option<UnixMillis>,
}

impl ClientTime {
    pub const MISSING: Self = Self { unix: None };

    pub const fn from_unix(unix: UnixMillis) -> Self {
        Self { unix: Some(unix) }
    }

    pub fn set(&mut self, unix: UnixMillis) {
        *self = Self::from_unix(unix);
    }

    pub const fn get(self) -> Option<UnixMillis> {
        self.unix
    }
}

impl TimeSource for ClientTime {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        self.unix.map(|unix| (unix, TimeQuality::ClientSet))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_and_require_precise_table() {
        struct Case {
            name: &'static str,
            sample: Option<(UnixMillis, TimeQuality)>,
            want: Result<(UnixMillis, TimeQuality), CoarseTime>,
        }
        let t = UnixMillis::from_millis(1_700_000_000_000);
        let cases = [
            Case {
                name: "missing",
                sample: None,
                want: Err(CoarseTime::Missing),
            },
            Case {
                name: "gps",
                sample: Some((t, TimeQuality::Gps)),
                want: Ok((t, TimeQuality::Gps)),
            },
            Case {
                name: "ntp_stratum_1",
                sample: Some((t, TimeQuality::Ntp { stratum: 1 })),
                want: Ok((t, TimeQuality::Ntp { stratum: 1 })),
            },
            Case {
                name: "ntp_stratum_16",
                sample: Some((t, TimeQuality::Ntp { stratum: 16 })),
                want: Ok((t, TimeQuality::Ntp { stratum: 16 })),
            },
            Case {
                name: "client_set",
                sample: Some((t, TimeQuality::ClientSet)),
                want: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
            Case {
                name: "mesh",
                sample: Some((t, TimeQuality::Mesh)),
                want: Err(CoarseTime::Quality(TimeQuality::Mesh)),
            },
            Case {
                name: "none_quality",
                sample: Some((t, TimeQuality::None)),
                want: Err(CoarseTime::Quality(TimeQuality::None)),
            },
        ];
        for case in cases {
            assert_eq!(require_precise(case.sample), case.want, "{}", case.name);
        }
    }

    #[test]
    fn source_require_precise_matches_sample() {
        struct Fixed(Option<(UnixMillis, TimeQuality)>);
        impl TimeSource for Fixed {
            fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
                self.0
            }
        }
        struct Case {
            name: &'static str,
            source: Fixed,
            want: Result<(UnixMillis, TimeQuality), CoarseTime>,
        }
        let t = UnixMillis::from_millis(42);
        let cases = [
            Case {
                name: "noop",
                source: Fixed(None),
                want: Err(CoarseTime::Missing),
            },
            Case {
                name: "gps",
                source: Fixed(Some((t, TimeQuality::Gps))),
                want: Ok((t, TimeQuality::Gps)),
            },
            Case {
                name: "client_set",
                source: Fixed(Some((t, TimeQuality::ClientSet))),
                want: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
        ];
        for case in cases {
            assert_eq!(
                (case.source.now_unix(), case.source.require_precise()),
                (case.source.0, case.want),
                "{}",
                case.name
            );
        }
        assert_eq!(NoopTime.now_unix(), None);
        assert_eq!(NoopTime.require_precise(), Err(CoarseTime::Missing));
    }

    #[test]
    fn client_time_is_coarse() {
        struct Case {
            name: &'static str,
            time: ClientTime,
            want: Option<(UnixMillis, TimeQuality)>,
            want_precise: Result<(UnixMillis, TimeQuality), CoarseTime>,
        }
        let t = UnixMillis::from_secs(1_700_000_000);
        let cases = [
            Case {
                name: "missing",
                time: ClientTime::MISSING,
                want: None,
                want_precise: Err(CoarseTime::Missing),
            },
            Case {
                name: "set",
                time: ClientTime::from_unix(t),
                want: Some((t, TimeQuality::ClientSet)),
                want_precise: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
            Case {
                name: "epoch",
                time: ClientTime::from_unix(UnixMillis::EPOCH),
                want: Some((UnixMillis::EPOCH, TimeQuality::ClientSet)),
                want_precise: Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            },
        ];
        for case in cases {
            assert_eq!(
                (
                    case.time.now_unix(),
                    case.time.require_precise(),
                    case.time.get(),
                ),
                (
                    case.want,
                    case.want_precise,
                    case.want.map(|(unix, _)| unix),
                ),
                "{}",
                case.name
            );
        }
        let mut time = ClientTime::MISSING;
        time.set(t);
        assert_eq!(time, ClientTime::from_unix(t));
        assert_eq!(ClientTime::default(), ClientTime::MISSING);
        assert_eq!(UnixMillis::from_secs(1), UnixMillis::from_millis(1_000));
        assert_eq!(UnixMillis::from_secs(0), UnixMillis::EPOCH);
    }

    #[test]
    fn unix_millis_saturating_signed() {
        struct Case {
            name: &'static str,
            unix: UnixMillis,
            delta: i64,
            want: UnixMillis,
        }
        let cases = [
            Case {
                name: "zero",
                unix: UnixMillis::from_millis(1_000),
                delta: 0,
                want: UnixMillis::from_millis(1_000),
            },
            Case {
                name: "add",
                unix: UnixMillis::from_millis(1_000),
                delta: 50,
                want: UnixMillis::from_millis(1_050),
            },
            Case {
                name: "sub",
                unix: UnixMillis::from_millis(1_000),
                delta: -100,
                want: UnixMillis::from_millis(900),
            },
            Case {
                name: "sub_saturate",
                unix: UnixMillis::from_millis(50),
                delta: -100,
                want: UnixMillis::EPOCH,
            },
            Case {
                name: "add_saturate",
                unix: UnixMillis::from_millis(u64::MAX - 5),
                delta: 10,
                want: UnixMillis::from_millis(u64::MAX),
            },
        ];
        for case in cases {
            assert_eq!(
                case.unix.saturating_add_signed_millis(case.delta),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
