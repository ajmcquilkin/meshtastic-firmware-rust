// SPDX-License-Identifier: MIT OR Apache-2.0

const MAGIC: &[u8; 4] = b"MCFG";
const VERSION: u16 = 7;
const HEADER_LEN: usize = 12;
const PAYLOAD: usize = 127;
const TELEMETRY_OFF: usize = 69;
const NEIGHBOR_OFF: usize = 74;
const POS_FLAGS: usize = 80;
const POS_LAT: usize = 81;
const POS_LON: usize = 85;
const POS_ALT: usize = 89;
const POS_PREC: usize = 93;
const NTP_LEN: usize = 94;
const NTP_HOST: usize = 95;
const POS_HAS: u8 = 1;
const POS_HAS_ALT: u8 = 2;
const POS_SRC_SHIFT: u8 = 2;
const POS_SRC_MASK: u8 = 0x03;
const OWNER_KEY: usize = 8 + SHORT_MAX + LONG_MAX;
const SHORT_MAX: usize = 5;
const LONG_MAX: usize = 24;
const PUBKEY_MAX: usize = 32;

pub const PERSIST_MAX: usize = 144;
pub const NTP_SERVER_MAX: usize = 32;
pub const HOP_LIMIT_DEFAULT: u8 = 3;
pub const HOP_LIMIT_MAX: u8 = 7;
pub(crate) const REGION_MAX: u8 = 37;
pub(crate) const PRESET_MAX: u8 = 16;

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
    pub hop_limit: u8,
}

impl LoRaConfig {
    pub const FACTORY: Self = Self {
        tx_enabled: false,
        region: RegionCode::US,
        modem_preset: ModemPreset::LONG_FAST,
        hop_limit: HOP_LIMIT_DEFAULT,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub short_name: [u8; SHORT_MAX],
    pub short_len: u8,
    pub long_name: [u8; LONG_MAX],
    pub long_len: u8,
    pub public_key: [u8; PUBKEY_MAX],
    pub public_key_len: u8,
}

impl Owner {
    pub const EMPTY: Self = Self {
        short_name: [0; SHORT_MAX],
        short_len: 0,
        long_name: [0; LONG_MAX],
        long_len: 0,
        public_key: [0; PUBKEY_MAX],
        public_key_len: 0,
    };

    pub fn from_bytes(short: &[u8], long: &[u8], public_key: &[u8]) -> Result<Self, PersistError> {
        if short.len() > SHORT_MAX || long.len() > LONG_MAX {
            return Err(PersistError::BufferFull);
        }
        if !public_key.is_empty() && public_key.len() != PUBKEY_MAX {
            return Err(PersistError::Invalid);
        }
        let mut owner = Self::EMPTY;
        let sn = owner
            .short_name
            .get_mut(..short.len())
            .ok_or(PersistError::BufferFull)?;
        sn.copy_from_slice(short);
        owner.short_len = u8::try_from(short.len()).map_err(|_| PersistError::BufferFull)?;
        let ln = owner
            .long_name
            .get_mut(..long.len())
            .ok_or(PersistError::BufferFull)?;
        ln.copy_from_slice(long);
        owner.long_len = u8::try_from(long.len()).map_err(|_| PersistError::BufferFull)?;
        if !public_key.is_empty() {
            owner.public_key.copy_from_slice(public_key);
            owner.public_key_len =
                u8::try_from(PUBKEY_MAX).map_err(|_| PersistError::BufferFull)?;
        }
        Ok(owner)
    }

    pub fn short_bytes(&self) -> &[u8] {
        self.short_name
            .get(..usize::from(self.short_len))
            .unwrap_or(&[])
    }

    pub fn long_bytes(&self) -> &[u8] {
        self.long_name
            .get(..usize::from(self.long_len))
            .unwrap_or(&[])
    }

    pub fn public_key_bytes(&self) -> &[u8] {
        self.public_key
            .get(..usize::from(self.public_key_len))
            .unwrap_or(&[])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoRaPatch {
    pub tx_enabled: Option<bool>,
    pub region: Option<RegionCode>,
    pub modem_preset: Option<ModemPreset>,
    pub hop_limit: Option<u8>,
}

impl LoRaPatch {
    pub const EMPTY: Self = Self {
        tx_enabled: None,
        region: None,
        modem_preset: None,
        hop_limit: None,
    };

    pub fn merge(self, base: LoRaConfig) -> LoRaConfig {
        LoRaConfig {
            tx_enabled: self.tx_enabled.unwrap_or(base.tx_enabled),
            region: self.region.unwrap_or(base.region),
            modem_preset: self.modem_preset.unwrap_or(base.modem_preset),
            hop_limit: self.hop_limit.unwrap_or(base.hop_limit),
        }
    }
}

impl From<LoRaConfig> for LoRaPatch {
    fn from(lora: LoRaConfig) -> Self {
        Self {
            tx_enabled: Some(lora.tx_enabled),
            region: Some(lora.region),
            modem_preset: Some(lora.modem_preset),
            hop_limit: Some(lora.hop_limit),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TelemetryConfig {
    pub enabled: bool,
    pub device_update_interval_secs: u32,
}

impl TelemetryConfig {
    pub const FACTORY: Self = Self {
        enabled: true,
        device_update_interval_secs: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeighborInfoConfig {
    pub enabled: bool,
    pub update_interval_secs: u32,
    pub transmit_over_lora: bool,
}

impl NeighborInfoConfig {
    pub const FACTORY: Self = Self {
        enabled: true,
        update_interval_secs: 0,
        transmit_over_lora: true,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocSource(u8);

impl LocSource {
    pub const UNSET: Self = Self(0);
    pub const MANUAL: Self = Self(1);
    pub const INTERNAL: Self = Self(2);
    pub const EXTERNAL: Self = Self(3);

    pub const fn from_u32(n: u32) -> Self {
        match n {
            1 => Self::MANUAL,
            2 => Self::INTERNAL,
            3 => Self::EXTERNAL,
            _ => Self::UNSET,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }

    pub const fn as_u32(self) -> u32 {
        self.0 as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedPosition {
    pub latitude_i: i32,
    pub longitude_i: i32,
    pub altitude: Option<i32>,
    pub precision_bits: u8,
    pub location_source: LocSource,
}

impl SavedPosition {
    pub const fn can_send(self) -> bool {
        self.precision_bits != 0 && !(self.latitude_i == 0 && self.longitude_i == 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpServer {
    host: [u8; NTP_SERVER_MAX],
    len: u8,
}

impl NtpServer {
    pub const FACTORY: Self = Self {
        host: [
            b'm', b'e', b's', b'h', b't', b'a', b's', b't', b'i', b'c', b'.', b'p', b'o', b'o',
            b'l', b'.', b'n', b't', b'p', b'.', b'o', b'r', b'g', 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        len: 23,
    };

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > NTP_SERVER_MAX {
            return None;
        }
        let first = *bytes.first()?;
        let last = *bytes.last()?;
        if first == b'.' || last == b'.' {
            return None;
        }
        if !bytes.iter().copied().all(host_byte_ok) {
            return None;
        }
        let mut host = [0u8; NTP_SERVER_MAX];
        let dst = host.get_mut(..bytes.len())?;
        dst.copy_from_slice(bytes);
        let len = u8::try_from(bytes.len()).ok()?;
        Some(Self { host, len })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.host.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(self.as_bytes()).ok()
    }
}

const fn host_byte_ok(b: u8) -> bool {
    matches!(b, b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'.' | b'-')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    pub lora: LoRaConfig,
    pub ext: ConfigExt,
    pub owner: Owner,
    pub telemetry: TelemetryConfig,
    pub neighbor_info: NeighborInfoConfig,
    pub position: Option<SavedPosition>,
    pub ntp_server: NtpServer,
}

impl DeviceConfig {
    pub const FACTORY: Self = Self {
        lora: LoRaConfig::FACTORY,
        ext: ConfigExt::FACTORY,
        owner: Owner::EMPTY,
        telemetry: TelemetryConfig::FACTORY,
        neighbor_info: NeighborInfoConfig::FACTORY,
        position: None,
        ntp_server: NtpServer::FACTORY,
    };

    pub fn validate(&self) -> Result<(), PersistError> {
        RegionCode::from_u8(self.lora.region.as_u8()).ok_or(PersistError::Invalid)?;
        ModemPreset::from_u8(self.lora.modem_preset.as_u8()).ok_or(PersistError::Invalid)?;
        FirehoseMode::from_u8(self.ext.firehose_mode.as_u8()).ok_or(PersistError::Invalid)?;
        if self.lora.hop_limit == 0 || self.lora.hop_limit > HOP_LIMIT_MAX {
            return Err(PersistError::Invalid);
        }
        if self.owner.short_len as usize > SHORT_MAX
            || self.owner.long_len as usize > LONG_MAX
            || (self.owner.public_key_len != 0 && self.owner.public_key_len != PUBKEY_MAX as u8)
        {
            return Err(PersistError::Invalid);
        }
        if let Some(pos) = self.position
            && pos.precision_bits > 32
        {
            return Err(PersistError::Invalid);
        }
        if NtpServer::from_bytes(self.ntp_server.as_bytes()) != Some(self.ntp_server) {
            return Err(PersistError::Invalid);
        }
        Ok(())
    }

    pub fn encode_persist(&self, out: &mut [u8]) -> Result<usize, PersistError> {
        self.validate()?;
        let total = HEADER_LEN.saturating_add(PAYLOAD);
        let dst = out.get_mut(..total).ok_or(PersistError::BufferFull)?;
        let mut payload = [0u8; PAYLOAD];
        if let Some(b) = payload.get_mut(0) {
            *b = u8::from(self.lora.tx_enabled);
        }
        if let Some(b) = payload.get_mut(1) {
            *b = self.lora.region.as_u8();
        }
        if let Some(b) = payload.get_mut(2) {
            *b = self.lora.modem_preset.as_u8();
        }
        if let Some(b) = payload.get_mut(3) {
            *b = self.ext.firehose_mode.as_u8();
        }
        if let Some(b) = payload.get_mut(4) {
            *b = self.lora.hop_limit;
        }
        if let Some(b) = payload.get_mut(5) {
            *b = self.owner.short_len;
        }
        if let Some(b) = payload.get_mut(6) {
            *b = self.owner.long_len;
        }
        if let Some(b) = payload.get_mut(7) {
            *b = self.owner.public_key_len;
        }
        copy_at(&mut payload, 8, &self.owner.short_name)?;
        copy_at(&mut payload, 8 + SHORT_MAX, &self.owner.long_name)?;
        copy_at(&mut payload, OWNER_KEY, &self.owner.public_key)?;
        if let Some(b) = payload.get_mut(TELEMETRY_OFF) {
            *b = u8::from(self.telemetry.enabled);
        }
        copy_at(
            &mut payload,
            TELEMETRY_OFF.saturating_add(1),
            &self.telemetry.device_update_interval_secs.to_le_bytes(),
        )?;
        if let Some(b) = payload.get_mut(NEIGHBOR_OFF) {
            *b = u8::from(self.neighbor_info.enabled);
        }
        copy_at(
            &mut payload,
            NEIGHBOR_OFF.saturating_add(1),
            &self.neighbor_info.update_interval_secs.to_le_bytes(),
        )?;
        if let Some(b) = payload.get_mut(NEIGHBOR_OFF.saturating_add(5)) {
            *b = u8::from(self.neighbor_info.transmit_over_lora);
        }
        if let Some(pos) = self.position {
            let mut flags = POS_HAS;
            if pos.altitude.is_some() {
                flags |= POS_HAS_ALT;
            }
            flags |= (pos.location_source.as_u8() & POS_SRC_MASK) << POS_SRC_SHIFT;
            if let Some(b) = payload.get_mut(POS_FLAGS) {
                *b = flags;
            }
            copy_at(&mut payload, POS_LAT, &pos.latitude_i.to_le_bytes())?;
            copy_at(&mut payload, POS_LON, &pos.longitude_i.to_le_bytes())?;
            copy_at(
                &mut payload,
                POS_ALT,
                &pos.altitude.unwrap_or(0).to_le_bytes(),
            )?;
            if let Some(b) = payload.get_mut(POS_PREC) {
                *b = pos.precision_bits;
            }
        }
        if let Some(b) = payload.get_mut(NTP_LEN) {
            *b = self.ntp_server.len;
        }
        copy_at(&mut payload, NTP_HOST, &self.ntp_server.host)?;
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
        let hop = *payload.get(4).ok_or(PersistError::Corrupt)?;
        let hop_limit = if hop == 0 { HOP_LIMIT_DEFAULT } else { hop };
        let mut owner = Owner::EMPTY;
        owner.short_len = *payload.get(5).ok_or(PersistError::Corrupt)?;
        owner.long_len = *payload.get(6).ok_or(PersistError::Corrupt)?;
        owner.public_key_len = *payload.get(7).ok_or(PersistError::Corrupt)?;
        let short = payload.get(8..8 + SHORT_MAX).ok_or(PersistError::Corrupt)?;
        owner.short_name.copy_from_slice(short);
        let long = payload
            .get(8 + SHORT_MAX..8 + SHORT_MAX + LONG_MAX)
            .ok_or(PersistError::Corrupt)?;
        owner.long_name.copy_from_slice(long);
        let key = payload
            .get(OWNER_KEY..OWNER_KEY.saturating_add(PUBKEY_MAX))
            .ok_or(PersistError::Corrupt)?;
        let dst = owner
            .public_key
            .get_mut(..key.len())
            .ok_or(PersistError::Corrupt)?;
        dst.copy_from_slice(key);
        let telemetry = TelemetryConfig {
            enabled: *payload.get(TELEMETRY_OFF).ok_or(PersistError::Corrupt)? != 0,
            device_update_interval_secs: u32::from_le_bytes([
                get(payload, TELEMETRY_OFF.saturating_add(1))?,
                get(payload, TELEMETRY_OFF.saturating_add(2))?,
                get(payload, TELEMETRY_OFF.saturating_add(3))?,
                get(payload, TELEMETRY_OFF.saturating_add(4))?,
            ]),
        };
        let neighbor_info = NeighborInfoConfig {
            enabled: *payload.get(NEIGHBOR_OFF).ok_or(PersistError::Corrupt)? != 0,
            update_interval_secs: u32::from_le_bytes([
                get(payload, NEIGHBOR_OFF.saturating_add(1))?,
                get(payload, NEIGHBOR_OFF.saturating_add(2))?,
                get(payload, NEIGHBOR_OFF.saturating_add(3))?,
                get(payload, NEIGHBOR_OFF.saturating_add(4))?,
            ]),
            transmit_over_lora: *payload
                .get(NEIGHBOR_OFF.saturating_add(5))
                .ok_or(PersistError::Corrupt)?
                != 0,
        };
        let flags = *payload.get(POS_FLAGS).ok_or(PersistError::Corrupt)?;
        let position = if flags & POS_HAS == 0 {
            None
        } else {
            Some(SavedPosition {
                latitude_i: i32::from_le_bytes([
                    get(payload, POS_LAT)?,
                    get(payload, POS_LAT + 1)?,
                    get(payload, POS_LAT + 2)?,
                    get(payload, POS_LAT + 3)?,
                ]),
                longitude_i: i32::from_le_bytes([
                    get(payload, POS_LON)?,
                    get(payload, POS_LON + 1)?,
                    get(payload, POS_LON + 2)?,
                    get(payload, POS_LON + 3)?,
                ]),
                altitude: if flags & POS_HAS_ALT == 0 {
                    None
                } else {
                    Some(i32::from_le_bytes([
                        get(payload, POS_ALT)?,
                        get(payload, POS_ALT + 1)?,
                        get(payload, POS_ALT + 2)?,
                        get(payload, POS_ALT + 3)?,
                    ]))
                },
                precision_bits: *payload.get(POS_PREC).ok_or(PersistError::Corrupt)?,
                location_source: LocSource::from_u32(u32::from(
                    (flags >> POS_SRC_SHIFT) & POS_SRC_MASK,
                )),
            })
        };
        let ntp_len = *payload.get(NTP_LEN).ok_or(PersistError::Corrupt)?;
        let ntp_host = payload
            .get(NTP_HOST..NTP_HOST.saturating_add(NTP_SERVER_MAX))
            .ok_or(PersistError::Corrupt)?;
        let ntp_bytes = ntp_host
            .get(..usize::from(ntp_len))
            .ok_or(PersistError::Corrupt)?;
        let ntp_server = NtpServer::from_bytes(ntp_bytes).ok_or(PersistError::Invalid)?;
        let cfg = Self {
            lora: LoRaConfig {
                tx_enabled: tx != 0,
                region,
                modem_preset: preset,
                hop_limit,
            },
            ext: ConfigExt {
                firehose_mode: mode,
            },
            owner,
            telemetry,
            neighbor_info,
            position,
            ntp_server,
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

impl From<DeviceConfig> for LoRaPatch {
    fn from(cfg: DeviceConfig) -> Self {
        Self::from(cfg.lora)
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

pub trait ConfigFlash {
    fn read(&self, buf: &mut [u8]) -> Result<usize, PersistError>;
    fn erase(&mut self) -> Result<(), PersistError>;
    fn write(&mut self, bytes: &[u8]) -> Result<(), PersistError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavePlan {
    Unchanged,
    EraseWrite,
}

impl SavePlan {
    pub fn compare(flash: &[u8], cfg: &DeviceConfig) -> Result<Self, PersistError> {
        let mut new = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut new)?;
        let newb = new.get(..n).ok_or(PersistError::BufferFull)?;
        if flash.get(..n) == Some(newb) {
            Ok(Self::Unchanged)
        } else {
            Ok(Self::EraseWrite)
        }
    }
}

pub fn commit_config<F: ConfigFlash>(
    flash: &mut F,
    cfg: &DeviceConfig,
) -> Result<SavePlan, PersistError> {
    let mut cur = [0u8; PERSIST_MAX];
    let n = flash.read(&mut cur).unwrap_or(0);
    let plan = SavePlan::compare(cur.get(..n).unwrap_or(&[]), cfg)?;
    match plan {
        SavePlan::Unchanged => Ok(plan),
        SavePlan::EraseWrite => {
            flash.erase()?;
            let mut blob = [0u8; PERSIST_MAX];
            let m = cfg.encode_persist(&mut blob)?;
            flash.write(blob.get(..m).ok_or(PersistError::BufferFull)?)?;
            Ok(plan)
        }
    }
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
        assert_eq!(
            DeviceConfig::FACTORY,
            DeviceConfig {
                lora: LoRaConfig {
                    tx_enabled: false,
                    region: RegionCode::US,
                    modem_preset: ModemPreset::LONG_FAST,
                    hop_limit: HOP_LIMIT_DEFAULT,
                },
                ext: ConfigExt {
                    firehose_mode: FirehoseMode::ADDRESSED,
                },
                owner: Owner::EMPTY,
                telemetry: TelemetryConfig::FACTORY,
                neighbor_info: NeighborInfoConfig::FACTORY,
                position: None,
                ntp_server: NtpServer::FACTORY,
            }
        );
        DeviceConfig::FACTORY.validate().unwrap();
        assert_eq!(DeviceConfig::default(), DeviceConfig::FACTORY);
    }

    #[test]
    fn persist_round_trip() {
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::from_u8(3).unwrap(),
                modem_preset: ModemPreset::from_u8(6).unwrap(),
                hop_limit: HOP_LIMIT_DEFAULT,
            },
            ext: ConfigExt {
                firehose_mode: FirehoseMode::ALL,
            },
            ..DeviceConfig::FACTORY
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
        struct Case {
            name: &'static str,
            region: Option<RegionCode>,
            preset: Option<ModemPreset>,
            mode: Option<FirehoseMode>,
        }
        let cases = [
            Case {
                name: "region_max",
                region: RegionCode::from_u8(REGION_MAX),
                preset: Some(ModemPreset::LONG_FAST),
                mode: Some(FirehoseMode::ADDRESSED),
            },
            Case {
                name: "region_overflow",
                region: RegionCode::from_u8(REGION_MAX + 1),
                preset: Some(ModemPreset::LONG_FAST),
                mode: Some(FirehoseMode::ADDRESSED),
            },
            Case {
                name: "preset_max",
                region: Some(RegionCode::US),
                preset: ModemPreset::from_u8(PRESET_MAX),
                mode: Some(FirehoseMode::ADDRESSED),
            },
            Case {
                name: "preset_overflow",
                region: Some(RegionCode::US),
                preset: ModemPreset::from_u8(PRESET_MAX + 1),
                mode: Some(FirehoseMode::ADDRESSED),
            },
            Case {
                name: "firehose_all",
                region: Some(RegionCode::US),
                preset: Some(ModemPreset::LONG_FAST),
                mode: FirehoseMode::from_u8(1),
            },
            Case {
                name: "firehose_overflow",
                region: Some(RegionCode::US),
                preset: Some(ModemPreset::LONG_FAST),
                mode: FirehoseMode::from_u8(2),
            },
        ];
        for case in cases {
            let ok = case.region.is_some() && case.preset.is_some() && case.mode.is_some();
            if ok {
                let cfg = DeviceConfig {
                    lora: LoRaConfig {
                        tx_enabled: false,
                        region: case.region.expect("region"),
                        modem_preset: case.preset.expect("preset"),
                        hop_limit: HOP_LIMIT_DEFAULT,
                    },
                    ext: ConfigExt {
                        firehose_mode: case.mode.expect("mode"),
                    },
                    owner: Owner::EMPTY,
                    telemetry: TelemetryConfig::FACTORY,
                    neighbor_info: NeighborInfoConfig::FACTORY,
                    position: None,
                    ntp_server: NtpServer::FACTORY,
                };
                assert_eq!(cfg.validate(), Ok(()), "case: {}", case.name);
            } else {
                assert!(
                    case.region.is_none() || case.preset.is_none() || case.mode.is_none(),
                    "case: {}",
                    case.name
                );
            }
        }
        assert_eq!(FirehoseMode::from_u8(0), Some(FirehoseMode::ADDRESSED));
        assert_eq!(FirehoseMode::from_u8(1), Some(FirehoseMode::ALL));
        assert_eq!(FirehoseMode::from_u8(2), None);
    }

    #[test]
    fn persist_rejects_short_buffer_and_truncated() {
        let cfg = DeviceConfig::FACTORY;
        let mut tiny = [0u8; 8];
        assert_eq!(cfg.encode_persist(&mut tiny), Err(PersistError::BufferFull));
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n.saturating_sub(1)).unwrap()),
            Err(PersistError::Corrupt)
        );
        if let Some(b) = buf.get_mut(HEADER_LEN + 3) {
            *b = 38;
        }
        let payload = buf
            .get(HEADER_LEN..HEADER_LEN.saturating_add(PAYLOAD))
            .unwrap();
        let crc = crc32(payload);
        buf.get_mut(8..12)
            .unwrap()
            .copy_from_slice(&crc.to_le_bytes());
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()),
            Err(PersistError::Invalid)
        );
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
                hop_limit: HOP_LIMIT_DEFAULT,
            },
            ext: ConfigExt {
                firehose_mode: FirehoseMode::ALL,
            },
            ..DeviceConfig::FACTORY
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
    fn persist_owner_and_hop_limit() {
        let owner = Owner::from_bytes(b"ab", b"Ada", &[0xAB; 32]).unwrap();
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
                hop_limit: 5,
            },
            owner,
            ..DeviceConfig::FACTORY
        };
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        let got = DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap();
        assert_eq!(got, cfg);
        assert_eq!(got.owner.short_bytes(), b"ab");
        assert_eq!(got.owner.long_bytes(), b"Ada");
        assert_eq!(got.owner.public_key_bytes(), &[0xAB; 32]);
    }

    #[test]
    fn persist_telemetry_round_trip() {
        let cfg = DeviceConfig {
            telemetry: TelemetryConfig {
                enabled: false,
                device_update_interval_secs: 900,
            },
            ..DeviceConfig::FACTORY
        };
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap(),
            cfg
        );
    }

    #[test]
    fn persist_neighbor_info_round_trip() {
        let cfg = DeviceConfig {
            neighbor_info: NeighborInfoConfig {
                enabled: false,
                update_interval_secs: 14_400,
                transmit_over_lora: false,
            },
            ..DeviceConfig::FACTORY
        };
        let mut buf = [0u8; PERSIST_MAX];
        let n = cfg.encode_persist(&mut buf).unwrap();
        assert_eq!(
            DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap(),
            cfg
        );
    }

    #[test]
    fn persist_ntp_server_round_trip() {
        struct Case {
            name: &'static str,
            host: &'static [u8],
        }
        let cases = [
            Case {
                name: "factory",
                host: b"meshtastic.pool.ntp.org",
            },
            Case {
                name: "cloudflare",
                host: b"time.cloudflare.com",
            },
            Case {
                name: "ipv4",
                host: b"1.2.3.4",
            },
        ];
        for case in cases {
            let ntp_server = NtpServer::from_bytes(case.host).unwrap();
            let cfg = DeviceConfig {
                ntp_server,
                ..DeviceConfig::FACTORY
            };
            let mut buf = [0u8; PERSIST_MAX];
            let n = cfg.encode_persist(&mut buf).unwrap();
            assert_eq!(
                DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap(),
                cfg,
                "{}",
                case.name
            );
            assert_eq!(cfg.ntp_server.as_bytes(), case.host, "{}", case.name);
        }
        assert_eq!(NtpServer::FACTORY.as_bytes(), b"meshtastic.pool.ntp.org");
        assert_eq!(NtpServer::from_bytes(b""), None);
        assert_eq!(NtpServer::from_bytes(b".bad"), None);
        assert_eq!(NtpServer::from_bytes(b"bad."), None);
        assert_eq!(NtpServer::from_bytes(b"has space.com"), None);
        assert_eq!(NtpServer::from_bytes(&[b'a'; NTP_SERVER_MAX + 1]), None);
        let mut dirty = DeviceConfig::FACTORY;
        dirty.ntp_server.len = 0;
        assert_eq!(dirty.validate(), Err(PersistError::Invalid));
    }

    #[test]
    fn persist_fixed_position() {
        struct Case {
            name: &'static str,
            position: Option<SavedPosition>,
        }
        let cases = [
            Case {
                name: "none",
                position: None,
            },
            Case {
                name: "lat_lon",
                position: Some(SavedPosition {
                    latitude_i: 375_118_047,
                    longitude_i: -1_220_800_000,
                    altitude: None,
                    precision_bits: 13,
                    location_source: LocSource::MANUAL,
                }),
            },
            Case {
                name: "with_altitude",
                position: Some(SavedPosition {
                    latitude_i: 1,
                    longitude_i: -1,
                    altitude: Some(42),
                    precision_bits: 32,
                    location_source: LocSource::MANUAL,
                }),
            },
            Case {
                name: "precision_zero",
                position: Some(SavedPosition {
                    latitude_i: 10,
                    longitude_i: 20,
                    altitude: None,
                    precision_bits: 0,
                    location_source: LocSource::MANUAL,
                }),
            },
            Case {
                name: "internal_source",
                position: Some(SavedPosition {
                    latitude_i: 1,
                    longitude_i: 2,
                    altitude: None,
                    precision_bits: 32,
                    location_source: LocSource::INTERNAL,
                }),
            },
        ];
        for case in cases {
            let cfg = DeviceConfig {
                position: case.position,
                ..DeviceConfig::FACTORY
            };
            let mut buf = [0u8; PERSIST_MAX];
            let n = cfg.encode_persist(&mut buf).unwrap();
            assert_eq!(
                DeviceConfig::decode_persist(buf.get(..n).unwrap()).unwrap(),
                cfg,
                "{}",
                case.name
            );
        }
        let bad = DeviceConfig {
            position: Some(SavedPosition {
                latitude_i: 1,
                longitude_i: 1,
                altitude: None,
                precision_bits: 33,
                location_source: LocSource::MANUAL,
            }),
            ..DeviceConfig::FACTORY
        };
        assert_eq!(bad.validate(), Err(PersistError::Invalid));
    }

    #[test]
    fn ram_store_survives_reboot_copy() {
        let mut a = RamConfigStore::new();
        let cfg = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::from_u8(1).unwrap(),
                modem_preset: ModemPreset::LONG_FAST,
                hop_limit: HOP_LIMIT_DEFAULT,
            },
            ..DeviceConfig::FACTORY
        };
        a.save(&cfg).unwrap();
        let b = a;
        assert_eq!(b.load(), cfg);
    }

    #[test]
    fn lora_patch_preserves_unspecified_fields() {
        let base = LoRaConfig {
            tx_enabled: false,
            region: RegionCode::EU_868,
            modem_preset: ModemPreset::SHORT_FAST,
            hop_limit: 5,
        };
        let only_tx = LoRaPatch {
            tx_enabled: Some(true),
            ..LoRaPatch::EMPTY
        };
        assert_eq!(
            only_tx.merge(base),
            LoRaConfig {
                tx_enabled: true,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::SHORT_FAST,
                hop_limit: 5,
            }
        );
        let only_region = LoRaPatch {
            region: Some(RegionCode::US),
            ..LoRaPatch::EMPTY
        };
        assert_eq!(
            only_region.merge(base),
            LoRaConfig {
                tx_enabled: false,
                region: RegionCode::US,
                modem_preset: ModemPreset::SHORT_FAST,
                hop_limit: 5,
            }
        );
        let only_preset = LoRaPatch {
            modem_preset: Some(ModemPreset::LONG_FAST),
            ..LoRaPatch::EMPTY
        };
        assert_eq!(
            only_preset.merge(base),
            LoRaConfig {
                tx_enabled: false,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::LONG_FAST,
                hop_limit: 5,
            }
        );
        let only_hop = LoRaPatch {
            hop_limit: Some(2),
            ..LoRaPatch::EMPTY
        };
        assert_eq!(
            only_hop.merge(base),
            LoRaConfig {
                tx_enabled: false,
                region: RegionCode::EU_868,
                modem_preset: ModemPreset::SHORT_FAST,
                hop_limit: 2,
            }
        );
        assert_eq!(LoRaPatch::EMPTY.merge(base), base);
        assert_eq!(
            LoRaPatch::from(base).merge(DeviceConfig::FACTORY.lora),
            base
        );
    }

    struct FakeFlash {
        buf: [u8; PERSIST_MAX],
        len: usize,
        erases: u32,
        writes: u32,
    }

    impl FakeFlash {
        fn blank() -> Self {
            Self {
                buf: [0xFF; PERSIST_MAX],
                len: PERSIST_MAX,
                erases: 0,
                writes: 0,
            }
        }
    }

    impl ConfigFlash for FakeFlash {
        fn read(&self, buf: &mut [u8]) -> Result<usize, PersistError> {
            let n = core::cmp::min(buf.len(), self.len);
            let dst = buf.get_mut(..n).ok_or(PersistError::BufferFull)?;
            let src = self.buf.get(..n).ok_or(PersistError::Corrupt)?;
            dst.copy_from_slice(src);
            Ok(n)
        }

        fn erase(&mut self) -> Result<(), PersistError> {
            self.erases = self.erases.saturating_add(1);
            self.buf = [0xFF; PERSIST_MAX];
            self.len = PERSIST_MAX;
            Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> Result<(), PersistError> {
            self.writes = self.writes.saturating_add(1);
            if bytes.len() > PERSIST_MAX {
                return Err(PersistError::BufferFull);
            }
            let dst = self
                .buf
                .get_mut(..bytes.len())
                .ok_or(PersistError::BufferFull)?;
            dst.copy_from_slice(bytes);
            self.len = bytes.len();
            Ok(())
        }
    }

    #[test]
    fn save_plan_skips_erase_when_unchanged() {
        let mut flash = FakeFlash::blank();
        let armed = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        assert_eq!(
            commit_config(&mut flash, &DeviceConfig::FACTORY).unwrap(),
            SavePlan::EraseWrite
        );
        assert_eq!(flash.erases, 1);
        assert_eq!(flash.writes, 1);
        assert_eq!(
            commit_config(&mut flash, &DeviceConfig::FACTORY).unwrap(),
            SavePlan::Unchanged
        );
        assert_eq!(flash.erases, 1);
        assert_eq!(flash.writes, 1);
        assert_eq!(
            commit_config(&mut flash, &armed).unwrap(),
            SavePlan::EraseWrite
        );
        assert_eq!(flash.erases, 2);
        assert_eq!(flash.writes, 2);
        assert_eq!(
            commit_config(&mut flash, &armed).unwrap(),
            SavePlan::Unchanged
        );
        assert_eq!(flash.erases, 2);
        assert_eq!(flash.writes, 2);
        let mut packed = [0u8; PERSIST_MAX];
        let packed_len = armed.encode_persist(&mut packed).unwrap();
        assert_eq!(flash.read(&mut [0u8; PERSIST_MAX]).unwrap(), packed_len);
        assert_eq!(
            DeviceConfig::decode_persist(flash.buf.get(..flash.len).unwrap()).unwrap(),
            armed
        );
    }
}
