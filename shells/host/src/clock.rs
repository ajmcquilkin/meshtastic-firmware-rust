// SPDX-License-Identifier: MIT OR Apache-2.0
use std::time::Duration;

use mesh_node::Instant;
use mesh_shell_shared::Clock;
use tokio::time::{Instant as TokioInstant, sleep};

pub struct TokioClock {
    origin: TokioInstant,
}

impl TokioClock {
    pub fn new() -> Self {
        Self {
            origin: TokioInstant::now(),
        }
    }
}

impl Default for TokioClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TokioClock {
    fn now(&self) -> Instant {
        let ms = self.origin.elapsed().as_millis();
        Instant::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }

    async fn sleep_until(&self, at: Instant) {
        let target = at.as_millis();
        let now = self.now().as_millis();
        if target > now {
            sleep(Duration::from_millis(target.saturating_sub(now))).await;
        }
    }
}
