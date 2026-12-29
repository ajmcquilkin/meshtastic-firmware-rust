// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::Instant;
use mesh_node::{TimeQuality, TimeSource, UnixMillis};
use mesh_shell_shared::sntp;

use crate::persist;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sample {
    unix: UnixMillis,
    mono_ms: u64,
    quality: TimeQuality,
}

static STATE: Mutex<CriticalSectionRawMutex, RefCell<Option<Sample>>> =
    Mutex::new(RefCell::new(None));

#[derive(Clone, Copy)]
pub(crate) struct RakTime;

impl RakTime {
    pub(crate) fn discipline(unix: UnixMillis, stratum: u8) {
        STATE.lock(|c| {
            *c.borrow_mut() = Some(Sample {
                unix,
                mono_ms: Instant::now().as_millis(),
                quality: TimeQuality::Ntp { stratum },
            });
        });
    }

    pub(crate) fn last_sync_age_ms(&self) -> Option<u64> {
        STATE.lock(|c| {
            let sample = *c.borrow();
            sample.map(|s| Instant::now().as_millis().saturating_sub(s.mono_ms))
        })
    }

    pub(crate) fn stratum(&self) -> Option<u8> {
        match self.now_unix()?.1 {
            TimeQuality::Ntp { stratum } => Some(stratum),
            _ => None,
        }
    }
}

impl TimeSource for RakTime {
    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        let ntp = STATE.lock(|c| {
            let sample = *c.borrow();
            sample.map(|s| {
                (
                    sntp::extrapolate(s.unix, s.mono_ms, Instant::now().as_millis()),
                    s.quality,
                )
            })
        });
        ntp.or_else(|| persist::client_time().now_unix())
    }
}
