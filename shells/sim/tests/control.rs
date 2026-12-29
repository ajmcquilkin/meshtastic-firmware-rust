// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_data::{
    ConfigKind, ConfigStore, DeviceConfig, LoRaConfig, ModemPreset, RamConfigStore, RegionCode,
};
use mesh_shell_shared::contract::{
    assert_config_persists_across_reboot, assert_control_boot_tx_inhibited, assert_control_handle,
};
use mesh_shell_shared::control::{Command, ControlError, Device, Outcome, handle};

struct SimDevice {
    store: RamConfigStore,
    queued: usize,
}

impl SimDevice {
    fn new(store: RamConfigStore) -> Self {
        Self { store, queued: 0 }
    }
}

impl Device for SimDevice {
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
        1
    }
    fn ipv4(&self) -> Option<[u8; 4]> {
        None
    }
}

fn armed() -> DeviceConfig {
    DeviceConfig {
        lora: LoRaConfig {
            tx_enabled: true,
            region: RegionCode::US,
            modem_preset: ModemPreset::LONG_FAST,
        },
    }
}

#[test]
fn sim_config_set_get_validate_persist() {
    let mut dev = SimDevice::new(RamConfigStore::new());
    assert_control_boot_tx_inhibited(&dev).unwrap();
    assert_control_handle(
        &mut dev,
        Command::SetConfig(armed()),
        Ok(Outcome::ConfigSet),
    )
    .unwrap();
    assert!(dev.config().lora.tx_enabled);
    assert_control_handle(
        &mut dev,
        Command::GetConfig(ConfigKind::Lora),
        Ok(Outcome::Config),
    )
    .unwrap();
    let store = dev.store;
    let rebooted = SimDevice::new(store);
    assert_config_persists_across_reboot(&rebooted, armed()).unwrap();
    assert_eq!(
        handle(
            &mut SimDevice::new(RamConfigStore::new()),
            Command::SendText(b"")
        ),
        Err(ControlError::Invalid)
    );
}
