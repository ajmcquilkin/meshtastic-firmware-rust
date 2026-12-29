// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_futures::join::join;
use embassy_nrf::Peri;
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, Config};
use mesh_rak4631_ota::{HEADER_LEN, Header, ImageSource, OtaError, read_exact};

use crate::logbuf;
use crate::net::FlashMutex;
use crate::ota_apply::apply_ota;

#[embassy_executor::task]
pub async fn usb_ota_task(usbd: Peri<'static, USBD>, flash: &'static FlashMutex) {
    let driver = Driver::new(usbd, crate::Irqs, HardwareVbusDetect::new(crate::Irqs));
    let mut config = Config::new(0x1209, 0x4631);
    config.manufacturer = Some("meshtastic-rust");
    config.product = Some("mesh-rak4631 OTA");
    config.serial_number = Some("rak4631");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 256];
    let mut msos_descriptor = [0u8; 256];
    let mut control_buf = [0u8; 64];
    let mut state = State::new();

    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    let mut class = CdcAcmClass::new(&mut builder, &mut state, 64);
    let mut usb = builder.build();

    let ota = async {
        loop {
            class.wait_connection().await;
            logbuf::log(b"usb cdc");
            let _ = handle_cdc(&mut class, flash).await;
        }
    };
    join(usb.run(), ota).await;
}

struct CdcSrc<'a, 'd> {
    class: &'a mut CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>,
    pkt: [u8; 64],
    len: usize,
    off: usize,
}

impl ImageSource for CdcSrc<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, OtaError> {
        if self.off >= self.len {
            match self.class.read_packet(&mut self.pkt).await {
                Ok(0) => return Ok(0),
                Ok(n) => {
                    self.len = n;
                    self.off = 0;
                }
                Err(EndpointError::Disabled) => return Ok(0),
                Err(EndpointError::BufferOverflow) => return Err(OtaError::Source),
            }
        }
        let avail = self.len.saturating_sub(self.off);
        let n = core::cmp::min(buf.len(), avail);
        let src = self
            .pkt
            .get(self.off..self.off.saturating_add(n))
            .ok_or(OtaError::Align)?;
        let dst = buf.get_mut(..n).ok_or(OtaError::Align)?;
        dst.copy_from_slice(src);
        self.off = self.off.saturating_add(n);
        Ok(n)
    }
}

async fn handle_cdc<'d>(
    class: &mut CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>,
    flash: &'static FlashMutex,
) -> Result<(), ()> {
    let mut src = CdcSrc {
        class,
        pkt: [0; 64],
        len: 0,
        off: 0,
    };
    let mut hdr_buf = [0u8; HEADER_LEN];
    if let Err(e) = read_exact(&mut src, &mut hdr_buf).await {
        write_cdc(src.class, e).await;
        return Err(());
    }
    let header = match Header::decode(&hdr_buf) {
        Ok(h) => h,
        Err(e) => {
            write_cdc(src.class, e).await;
            return Err(());
        }
    };
    match apply_ota(&mut src, flash, &header).await {
        Ok(()) => {
            logbuf::log(b"usb ota marked");
            write_ok(src.class).await;
            cortex_m::peripheral::SCB::sys_reset();
        }
        Err(e) => {
            write_cdc(src.class, e).await;
            Err(())
        }
    }
}

async fn write_ok<'d>(class: &mut CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>) {
    let _ = class.write_packet(b"OK\n").await;
}

async fn write_cdc<'d>(class: &mut CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>, err: OtaError) {
    let mut msg = [0u8; 16];
    let mut pos = 0usize;
    pos = copy(&mut msg, pos, b"ERR ");
    pos = copy(&mut msg, pos, err.as_str().as_bytes());
    pos = copy(&mut msg, pos, b"\n");
    if let Some(slice) = msg.get(..pos) {
        let _ = class.write_packet(slice).await;
    }
}

fn copy(buf: &mut [u8], pos: usize, bytes: &[u8]) -> usize {
    let Some(dst) = buf.get_mut(pos..) else {
        return pos;
    };
    let n = core::cmp::min(dst.len(), bytes.len());
    if let (Some(d), Some(s)) = (dst.get_mut(..n), bytes.get(..n)) {
        d.copy_from_slice(s);
        return pos.saturating_add(n);
    }
    pos
}
