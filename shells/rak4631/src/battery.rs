// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_nrf::saadc::Saadc;
use embassy_time::{Duration, Timer};
use mesh_node::{Battery, BatteryReading};

/// Stock 2.7.26 RAK4631 `variant.h` `ADC_MULTIPLIER` 1.73 on AIN3, 12-bit, 3.0 V AREF.
const ADC_FULL_SCALE: u32 = 4095;
const AREF_MV: u32 = 3_000;
const MULTIPLIER_NUM: u32 = 173;
const MULTIPLIER_DEN: u32 = 100;
const USB_MV: u32 = 4_300;

static MILLIVOLTS: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SaadcBattery;

impl Battery for SaadcBattery {
    fn sample(&self) -> BatteryReading {
        let millivolts = MILLIVOLTS.load(Ordering::Relaxed);
        BatteryReading {
            millivolts,
            usb_powered: millivolts == 0 || millivolts >= USB_MV,
        }
    }
}

#[embassy_executor::task]
pub(crate) async fn sample_task(mut saadc: Saadc<'static, 1>) {
    saadc.calibrate().await;
    loop {
        let mut buf = [0i16; 1];
        saadc.sample(&mut buf).await;
        let raw = buf.first().copied().unwrap_or(0);
        MILLIVOLTS.store(raw_to_mv(raw), Ordering::Relaxed);
        Timer::after(Duration::from_secs(5)).await;
    }
}

pub(crate) fn raw_to_mv(raw: i16) -> u32 {
    if raw <= 0 {
        return 0;
    }
    let counts = raw as u32;
    counts
        .saturating_mul(AREF_MV)
        .saturating_mul(MULTIPLIER_NUM)
        / ADC_FULL_SCALE.saturating_mul(MULTIPLIER_DEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_to_mv_table() {
        struct Case {
            name: &'static str,
            raw: i16,
            want: u32,
        }
        let cases = [
            Case {
                name: "zero",
                raw: 0,
                want: 0,
            },
            Case {
                name: "negative",
                raw: -1,
                want: 0,
            },
            Case {
                name: "full_scale",
                raw: 4095,
                want: 5_190,
            },
        ];
        for case in cases {
            assert_eq!(raw_to_mv(case.raw), case.want, "{}", case.name);
        }
        assert_eq!(SaadcBattery.sample().usb_powered, true);
    }
}
