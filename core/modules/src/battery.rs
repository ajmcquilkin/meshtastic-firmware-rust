// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::USB_BATTERY_LEVEL;

/// Stock 2.7.26 `Power.cpp` LiPo empty / full millivolts.
const LIPO_EMPTY_MV: u32 = 3_000;
const LIPO_FULL_MV: u32 = 4_200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryReading {
    pub millivolts: u32,
    pub usb_powered: bool,
}

impl BatteryReading {
    pub const USB: Self = Self {
        millivolts: 0,
        usb_powered: true,
    };

    pub const fn metrics_level(self) -> u32 {
        if self.usb_powered {
            USB_BATTERY_LEVEL
        } else {
            lipo_percent(self.millivolts)
        }
    }
}

pub trait Battery {
    fn sample(&self) -> BatteryReading;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoopBattery;

impl Battery for NoopBattery {
    fn sample(&self) -> BatteryReading {
        BatteryReading::USB
    }
}

pub const fn lipo_percent(millivolts: u32) -> u32 {
    if millivolts <= LIPO_EMPTY_MV {
        0
    } else if millivolts >= LIPO_FULL_MV {
        100
    } else {
        millivolts.saturating_sub(LIPO_EMPTY_MV).saturating_mul(100)
            / LIPO_FULL_MV.saturating_sub(LIPO_EMPTY_MV)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lipo_and_usb_table() {
        struct Case {
            name: &'static str,
            reading: BatteryReading,
            want_level: u32,
        }
        let cases = [
            Case {
                name: "usb",
                reading: BatteryReading::USB,
                want_level: USB_BATTERY_LEVEL,
            },
            Case {
                name: "empty",
                reading: BatteryReading {
                    millivolts: 2_900,
                    usb_powered: false,
                },
                want_level: 0,
            },
            Case {
                name: "mid",
                reading: BatteryReading {
                    millivolts: 3_600,
                    usb_powered: false,
                },
                want_level: 50,
            },
            Case {
                name: "full",
                reading: BatteryReading {
                    millivolts: 4_200,
                    usb_powered: false,
                },
                want_level: 100,
            },
            Case {
                name: "usb_overrides_voltage",
                reading: BatteryReading {
                    millivolts: 4_200,
                    usb_powered: true,
                },
                want_level: USB_BATTERY_LEVEL,
            },
        ];
        for case in cases {
            assert_eq!(
                case.reading.metrics_level(),
                case.want_level,
                "{}",
                case.name
            );
        }
        assert_eq!(NoopBattery.sample(), BatteryReading::USB);
        assert_eq!(lipo_percent(3_000), 0);
        assert_eq!(lipo_percent(4_200), 100);
    }
}
