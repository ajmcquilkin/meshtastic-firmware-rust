// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_data::{
    ConfigExt, ConfigKind, ConfigStore, DeviceConfig, FirehoseMode, LoRaConfig, ModemPreset, Owner,
    RamConfigStore, RegionCode,
};
use mesh_node::{ClientTime, CoarseTime, TimeQuality, TimeSource, UnixMillis};
use mesh_shell_shared::contract::{
    assert_config_persists_across_reboot, assert_control_boot_tx_inhibited, assert_control_handle,
};
use mesh_shell_shared::control::{
    Command, ControlError, Device, MeshrsCommand, MeshrsOutcome, Outcome, handle, handle_meshrs,
};

struct HostDevice {
    store: RamConfigStore,
    queued: usize,
    time: ClientTime,
}

impl HostDevice {
    fn new(store: RamConfigStore) -> Self {
        Self {
            store,
            queued: 0,
            time: ClientTime::MISSING,
        }
    }
}

impl Device for HostDevice {
    fn config(&self) -> DeviceConfig {
        self.store.load()
    }
    fn set_config(&mut self, cfg: DeviceConfig) -> Result<(), ControlError> {
        self.store.save(&cfg).map_err(|_| ControlError::Invalid)
    }
    fn lora_rssi_dbm(&self) -> i16 {
        0
    }
    fn lora_snr_quarter(&self) -> i8 {
        0
    }
    fn queue_packet(&mut self, pkt: mesh_data::ClientPacket<'_>) -> Result<(), ControlError> {
        if pkt.channel != 0 {
            return Err(ControlError::Invalid);
        }
        self.queued = self.queued.saturating_add(1);
        Ok(())
    }
    fn snapshot_logs(&self, _out: &mut [u8]) -> usize {
        0
    }
    fn node_num(&self) -> u32 {
        10
    }
    fn ipv4(&self) -> Option<[u8; 4]> {
        Some([127, 0, 0, 1])
    }
    fn client_time(&self) -> ClientTime {
        self.time
    }
    fn set_client_time(&mut self, time: ClientTime) -> Result<(), ControlError> {
        self.time = time;
        Ok(())
    }
}

fn armed() -> DeviceConfig {
    DeviceConfig {
        lora: LoRaConfig {
            tx_enabled: true,
            region: RegionCode::EU_868,
            modem_preset: ModemPreset::SHORT_FAST,
            hop_limit: mesh_data::HOP_LIMIT_DEFAULT,
        },
        ..DeviceConfig::FACTORY
    }
}

#[test]
fn host_config_set_get_validate_persist() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    assert_control_boot_tx_inhibited(&dev).unwrap();
    assert_eq!(dev.config(), DeviceConfig::FACTORY);
    assert_control_handle(
        &mut dev,
        Command::SetConfig(armed().into()),
        Ok(Outcome::ConfigSet),
    )
    .unwrap();
    assert_eq!(dev.config(), armed());
    assert_control_handle(
        &mut dev,
        Command::GetConfig(ConfigKind::Lora),
        Ok(Outcome::Config),
    )
    .unwrap();
    let store = dev.store;
    let rebooted = HostDevice::new(store);
    assert_config_persists_across_reboot(&rebooted, armed()).unwrap();
    let mut blank = HostDevice::new(RamConfigStore::new());
    assert_eq!(
        handle(&mut blank, Command::SetConfig(DeviceConfig::FACTORY.into())),
        Ok(Outcome::ConfigSet)
    );
    assert!(!blank.config().lora.tx_enabled);
}

#[test]
fn host_config_ext_set_get_persist_and_stock_does_not_own_it() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    let ext = ConfigExt {
        firehose_mode: FirehoseMode::ALL,
    };
    assert_eq!(
        handle_meshrs(&mut dev, MeshrsCommand::SetConfigExt(ext)),
        Ok(MeshrsOutcome::ConfigExtSet)
    );
    assert_eq!(dev.config().ext, ext);
    handle(&mut dev, Command::SetConfig(armed().into())).unwrap();
    assert_eq!(dev.config().ext.firehose_mode, FirehoseMode::ALL);
    let rebooted = HostDevice::new(dev.store);
    assert_eq!(rebooted.config().ext.firehose_mode, FirehoseMode::ALL);
    assert_eq!(rebooted.config().lora.region, RegionCode::EU_868);
}

#[test]
fn host_set_owner_persists_across_reboot() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    let owner = Owner::from_bytes(b"ab", b"Ada", &[0x11; 32]).unwrap();
    assert_eq!(
        handle(&mut dev, Command::SetOwner(owner)),
        Ok(Outcome::OwnerSet)
    );
    assert_eq!(dev.config().owner, owner);
    handle(&mut dev, Command::SetConfig(armed().into())).unwrap();
    assert_eq!(dev.config().owner, owner);
    let rebooted = HostDevice::new(dev.store);
    assert_eq!(rebooted.config().owner, owner);
}

#[test]
fn host_set_fixed_position_persists_across_reboot() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    let pos = mesh_data::SavedPosition {
        latitude_i: 375_118_047,
        longitude_i: -1_220_800_000,
        altitude: None,
        precision_bits: 13,
        location_source: mesh_data::LocSource::MANUAL,
    };
    assert_eq!(
        handle(&mut dev, Command::SetFixedPosition(pos)),
        Ok(Outcome::PositionSet)
    );
    assert_eq!(dev.config().position, Some(pos));
    handle(&mut dev, Command::SetConfig(armed().into())).unwrap();
    assert_eq!(dev.config().position, Some(pos));
    let rebooted = HostDevice::new(dev.store);
    assert_eq!(rebooted.config().position, Some(pos));
}

#[test]
fn host_client_set_time_is_coarse() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    let unix = UnixMillis::from_secs(1_700_000_000);
    assert_eq!(
        handle(&mut dev, Command::SetTime(unix)),
        Ok(Outcome::TimeSet)
    );
    assert_eq!(
        (
            dev.client_time(),
            dev.client_time().now_unix(),
            dev.client_time().require_precise(),
        ),
        (
            ClientTime::from_unix(unix),
            Some((unix, TimeQuality::ClientSet)),
            Err(CoarseTime::Quality(TimeQuality::ClientSet)),
        )
    );
}
