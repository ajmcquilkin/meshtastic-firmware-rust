// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_time::{Duration, Instant as EmbassyInstant, Timer};
use mesh_node::Instant;
use mesh_shell_shared::Clock;

pub(crate) struct EmbassyClock;

impl Clock for EmbassyClock {
    fn now(&self) -> Instant {
        Instant::from_millis(EmbassyInstant::now().as_millis())
    }

    async fn sleep_until(&self, at: Instant) {
        let target = at.as_millis();
        let now = EmbassyInstant::now().as_millis();
        if target > now {
            Timer::after(Duration::from_millis(target.saturating_sub(now))).await;
        }
    }
}
