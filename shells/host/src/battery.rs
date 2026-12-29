// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_node::{Battery, BatteryReading};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostBattery;

impl Battery for HostBattery {
    fn sample(&self) -> BatteryReading {
        BatteryReading::USB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_is_usb() {
        assert_eq!(HostBattery.sample(), BatteryReading::USB);
        assert_eq!(HostBattery, HostBattery);
    }
}
