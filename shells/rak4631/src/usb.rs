// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_futures::join::join;
use embassy_nrf::Peri;
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, Config};
use mesh_data::{
    FrameDecoder, MAX_TO_FROM_RADIO, encode_frame, looks_like_mota, looks_like_phoneapi,
};
use mesh_rak4631_ota::{HEADER_LEN, Header, ImageSource, OtaError, read_exact};
use mesh_shell_shared::control::{
    Device, Outcome, encode_phone_outcome, encode_want_config_frames, handle, to_command_bytes,
};

use crate::device::{self, BoardDevice};
use crate::logbuf;
use crate::net::FlashMutex;
use crate::ota_apply::apply_ota;

type Cdc<'d> = CdcAcmClass<'d, Driver<'d, HardwareVbusDetect>>;

#[embassy_executor::task]
pub async fn usb_task(usbd: Peri<'static, USBD>, flash: &'static FlashMutex) {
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
            let _ = handle_cdc(&mut class, flash).await;
        }
    };
    join(usb.run(), work).await;
}

struct CdcSrc<'a, 'd> {
    class: &'a mut Cdc<'d>,
    prefix: [u8; 64],
    prefix_len: usize,
    prefix_off: usize,
    pkt: [u8; 64],
    len: usize,
    off: usize,
}

impl ImageSource for CdcSrc<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, OtaError> {
        if self.prefix_off < self.prefix_len {
            let src = self
                .prefix
                .get(self.prefix_off..self.prefix_len)
                .unwrap_or(&[]);
            let n = core::cmp::min(buf.len(), src.len());
            let dst = buf.get_mut(..n).ok_or(OtaError::Align)?;
            let src = src.get(..n).ok_or(OtaError::Align)?;
            dst.copy_from_slice(src);
            self.prefix_off = self.prefix_off.saturating_add(n);
            return Ok(n);
        }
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

async fn handle_cdc<'d>(class: &mut Cdc<'d>, flash: &'static FlashMutex) -> Result<(), ()> {
    let mut peek = [0u8; 64];
    let mut n = 0usize;
    while n < 4 {
        let mut pkt = [0u8; 64];
        let got = match class.read_packet(&mut pkt).await {
            Ok(0) | Err(EndpointError::Disabled) => return Err(()),
            Err(EndpointError::BufferOverflow) => return Err(()),
            Ok(g) => g,
        };
        let src = pkt.get(..got).ok_or(())?;
        let dst = peek.get_mut(n..).ok_or(())?;
        let take = core::cmp::min(dst.len(), src.len());
        let d = dst.get_mut(..take).ok_or(())?;
        let s = src.get(..take).ok_or(())?;
        d.copy_from_slice(s);
        n = n.saturating_add(take);
        if n >= 2 && looks_like_phoneapi(peek.get(..n).unwrap_or(&[])) {
            break;
        }
        if n >= 4 {
            break;
        }
    }
    let prefix = peek.get(..n).unwrap_or(&[]);
    if looks_like_phoneapi(prefix) {
        return handle_phoneapi(class, prefix).await;
    }
    if looks_like_mota(prefix) {
        return handle_ota(class, prefix, flash).await;
    }
    write_err(class, b"magic").await;
    Err(())
}

async fn handle_ota<'d>(
    class: &mut Cdc<'d>,
    prefix: &[u8],
    flash: &'static FlashMutex,
) -> Result<(), ()> {
    let mut pre = [0u8; 64];
    let pn = core::cmp::min(prefix.len(), pre.len());
    if let (Some(d), Some(s)) = (pre.get_mut(..pn), prefix.get(..pn)) {
        d.copy_from_slice(s);
    }
    let mut src = CdcSrc {
        class,
        prefix: pre,
        prefix_len: pn,
        prefix_off: 0,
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
            device::reboot();
        }
        Err(e) => {
            write_cdc(src.class, e).await;
            Err(())
        }
    }
}

async fn handle_phoneapi<'d>(class: &mut Cdc<'d>, prefix: &[u8]) -> Result<(), ()> {
    let mut dev = BoardDevice::new(None);
    let mut dec = FrameDecoder::new();
    for b in prefix {
        feed_phone(class, &mut dev, &mut dec, *b).await?;
    }
    loop {
        let mut pkt = [0u8; 64];
        let n = match class.read_packet(&mut pkt).await {
            Ok(0) | Err(EndpointError::Disabled) => return Ok(()),
            Err(EndpointError::BufferOverflow) => return Err(()),
            Ok(n) => n,
        };
        let chunk = pkt.get(..n).unwrap_or(&[]);
        for b in chunk {
            feed_phone(class, &mut dev, &mut dec, *b).await?;
        }
    }
}

async fn feed_phone<'d>(
    class: &mut Cdc<'d>,
    dev: &mut BoardDevice,
    dec: &mut FrameDecoder,
    byte: u8,
) -> Result<(), ()> {
    match dec.push(byte) {
        Ok(Some(payload)) => {
            let mut local = [0u8; MAX_TO_FROM_RADIO];
            let n = payload.len();
            let dst = local.get_mut(..n).ok_or(())?;
            dst.copy_from_slice(payload);
            apply_phone(class, dev, dst).await
        }
        Ok(None) => Ok(()),
        Err(_) => Err(()),
    }
}

async fn apply_phone<'d>(
    class: &mut Cdc<'d>,
    dev: &mut BoardDevice,
    payload: &[u8],
) -> Result<(), ()> {
    let cmd = to_command_bytes(payload).map_err(|_| ())?;
    let outcome = handle(dev, cmd).map_err(|_| ())?;
    write_phone_outcome(class, dev, outcome).await?;
    if outcome == Outcome::Reboot {
        device::reboot();
    }
    Ok(())
}

async fn write_phone_outcome<'d>(
    class: &mut Cdc<'d>,
    dev: &BoardDevice,
    outcome: Outcome,
) -> Result<(), ()> {
    if let Outcome::ConfigNonce(nonce) = outcome {
        let mut packed = [0u8; 256];
        let lens = encode_want_config_frames(dev, nonce, &mut packed).map_err(|_| ())?;
        let mut off = 0usize;
        for n in lens {
            let payload = packed.get(off..off.saturating_add(n)).ok_or(())?;
            write_framed(class, payload).await?;
            off = off.saturating_add(n);
        }
        return Ok(());
    }
    let mut logs = [0u8; 256];
    let n = if outcome == Outcome::Logs {
        dev.snapshot_logs(&mut logs)
    } else {
        0
    };
    let logs = logs.get(..n).unwrap_or(&[]);
    let mut payload = [0u8; 256];
    let pn = encode_phone_outcome(dev, outcome, logs, &mut payload).map_err(|_| ())?;
    if pn == 0 {
        return Ok(());
    }
    write_framed(class, payload.get(..pn).unwrap_or(&[])).await
}

async fn write_framed<'d>(class: &mut Cdc<'d>, payload: &[u8]) -> Result<(), ()> {
    let mut framed = [0u8; 260];
    let n = encode_frame(payload, &mut framed).map_err(|_| ())?;
    write_chunks(class, framed.get(..n).unwrap_or(&[])).await
}

async fn write_chunks<'d>(class: &mut Cdc<'d>, bytes: &[u8]) -> Result<(), ()> {
    let mut off = 0usize;
    while off < bytes.len() {
        let take = core::cmp::min(64, bytes.len().saturating_sub(off));
        let chunk = bytes.get(off..off.saturating_add(take)).ok_or(())?;
        class.write_packet(chunk).await.map_err(|_| ())?;
        off = off.saturating_add(take);
    }
    Ok(())
}

async fn write_ok<'d>(class: &mut Cdc<'d>) {
    let _ = class.write_packet(b"OK\n").await;
}

async fn write_err<'d>(class: &mut Cdc<'d>, msg: &[u8]) {
    let mut buf = [0u8; 16];
    let mut pos = 0usize;
    pos = copy(&mut buf, pos, b"ERR ");
    pos = copy(&mut buf, pos, msg);
    pos = copy(&mut buf, pos, b"\n");
    if let Some(slice) = buf.get(..pos) {
        let _ = class.write_packet(slice).await;
    }
}

async fn write_cdc<'d>(class: &mut Cdc<'d>, err: OtaError) {
    write_err(class, err.as_str().as_bytes()).await;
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
