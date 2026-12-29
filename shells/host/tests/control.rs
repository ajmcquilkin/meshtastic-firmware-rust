// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::{
    ConfigKind, ConfigStore, DeviceConfig, LoRaConfig, ModemPreset, RamConfigStore, RegionCode,
};
use mesh_shell_shared::contract::{
    assert_config_persists_across_reboot, assert_control_boot_tx_inhibited, assert_control_handle,
};
use mesh_shell_shared::control::{Command, ControlError, Device, Outcome, handle};

struct HostDevice {
    store: RamConfigStore,
    queued: usize,
}

impl HostDevice {
    fn new(store: RamConfigStore) -> Self {
        Self { store, queued: 0 }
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
    fn queue_text(&mut self, text: &[u8]) -> Result<(), ControlError> {
        if text.is_empty() {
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
}

fn armed() -> DeviceConfig {
    DeviceConfig {
        lora: LoRaConfig {
            tx_enabled: true,
            region: RegionCode::EU_868,
            modem_preset: ModemPreset::SHORT_FAST,
        },
    }
}

#[test]
fn host_config_set_get_validate_persist() {
    let mut dev = HostDevice::new(RamConfigStore::new());
    assert_control_boot_tx_inhibited(&dev).unwrap();
    assert_eq!(dev.config(), DeviceConfig::FACTORY);
    assert_control_handle(
        &mut dev,
        Command::SetConfig(armed()),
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
        handle(&mut blank, Command::SetConfig(DeviceConfig::FACTORY)),
        Ok(Outcome::ConfigSet)
    );
    assert!(!blank.config().lora.tx_enabled);
}
