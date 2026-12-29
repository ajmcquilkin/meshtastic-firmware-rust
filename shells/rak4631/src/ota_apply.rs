// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_boot::{FirmwareUpdater, FirmwareUpdaterError};
use embassy_boot_nrf::FirmwareUpdaterConfig;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embedded_storage_async::nor_flash::NorFlash;
use mesh_rak4631_ota::{
    ACTIVE_BYTES, FirmwareSink, Header, ImageSource, OtaError, PUBKEY_LEN, SIGNATURE_LEN, receive,
};

use crate::net::FlashMutex;
use crate::ota_key::VERIFY_PUBKEY;

static OTA_LOCK: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());

struct UpdaterSink<'d, DFU: NorFlash, STATE: NorFlash> {
    updater: FirmwareUpdater<'d, DFU, STATE>,
}

impl<'d, DFU: NorFlash, STATE: NorFlash> FirmwareSink for UpdaterSink<'d, DFU, STATE> {
    async fn write_firmware(&mut self, offset: usize, data: &[u8]) -> Result<(), OtaError> {
        self.updater
            .write_firmware(offset, data)
            .await
            .map_err(map_fw_err)
    }

    async fn verify_and_mark_updated(
        &mut self,
        public_key: &[u8; PUBKEY_LEN],
        signature: &[u8; SIGNATURE_LEN],
        update_len: u32,
    ) -> Result<(), OtaError> {
        self.updater
            .verify_and_mark_updated(public_key, signature, update_len)
            .await
            .map_err(map_fw_err)
    }
}

fn map_fw_err(err: FirmwareUpdaterError) -> OtaError {
    match err {
        FirmwareUpdaterError::Signature(_) => OtaError::Signature,
        FirmwareUpdaterError::Flash(_) | FirmwareUpdaterError::BadState => OtaError::Write,
    }
}

pub(crate) async fn apply_ota<S: ImageSource>(
    src: &mut S,
    flash: &'static FlashMutex,
    header: &Header,
) -> Result<(), OtaError> {
    let Ok(_guard) = OTA_LOCK.try_lock() else {
        return Err(OtaError::Busy);
    };
    let image_len = usize::try_from(header.image_len).map_err(|_| OtaError::Oversize)?;
    let config = FirmwareUpdaterConfig::from_linkerfile(flash, flash);
    let mut magic = [0u8; 4];
    let updater = FirmwareUpdater::new(config, &mut magic);
    let sink = UpdaterSink { updater };
    receive(
        src,
        sink,
        image_len,
        ACTIVE_BYTES,
        header.crc32,
        &VERIFY_PUBKEY,
        &header.signature,
    )
    .await
}
