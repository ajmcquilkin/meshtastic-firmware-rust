// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use mesh_data::{DeviceConfig, PERSIST_MAX, SavePlan};
use mesh_node::ClientTime;
use mesh_shell_shared::control::ControlError;

use crate::net::FlashMutex;

pub(crate) const FLASH_START: u32 = 0x000F_2000;
pub(crate) const FLASH_END: u32 = 0x000F_3000;

static LIVE: Mutex<CriticalSectionRawMutex, RefCell<DeviceConfig>> =
    Mutex::new(RefCell::new(DeviceConfig::FACTORY));
static CLIENT_TIME: Mutex<CriticalSectionRawMutex, RefCell<ClientTime>> =
    Mutex::new(RefCell::new(ClientTime::MISSING));

pub(crate) fn live() -> DeviceConfig {
    LIVE.lock(|c| *c.borrow())
}

pub(crate) fn apply_live(cfg: DeviceConfig) {
    LIVE.lock(|c| *c.borrow_mut() = cfg);
}

pub(crate) fn client_time() -> ClientTime {
    CLIENT_TIME.lock(|c| *c.borrow())
}

pub(crate) fn apply_client_time(time: ClientTime) {
    CLIENT_TIME.lock(|c| *c.borrow_mut() = time);
}

pub(crate) fn tx_enabled() -> bool {
    live().lora.tx_enabled
}

pub(crate) async fn load(flash: &FlashMutex) -> DeviceConfig {
    let mut buf = [0u8; PERSIST_MAX];
    {
        let mut nvm = flash.lock().await;
        if nvm.read(FLASH_START, &mut buf).await.is_err() {
            return DeviceConfig::FACTORY;
        }
    }
    DeviceConfig::decode_persist(&buf).unwrap_or(DeviceConfig::FACTORY)
}

pub(crate) async fn save(flash: &FlashMutex, cfg: &DeviceConfig) -> Result<(), ControlError> {
    cfg.validate().map_err(|_| ControlError::Invalid)?;
    let mut current = [0u8; PERSIST_MAX];
    {
        let mut nvm = flash.lock().await;
        let _ = nvm.read(FLASH_START, &mut current).await;
    }
    match SavePlan::compare(&current, cfg).map_err(|_| ControlError::Invalid)? {
        SavePlan::Unchanged => Ok(()),
        SavePlan::EraseWrite => {
            let mut blob = [0u8; PERSIST_MAX];
            let n = cfg
                .encode_persist(&mut blob)
                .map_err(|_| ControlError::Invalid)?;
            let padded = n.checked_add(3).ok_or(ControlError::Invalid)? & !3usize;
            if padded > PERSIST_MAX || padded == 0 {
                return Err(ControlError::Invalid);
            }
            let mut nvm = flash.lock().await;
            nvm.erase(FLASH_START, FLASH_END)
                .await
                .map_err(|_| ControlError::Busy)?;
            let slice = blob.get(..padded).ok_or(ControlError::Invalid)?;
            nvm.write(FLASH_START, slice)
                .await
                .map_err(|_| ControlError::Busy)?;
            Ok(())
        }
    }
}
