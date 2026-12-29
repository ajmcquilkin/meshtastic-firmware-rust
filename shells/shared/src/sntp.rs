// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_node::UnixMillis;

pub const PACKET_LEN: usize = 48;
pub const NTP_PORT: u16 = 123;

const LI_VN_MODE_CLIENT: u8 = 0x23;
const MODE_SERVER: u8 = 4;
const LI_UNSYNC: u8 = 3;
const ORIGINATE_OFF: usize = 24;
const RECEIVE_OFF: usize = 32;
const TRANSMIT_OFF: usize = 40;
const STRATUM_KISS: u8 = 0;
const STRATUM_UNSYNC: u8 = 16;

// RFC 5905: NTP era-0 seconds at the Unix epoch (1900-01-01 → 1970-01-01).
const NTP_UNIX_EPOCH_SECS: u64 = 2_208_988_800;
const NTP_ERA_SECS: u64 = 1u64 << 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpTimestamp(u64);

impl NtpTimestamp {
    pub const ZERO: Self = Self(0);

    pub const fn from_parts(seconds: u32, fraction: u32) -> Self {
        Self(((seconds as u64) << 32) | (fraction as u64))
    }

    pub const fn from_be_bytes(bytes: [u8; 8]) -> Self {
        Self(u64::from_be_bytes(bytes))
    }

    pub const fn to_be_bytes(self) -> [u8; 8] {
        self.0.to_be_bytes()
    }

    pub const fn seconds(self) -> u32 {
        (self.0 >> 32) as u32
    }

    pub const fn fraction(self) -> u32 {
        self.0 as u32
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SntpPacket {
    pub li_vn_mode: u8,
    pub stratum: u8,
    pub poll: u8,
    pub precision: u8,
    pub root_delay: u32,
    pub root_dispersion: u32,
    pub reference_id: u32,
    pub reference: NtpTimestamp,
    pub originate: NtpTimestamp,
    pub receive: NtpTimestamp,
    pub transmit: NtpTimestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SntpError {
    Truncated,
    Mode,
    LeapUnsync,
    Kiss,
    ZeroTransmit,
    OriginateMismatch,
    Range,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SntpSample {
    pub unix: UnixMillis,
    pub stratum: u8,
    pub offset_ms: i64,
    pub delay_ms: u64,
}

pub fn encode_request(originate: NtpTimestamp) -> [u8; PACKET_LEN] {
    let mut pkt = [0u8; PACKET_LEN];
    if let Some(b) = pkt.first_mut() {
        *b = LI_VN_MODE_CLIENT;
    }
    write_timestamp(&mut pkt, TRANSMIT_OFF, originate);
    pkt
}

pub fn decode_response(bytes: &[u8]) -> Result<SntpPacket, SntpError> {
    let pkt = bytes.get(..PACKET_LEN).ok_or(SntpError::Truncated)?;
    Ok(SntpPacket {
        li_vn_mode: *pkt.first().ok_or(SntpError::Truncated)?,
        stratum: *pkt.get(1).ok_or(SntpError::Truncated)?,
        poll: *pkt.get(2).ok_or(SntpError::Truncated)?,
        precision: *pkt.get(3).ok_or(SntpError::Truncated)?,
        root_delay: read_u32(pkt, 4)?,
        root_dispersion: read_u32(pkt, 8)?,
        reference_id: read_u32(pkt, 12)?,
        reference: read_timestamp(pkt, 16)?,
        originate: read_timestamp(pkt, ORIGINATE_OFF)?,
        receive: read_timestamp(pkt, RECEIVE_OFF)?,
        transmit: read_timestamp(pkt, TRANSMIT_OFF)?,
    })
}

pub fn unix_from_ntp(ts: NtpTimestamp) -> Option<UnixMillis> {
    let ntp_secs = u64::from(ts.seconds());
    let unix_secs = if ntp_secs >= NTP_UNIX_EPOCH_SECS {
        ntp_secs.checked_sub(NTP_UNIX_EPOCH_SECS)?
    } else {
        ntp_secs
            .checked_add(NTP_ERA_SECS)?
            .checked_sub(NTP_UNIX_EPOCH_SECS)?
    };
    let frac_ms = (u64::from(ts.fraction()).saturating_mul(1000)) >> 32;
    let ms = unix_secs.checked_mul(1000)?.checked_add(frac_ms)?;
    Some(UnixMillis::from_millis(ms))
}

pub fn ntp_from_unix(unix: UnixMillis) -> Option<NtpTimestamp> {
    let ms = unix.as_millis();
    let unix_secs = ms / 1000;
    let sub_ms = ms % 1000;
    let ntp_secs = unix_secs.checked_add(NTP_UNIX_EPOCH_SECS)?;
    let seconds = match u32::try_from(ntp_secs) {
        Ok(s) => s,
        Err(_) => u32::try_from(ntp_secs.wrapping_sub(NTP_ERA_SECS)).ok()?,
    };
    let fraction = u32::try_from((sub_ms << 32) / 1000).ok()?;
    Some(NtpTimestamp::from_parts(seconds, fraction))
}

pub fn rfc_offset_ms(
    t1: NtpTimestamp,
    t2: NtpTimestamp,
    t3: NtpTimestamp,
    t4: NtpTimestamp,
) -> i64 {
    let t1 = i128::from(t1.0);
    let t2 = i128::from(t2.0);
    let t3 = i128::from(t3.0);
    let t4 = i128::from(t4.0);
    let sum = (t2 - t1) + (t3 - t4);
    let offset_ntp = sum / 2;
    i64::try_from((offset_ntp * 1000) / (1i128 << 32)).unwrap_or(0)
}

pub fn extrapolate(unix_at_sync: UnixMillis, mono_at_sync_ms: u64, now_mono_ms: u64) -> UnixMillis {
    unix_at_sync.saturating_add_millis(now_mono_ms.saturating_sub(mono_at_sync_ms))
}

pub fn sample(
    pkt: &SntpPacket,
    originate: NtpTimestamp,
    t4: Option<NtpTimestamp>,
    rtt_ms: u64,
) -> Result<SntpSample, SntpError> {
    let li = pkt.li_vn_mode >> 6;
    let mode = pkt.li_vn_mode & 0x07;
    if li == LI_UNSYNC {
        return Err(SntpError::LeapUnsync);
    }
    if mode != MODE_SERVER {
        return Err(SntpError::Mode);
    }
    if pkt.stratum == STRATUM_KISS || pkt.stratum == STRATUM_UNSYNC {
        return Err(SntpError::Kiss);
    }
    if pkt.transmit.is_zero() {
        return Err(SntpError::ZeroTransmit);
    }
    if pkt.originate != originate {
        return Err(SntpError::OriginateMismatch);
    }
    match t4 {
        Some(t4) => {
            let offset_ms = rfc_offset_ms(originate, pkt.receive, pkt.transmit, t4);
            let unix = unix_from_ntp(t4)
                .ok_or(SntpError::Range)?
                .saturating_add_signed_millis(offset_ms);
            Ok(SntpSample {
                unix,
                stratum: pkt.stratum,
                offset_ms,
                delay_ms: rtt_ms,
            })
        }
        None => {
            let unix = unix_from_ntp(pkt.transmit)
                .ok_or(SntpError::Range)?
                .saturating_add_millis(rtt_ms / 2);
            Ok(SntpSample {
                unix,
                stratum: pkt.stratum,
                offset_ms: 0,
                delay_ms: rtt_ms,
            })
        }
    }
}

fn write_timestamp(buf: &mut [u8], off: usize, ts: NtpTimestamp) {
    if let Some(dst) = buf.get_mut(off..off.saturating_add(8)) {
        dst.copy_from_slice(&ts.to_be_bytes());
    }
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32, SntpError> {
    let b = buf
        .get(off..off.saturating_add(4))
        .ok_or(SntpError::Truncated)?;
    let arr: [u8; 4] = b.try_into().map_err(|_| SntpError::Truncated)?;
    Ok(u32::from_be_bytes(arr))
}

fn read_timestamp(buf: &[u8], off: usize) -> Result<NtpTimestamp, SntpError> {
    let b = buf
        .get(off..off.saturating_add(8))
        .ok_or(SntpError::Truncated)?;
    let arr: [u8; 8] = b.try_into().map_err(|_| SntpError::Truncated)?;
    Ok(NtpTimestamp::from_be_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntp_unix_round_trip_table() {
        struct Case {
            name: &'static str,
            unix: UnixMillis,
            ntp: NtpTimestamp,
        }
        let cases = [
            Case {
                name: "epoch",
                unix: UnixMillis::EPOCH,
                ntp: NtpTimestamp::from_parts(2_208_988_800, 0),
            },
            Case {
                name: "half_second",
                unix: UnixMillis::from_millis(500),
                ntp: NtpTimestamp::from_parts(2_208_988_800, 0x8000_0000),
            },
            Case {
                name: "y2024",
                unix: UnixMillis::from_millis(1_704_067_200_000),
                ntp: NtpTimestamp::from_parts(3_913_056_000, 0),
            },
            Case {
                name: "y2024_500ms",
                unix: UnixMillis::from_millis(1_704_067_200_500),
                ntp: NtpTimestamp::from_parts(3_913_056_000, 0x8000_0000),
            },
        ];
        for case in cases {
            assert_eq!(
                (ntp_from_unix(case.unix), unix_from_ntp(case.ntp)),
                (Some(case.ntp), Some(case.unix)),
                "{}",
                case.name
            );
        }
        assert_eq!(
            unix_from_ntp(NtpTimestamp::from_parts(0, 0)),
            Some(UnixMillis::from_millis(2_085_978_496_000))
        );
    }

    #[test]
    fn offset_ms_table() {
        struct Case {
            name: &'static str,
            t1: NtpTimestamp,
            t2: NtpTimestamp,
            t3: NtpTimestamp,
            t4: NtpTimestamp,
            want: i64,
        }
        let t0 = NtpTimestamp::from_parts(3_913_056_000, 0);
        let plus_1s = NtpTimestamp::from_parts(3_913_056_001, 0);
        let plus_100ms = NtpTimestamp::from_parts(3_913_056_000, 0x1999_9999);
        let plus_200ms = NtpTimestamp::from_parts(3_913_056_000, 0x3333_3333);
        let cases = [
            Case {
                name: "zero",
                t1: t0,
                t2: t0,
                t3: t0,
                t4: t0,
                want: 0,
            },
            Case {
                name: "plus_1s_no_delay",
                t1: t0,
                t2: plus_1s,
                t3: plus_1s,
                t4: t0,
                want: 1000,
            },
            Case {
                name: "symmetric_100ms",
                t1: t0,
                t2: plus_100ms,
                t3: plus_100ms,
                t4: plus_200ms,
                want: 0,
            },
            Case {
                name: "minus_1s",
                t1: plus_1s,
                t2: t0,
                t3: t0,
                t4: plus_1s,
                want: -1000,
            },
        ];
        for case in cases {
            assert_eq!(
                rfc_offset_ms(case.t1, case.t2, case.t3, case.t4),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn encode_decode_request_response() {
        let originate = NtpTimestamp::from_parts(1, 2);
        let req = encode_request(originate);
        assert_eq!(req.len(), PACKET_LEN);
        assert_eq!(req.first().copied(), Some(LI_VN_MODE_CLIENT));
        let mut resp = req;
        if let Some(b) = resp.first_mut() {
            *b = 0x24;
        }
        if let Some(b) = resp.get_mut(1) {
            *b = 2;
        }
        write_timestamp(&mut resp, ORIGINATE_OFF, originate);
        write_timestamp(&mut resp, RECEIVE_OFF, NtpTimestamp::from_parts(10, 0));
        write_timestamp(&mut resp, TRANSMIT_OFF, NtpTimestamp::from_parts(11, 0));
        assert_eq!(
            decode_response(&resp),
            Ok(SntpPacket {
                li_vn_mode: 0x24,
                stratum: 2,
                poll: 0,
                precision: 0,
                root_delay: 0,
                root_dispersion: 0,
                reference_id: 0,
                reference: NtpTimestamp::ZERO,
                originate,
                receive: NtpTimestamp::from_parts(10, 0),
                transmit: NtpTimestamp::from_parts(11, 0),
            })
        );
        assert_eq!(decode_response(&resp[..40]), Err(SntpError::Truncated));
    }

    #[test]
    fn sample_table() {
        struct Case {
            name: &'static str,
            pkt: SntpPacket,
            originate: NtpTimestamp,
            t4: Option<NtpTimestamp>,
            rtt_ms: u64,
            want: Result<SntpSample, SntpError>,
        }
        let originate = NtpTimestamp::from_parts(3_913_056_000, 0);
        let tx = NtpTimestamp::from_parts(3_913_056_001, 0);
        let ok_pkt = SntpPacket {
            li_vn_mode: 0x24,
            stratum: 2,
            poll: 6,
            precision: 0xEC,
            root_delay: 0,
            root_dispersion: 0,
            reference_id: 0,
            reference: NtpTimestamp::ZERO,
            originate,
            receive: tx,
            transmit: tx,
        };
        let unix_tx = unix_from_ntp(tx).unwrap();
        let cases = [
            Case {
                name: "first_sync_rtt",
                pkt: ok_pkt,
                originate,
                t4: None,
                rtt_ms: 40,
                want: Ok(SntpSample {
                    unix: unix_tx.saturating_add_millis(20),
                    stratum: 2,
                    offset_ms: 0,
                    delay_ms: 40,
                }),
            },
            Case {
                name: "rfc_offset",
                pkt: ok_pkt,
                originate,
                t4: Some(originate),
                rtt_ms: 0,
                want: Ok(SntpSample {
                    unix: unix_tx,
                    stratum: 2,
                    offset_ms: 1000,
                    delay_ms: 0,
                }),
            },
            Case {
                name: "kiss",
                pkt: SntpPacket {
                    stratum: 0,
                    ..ok_pkt
                },
                originate,
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::Kiss),
            },
            Case {
                name: "stratum_16",
                pkt: SntpPacket {
                    stratum: 16,
                    ..ok_pkt
                },
                originate,
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::Kiss),
            },
            Case {
                name: "leap_unsync",
                pkt: SntpPacket {
                    li_vn_mode: 0xE4,
                    ..ok_pkt
                },
                originate,
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::LeapUnsync),
            },
            Case {
                name: "mode_client",
                pkt: SntpPacket {
                    li_vn_mode: 0x23,
                    ..ok_pkt
                },
                originate,
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::Mode),
            },
            Case {
                name: "zero_transmit",
                pkt: SntpPacket {
                    transmit: NtpTimestamp::ZERO,
                    ..ok_pkt
                },
                originate,
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::ZeroTransmit),
            },
            Case {
                name: "originate_mismatch",
                pkt: ok_pkt,
                originate: NtpTimestamp::from_parts(9, 9),
                t4: None,
                rtt_ms: 0,
                want: Err(SntpError::OriginateMismatch),
            },
        ];
        for case in cases {
            assert_eq!(
                sample(&case.pkt, case.originate, case.t4, case.rtt_ms),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn extrapolate_table() {
        struct Case {
            name: &'static str,
            unix: UnixMillis,
            sync_mono: u64,
            now_mono: u64,
            want: UnixMillis,
        }
        let cases = [
            Case {
                name: "same",
                unix: UnixMillis::from_millis(1_000),
                sync_mono: 50,
                now_mono: 50,
                want: UnixMillis::from_millis(1_000),
            },
            Case {
                name: "elapsed",
                unix: UnixMillis::from_millis(1_000),
                sync_mono: 50,
                now_mono: 75,
                want: UnixMillis::from_millis(1_025),
            },
            Case {
                name: "mono_went_back",
                unix: UnixMillis::from_millis(1_000),
                sync_mono: 80,
                now_mono: 10,
                want: UnixMillis::from_millis(1_000),
            },
        ];
        for case in cases {
            assert_eq!(
                extrapolate(case.unix, case.sync_mono, case.now_mono),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
