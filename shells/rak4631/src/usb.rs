// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_futures::join::join;
use embassy_nrf::Peri;
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, Config};

use crate::logbuf;
use crate::net::FlashMutex;
use crate::stream::{self, Port};

type Cdc<'d> = CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>;

struct CdcPort<'a, 'd> {
    class: &'a mut Cdc<'d>,
    pkt: [u8; 64],
    len: usize,
    off: usize,
}

impl Port for CdcPort<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        if self.off >= self.len {
            match self.class.read_packet(&mut self.pkt).await {
                Ok(0) | Err(EndpointError::Disabled) => return Ok(0),
                Err(EndpointError::BufferOverflow) => return Err(()),
                Ok(n) => {
                    self.len = n;
                    self.off = 0;
                }
            }
        }
        let avail = self.len.saturating_sub(self.off);
        let n = core::cmp::min(buf.len(), avail);
        let src = self
            .pkt
            .get(self.off..self.off.saturating_add(n))
            .ok_or(())?;
        let dst = buf.get_mut(..n).ok_or(())?;
        dst.copy_from_slice(src);
        self.off = self.off.saturating_add(n);
        Ok(n)
    }

    async fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()> {
        let mut off = 0usize;
        while off < bytes.len() {
            let take = core::cmp::min(64, bytes.len().saturating_sub(off));
            let chunk = bytes.get(off..off.saturating_add(take)).ok_or(())?;
            self.class.write_packet(chunk).await.map_err(|_| ())?;
            off = off.saturating_add(take);
        }
        Ok(())
    }

    fn ota_ok_payload(&self) -> &'static [u8] {
        b"OK\n"
    }
}

#[embassy_executor::task]
pub(crate) async fn usb_task(usbd: Peri<'static, USBD>, flash: &'static FlashMutex) {
    let driver = Driver::new(usbd, crate::Irqs, HardwareVbusDetect::new(crate::Irqs));
    let mut config = Config::new(0x1209, 0x4631);
    config.manufacturer = Some("meshtastic-rust");
    config.product = Some("mesh-rak4631");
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

    let work = async {
        loop {
            class.wait_connection().await;
            logbuf::log(b"usb cdc");
            let mut port = CdcPort {
                class: &mut class,
                pkt: [0; 64],
                len: 0,
                off: 0,
            };
            let _ = stream::serve(&mut port, flash, None).await;
        }
    };
    join(usb.run(), work).await;
}
