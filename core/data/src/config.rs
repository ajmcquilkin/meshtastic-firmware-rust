// SPDX-License-Identifier: MIT OR Apache-2.0

const MAGIC: &[u8; 4] = b"MCFG";
const VERSION: u16 = 2;
const HEADER_LEN: usize = 12;
const PAYLOAD: usize = 4;

pub const PERSIST_MAX: usize = 16;
pub const REGION_MAX: u8 = 37;
pub const PRESET_MAX: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionCode(u8);

impl RegionCode {
    pub const UNSET: Self = Self(0);
    pub const US: Self = Self(1);
    pub const EU_868: Self = Self(3);

    pub const fn from_u8(n: u8) -> Option<Self> {
        if n <= REGION_MAX { Some(Self(n)) } else { None }
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }

    pub const fn as_u32(self) -> u32 {
        self.0 as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModemPreset(u8);

impl ModemPreset {
    pub const LONG_FAST: Self = Self(0);
    pub const SHORT_FAST: Self = Self(6);

    pub const fn from_u8(n: u8) -> Option<Self> {
        if n <= PRESET_MAX { Some(Self(n)) } else { None }
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }

    pub const fn as_u32(self) -> u32 {
        self.0 as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirehoseMode(u8);

impl FirehoseMode {
    pub const ADDRESSED: Self = Self(0);
    pub const ALL: Self = Self(1);

    pub const fn from_u8(n: u8) -> Option<Self> {
        match n {
            0 => Some(Self::ADDRESSED),
            1 => Some(Self::ALL),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigExt {
    pub firehose_mode: FirehoseMode,
}

impl ConfigExt {
    pub const FACTORY: Self = Self {
        firehose_mode: FirehoseMode::ADDRESSED,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoRaConfig {
    pub tx_enabled: bool,
    pub region: RegionCode,
    pub modem_preset: ModemPreset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    pub lora: LoRaConfig,
    pub ext: ConfigExt,
}

impl DeviceConfig {
    pub const FACTORY: Self = Self {
        lora: LoRaConfig {
            tx_enabled: false,
            region: RegionCode::US,
            modem_preset: ModemPreset::LONG_FAST,
        },
        ext: ConfigExt::FACTORY,
    };

    pub fn validate(&self) -> Result<(), PersistError> {
        RegionCode::from_u8(self.lora.region.as_u8()).ok_or(PersistError::Invalid)?;
        ModemPreset::from_u8(self.lora.modem_preset.as_u8()).ok_or(PersistError::Invalid)?;
        FirehoseMode::from_u8(self.ext.firehose_mode.as_u8()).ok_or(PersistError::Invalid)?;
        Ok(())
    }

    pub fn encode_persist(&self, out: &mut [u8]) -> Result<usize, PersistError> {
        self.validate()?;
        let total = HEADER_LEN.saturating_add(PAYLOAD);
        let dst = out.get_mut(..total).ok_or(PersistError::BufferFull)?;
        let payload = [
            u8::from(self.lora.tx_enabled),
            self.lora.region.as_u8(),
            self.lora.modem_preset.as_u8(),
            self.ext.firehose_mode.as_u8(),
        ];
        let crc = crc32(&payload);
        copy_at(dst, 0, MAGIC)?;
        copy_at(dst, 4, &VERSION.to_le_bytes())?;
        copy_at(dst, 6, &(PAYLOAD as u16).to_le_bytes())?;
        copy_at(dst, 8, &crc.to_le_bytes())?;
        copy_at(dst, HEADER_LEN, &payload)?;
        Ok(total)
    }

    pub fn decode_persist(bytes: &[u8]) -> Result<Self, PersistError> {
        let hdr = bytes.get(..HEADER_LEN).ok_or(PersistError::Corrupt)?;
        if hdr.get(..4) != Some(MAGIC.as_slice()) {
            return Err(PersistError::Corrupt);
        }
        let ver = u16::from_le_bytes([get(hdr, 4)?, get(hdr, 5)?]);
        if ver != VERSION {
            return Err(PersistError::Corrupt);
        }
        let plen = u16::from_le_bytes([get(hdr, 6)?, get(hdr, 7)?]) as usize;
        if plen != PAYLOAD {
            return Err(PersistError::Corrupt);
        }
        let crc = u32::from_le_bytes([get(hdr, 8)?, get(hdr, 9)?, get(hdr, 10)?, get(hdr, 11)?]);
        let payload = bytes
            .get(HEADER_LEN..HEADER_LEN.saturating_add(plen))
            .ok_or(PersistError::Corrupt)?;
        if crc32(payload) != crc {
            return Err(PersistError::Corrupt);
        }
        let tx = *payload.first().ok_or(PersistError::Corrupt)?;
        let region = RegionCode::from_u8(*payload.get(1).ok_or(PersistError::Corrupt)?)
            .ok_or(PersistError::Invalid)?;
        let preset = ModemPreset::from_u8(*payload.get(2).ok_or(PersistError::Corrupt)?)
            .ok_or(PersistError::Invalid)?;
        let mode = FirehoseMode::from_u8(*payload.get(3).ok_or(PersistError::Corrupt)?)
            .ok_or(PersistError::Invalid)?;
        let cfg = Self {
            lora: LoRaConfig {
                tx_enabled: tx != 0,
                region,
                modem_preset: preset,
            },
            ext: ConfigExt {
                firehose_mode: mode,
            },
        };
        cfg.validate()?;
        Ok(cfg)
    }
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self::FACTORY
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistError {
    Invalid,
    Corrupt,
    BufferFull,
}

pub trait ConfigStore {
    fn save(&mut self, cfg: &DeviceConfig) -> Result<(), PersistError>;
    fn load(&self) -> DeviceConfig;
}

#[derive(Clone, Copy, Debug)]
pub struct RamConfigStore {
    buf: [u8; PERSIST_MAX],
    len: u8,
    occupied: bool,
}

impl Default for RamConfigStore {
    fn default() -> Self {
        Self {
            buf: [0; PERSIST_MAX],
            len: 0,
            occupied: false,
        }
    }
}

impl RamConfigStore {
    pub const fn new() -> Self {
        Self {
            buf: [0; PERSIST_MAX],
            len: 0,
            occupied: false,
        }
    }

    pub fn write_raw(&mut self, bytes: &[u8]) -> Result<(), PersistError> {
        let n = bytes.len();
        if n > PERSIST_MAX {
            return Err(PersistError::BufferFull);
        }
        let dst = self.buf.get_mut(..n).ok_or(PersistError::BufferFull)?;
        dst.copy_from_slice(bytes);
        self.len = u8::try_from(n).map_err(|_| PersistError::BufferFull)?;
        self.occupied = true;
        Ok(())
    }
}

impl ConfigStore for RamConfigStore {
    fn save(&mut self, cfg: &DeviceConfig) -> Result<(), PersistError> {
        let n = cfg.encode_persist(&mut self.buf)?;
        self.len = u8::try_from(n).map_err(|_| PersistError::BufferFull)?;
        self.occupied = true;
        Ok(())
    }

    fn load(&self) -> DeviceConfig {
        if !self.occupied {
            return DeviceConfig::FACTORY;
        }
        let n = usize::from(self.len);
        let bytes = self.buf.get(..n).unwrap_or(&[]);
        DeviceConfig::decode_persist(bytes).unwrap_or(DeviceConfig::FACTORY)
    }
}

fn get(buf: &[u8], i: usize) -> Result<u8, PersistError> {
    buf.get(i).copied().ok_or(PersistError::Corrupt)
}

fn copy_at(buf: &mut [u8], off: usize, src: &[u8]) -> Result<(), PersistError> {
    let dst = buf
        .get_mut(off..off.saturating_add(src.len()))
        .ok_or(PersistError::BufferFull)?;
    dst.copy_from_slice(src);
    Ok(())
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = if crc & 1 == 1 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    crc ^ 0xFFFF_FFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_tx_is_inhibited() {
        let cfg = DeviceConfig::FACTORY;
        assert!(!cfg.lora.tx_enabled);
        assert_eq!(cfg.lora.region, RegionCode::US);
        assert_eq!(cfg.lora.modem_preset, ModemPreset::LONG_FAST);
        cfg.validate().unwrap();
    }

    #[test]
    fn persist_round_trip() {
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::from_u8(3).unwrap(),
                modem_preset: ModemPreset::from_u8(6).unwrap(),
            },
            ext: ConfigExt {
                firehose_mode: FirehoseMode::ALL,
            },
        };
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        assert_eq!(buf.get(..4).unwrap(), b"MCFG");
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap(),
            cfg
        );
    }

    #[test]
    fn persist_rejects_bad_magic_crc_version() {
        let cfg = DeviceConfig::FACTORY;
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        if let Some(b) = buf.get_mut(0) {
            *b = b'X';
        }
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()),
            Err(PersistError::Corrupt)
        );
        let n = cfg.encode_persist(&mut buf).unwrap();
        if let Some(b) = buf.get_mut(8) {
            *b ^= 1;
        }
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()),
            Err(PersistError::Corrupt)
        );
        let n = cfg.encode_persist(&mut buf).unwrap();
        if let Some(b) = buf.get_mut(4) {
            *b = 1;
        }
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()),
            Err(PersistError::Corrupt)
        );
        assert_eq!(
            DeviceConfig::decode_persist(&[0xFF; 16]),
            Err(PersistError::Corrupt)
        );
        assert_eq!(
            DeviceConfig::decode_persist(&[]),
            Err(PersistError::Corrupt)
        );
    }

    #[test]
    fn validate_rejects_unknown_region_and_preset() {
        assert!(RegionCode::from_u8(REGION_MAX).is_some());
        assert!(RegionCode::from_u8(REGION_MAX + 1).is_none());
        assert!(ModemPreset::from_u8(PRESET_MAX).is_some());
        assert!(ModemPreset::from_u8(PRESET_MAX + 1).is_none());
    }

    #[test]
    fn ram_store_persists_and_falls_back() {
        let mut store = RamConfigStore::new();
        assert_eq!(store.load(), DeviceConfig::FACTORY);
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
            },
            ext: ConfigExt {
                firehose_mode: FirehoseMode::ALL,
            },
        };
        store.save(&cfg).unwrap();
        assert_eq!(store.load(), cfg);
        store.write_raw(&[0xFF; 8]).unwrap();
        assert_eq!(store.load(), DeviceConfig::FACTORY);
    }

    #[test]
    fn version_mismatch_is_factory_not_migrated() {
        let mut store = RamConfigStore::new();
        let mut v1 = [0u8; PERSIST_MAX];
        v1[0] = b'M';
        v1[1] = b'C';
        v1[2] = b'F';
        v1[3] = b'G';
        v1[4] = 1;
        v1[6] = 3;
        let payload = [1u8, 1, 0];
        let crc = crc32(&payload);
        let crc_b = crc.to_le_bytes();
        v1[8] = crc_b[0];
        v1[9] = crc_b[1];
        v1[10] = crc_b[2];
        v1[11] = crc_b[3];
        v1[12] = 1;
        v1[13] = 1;
        v1[14] = 0;
        store.write_raw(&v1).unwrap();
        assert_eq!(store.load(), DeviceConfig::FACTORY);
        assert!(!store.load().lora.tx_enabled);
        assert_eq!(store.load().ext.firehose_mode, FirehoseMode::ADDRESSED);
    }

    #[test]
    fn ram_store_survives_reboot_copy() {
        let mut a = RamConfigStore::new();
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::from_u8(1).unwrap(),
                modem_preset: ModemPreset::LONG_FAST,
            },
            ..DeviceConfig::FACTORY
        };
        a.save(&cfg).unwrap();
        let b = a;
        assert_eq!(b.load(), cfg);
    }
}
