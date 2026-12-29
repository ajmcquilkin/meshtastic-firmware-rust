// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::config::{DeviceConfig, ModemPreset, RegionCode};

pub const CHANNEL_PSK: &[u8] = &[1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadioPlan {
    pub freq_hz: u32,
    pub spreading_factor: u8,
    pub bandwidth_hz: u32,
    pub coding_rate: u8,
    pub tx_enabled: bool,
    channel_name: PresetName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PresetName(u8);

impl RadioPlan {
    pub fn from_config(cfg: &DeviceConfig) -> Self {
        let (sf, bw_hz, cr) = preset_params(cfg.lora.modem_preset);
        let (sf, bw_hz, cr) = clamp_to_region(cfg.lora.region, sf, bw_hz, cr);
        let name = PresetName(cfg.lora.modem_preset.as_u8());
        let freq_hz = frequency_hz(cfg.lora.region, bw_hz, name.as_str());
        Self {
            freq_hz,
            spreading_factor: sf,
            bandwidth_hz: bw_hz,
            coding_rate: cr,
            tx_enabled: cfg.lora.tx_enabled,
            channel_name: name,
        }
    }

    pub fn channel_name(&self) -> &'static str {
        self.channel_name.as_str()
    }

    pub fn channel_psk(&self) -> &'static [u8] {
        CHANNEL_PSK
    }

    pub fn sx1262_bw(self) -> u8 {
        bw_code(self.bandwidth_hz)
    }

    pub fn sx1262_cr(self) -> u8 {
        self.coding_rate.saturating_sub(4)
    }

    pub fn ldro(self) -> u8 {
        let bw = self.bandwidth_hz.max(1);
        let ts_us = (1u32 << u32::from(self.spreading_factor)).saturating_mul(1_000_000) / bw;
        u8::from(ts_us > 16_000)
    }

    pub fn cal_image(self) -> [u8; 2] {
        if self.freq_hz >= 900_000_000 {
            [0xE1, 0xE9]
        } else if self.freq_hz >= 850_000_000 {
            [0xD7, 0xDB]
        } else if self.freq_hz >= 770_000_000 {
            [0xC1, 0xC5]
        } else if self.freq_hz >= 460_000_000 {
            [0x75, 0x81]
        } else {
            [0x6B, 0x6F]
        }
    }
}

impl PresetName {
    fn as_str(self) -> &'static str {
        match self.0 {
            0 => "LongFast",
            1 => "LongSlow",
            2 => "VLongSlow",
            3 => "MediumSlow",
            4 => "MediumFast",
            5 => "ShortSlow",
            6 => "ShortFast",
            7 => "LongMod",
            8 => "ShortTurbo",
            9 => "LongTurbo",
            10 => "LiteFast",
            11 => "LiteSlow",
            12 => "NarrowFast",
            13 => "NarrowSlow",
            14 => "TinyFast",
            15 => "TinySlow",
            16 => "MediumTurbo",
            _ => "LongFast",
        }
    }
}

fn preset_params(preset: ModemPreset) -> (u8, u32, u8) {
    match preset.as_u8() {
        1 => (12, 125_000, 8),
        2 => (12, 62_500, 8),
        3 => (11, 250_000, 8),
        4 => (10, 250_000, 5),
        5 => (9, 250_000, 5),
        6 => (7, 250_000, 5),
        7 => (11, 125_000, 8),
        8 => (7, 500_000, 5),
        9 => (11, 500_000, 5),
        10 => (10, 125_000, 5),
        11 => (11, 125_000, 5),
        12 => (9, 62_500, 5),
        13 => (11, 62_500, 5),
        14 => (11, 20_800, 5),
        15 => (11, 20_800, 8),
        16 => (10, 500_000, 5),
        _ => (11, 250_000, 5),
    }
}

fn clamp_to_region(region: RegionCode, sf: u8, bw_hz: u32, cr: u8) -> (u8, u32, u8) {
    let (start, end) = region_band(region);
    if end.saturating_sub(start) < bw_hz {
        preset_params(ModemPreset::LONG_FAST)
    } else {
        (sf, bw_hz, cr)
    }
}

/// Firmware `RadioInterface.cpp` RegionInfo `freqStart`/`freqEnd` in Hz.
fn region_band(region: RegionCode) -> (u32, u32) {
    match region.as_u8() {
        2 => (433_000_000, 434_000_000),
        3 | 15 | 32 => (869_400_000, 869_650_000),
        4 => (470_000_000, 510_000_000),
        5 => (920_500_000, 923_500_000),
        6 => (915_000_000, 928_000_000),
        7 => (920_000_000, 923_000_000),
        8 => (920_000_000, 925_000_000),
        9 => (868_700_000, 869_200_000),
        10 => (865_000_000, 867_000_000),
        11 => (864_000_000, 868_000_000),
        12 => (920_000_000, 925_000_000),
        13 => (2_400_000_000, 2_483_500_000),
        14 | 19 => (433_000_000, 434_700_000),
        16 => (433_000_000, 435_000_000),
        17 => (919_000_000, 924_000_000),
        18 => (917_000_000, 925_000_000),
        20 => (868_000_000, 869_400_000),
        21 => (915_000_000, 918_000_000),
        22 => (433_050_000, 434_790_000),
        23 => (433_075_000, 434_775_000),
        24 => (863_000_000, 868_000_000),
        25 => (865_000_000, 868_000_000),
        26 => (902_000_000, 907_500_000),
        27 => (144_000_000, 146_000_000),
        28 | 33 => (144_000_000, 148_000_000),
        29 => (865_600_000, 867_600_000),
        30 => (874_000_000, 874_400_000),
        31 => (917_000_000, 917_400_000),
        34 | 36 => (430_000_000, 440_000_000),
        35 => (420_000_000, 450_000_000),
        37 => (220_000_000, 225_000_000),
        _ => (902_000_000, 928_000_000),
    }
}

fn bw_code(bw_hz: u32) -> u8 {
    match bw_hz {
        7_800 => 0x00,
        10_400 => 0x08,
        15_600 => 0x01,
        20_800 => 0x09,
        31_250 => 0x02,
        41_700 => 0x0A,
        62_500 => 0x03,
        125_000 => 0x04,
        500_000 => 0x06,
        _ => 0x05,
    }
}

/// Firmware `RadioInterface.cpp` djb2 (`hash * 33 + c`, init 5381).
pub fn djb2(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 5381;
    for &b in bytes {
        hash = hash.wrapping_mul(33).wrapping_add(u32::from(b));
    }
    hash
}

/// Firmware `RadioInterface.cpp` `applyModemConfig` (spacing 0):
/// `floor((end-start)/(bw))` slots, `hash(name) % n`, `start + bw/2 + slot*bw`.
fn frequency_hz(region: RegionCode, bw_hz: u32, name: &str) -> u32 {
    let (start, end) = region_band(region);
    let bw = bw_hz.max(1);
    let span = end.saturating_sub(start);
    let n = span / bw;
    if n == 0 {
        return start.saturating_add(bw / 2);
    }
    let slot = djb2(name.as_bytes()) % n;
    start
        .saturating_add(bw / 2)
        .saturating_add(slot.saturating_mul(bw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LoRaConfig, LoRaPatch};

    #[test]
    fn us_longfast_is_906875_sf11_bw250_cr5() {
        let plan = RadioPlan::from_config(&DeviceConfig::FACTORY);
        assert_eq!(plan.freq_hz, 906_875_000);
        assert_eq!(plan.spreading_factor, 11);
        assert_eq!(plan.bandwidth_hz, 250_000);
        assert_eq!(plan.coding_rate, 5);
        assert_eq!(plan.sx1262_bw(), 0x05);
        assert_eq!(plan.sx1262_cr(), 0x01);
        assert_eq!(plan.ldro(), 0);
        assert_eq!(plan.cal_image(), [0xE1, 0xE9]);
        assert!(!plan.tx_enabled);
        assert_eq!(plan.channel_name(), "LongFast");
        assert_eq!(plan.channel_psk(), &[1]);
        assert_eq!(djb2(b"LongFast") % 104, 19);
    }

    #[test]
    fn eu868_longfast_is_869525() {
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::LONG_FAST,
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        let plan = RadioPlan::from_config(&cfg);
        assert_eq!(plan.freq_hz, 869_525_000);
        assert_eq!(plan.cal_image(), [0xD7, 0xDB]);
        assert!(plan.tx_enabled);
    }

    #[test]
    fn short_fast_changes_sf_and_channel_name() {
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: false,
                region: RegionCode::US,
                modem_preset: ModemPreset::SHORT_FAST,
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        let plan = RadioPlan::from_config(&cfg);
        assert_eq!(plan.spreading_factor, 7);
        assert_eq!(plan.bandwidth_hz, 250_000);
        assert_eq!(plan.coding_rate, 5);
        assert_eq!(plan.channel_name(), "ShortFast");
        assert_eq!(plan.channel_psk(), &[1]);
    }

    #[test]
    fn eu868_500khz_falls_back_to_longfast() {
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::from_u8(8).unwrap(),
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        let plan = RadioPlan::from_config(&cfg);
        assert_eq!(plan.spreading_factor, 11);
        assert_eq!(plan.bandwidth_hz, 250_000);
        assert_eq!(plan.freq_hz, 869_525_000);
    }

    #[test]
    fn patch_then_plan_keeps_unspecified_region() {
        let live = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: false,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::SHORT_FAST,
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        let patch = LoRaPatch {
            tx_enabled: Some(true),
            ..LoRaPatch::EMPTY
        };
        let merged = DeviceConfig {
            lora: patch.merge(live.lora),
            ..live
        };
        let plan = RadioPlan::from_config(&merged);
        assert!(plan.tx_enabled);
        assert_eq!(plan.freq_hz, 869_525_000);
        assert_eq!(plan.spreading_factor, 7);
        assert_eq!(plan.channel_name(), "ShortFast");
    }
}
