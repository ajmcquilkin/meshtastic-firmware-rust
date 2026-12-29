// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_futures::select::{Either, select};
use mesh_data::{
    FrameDecoder, FrameKind, MAX_TO_FROM_RADIO, MOTA_MAGIC, MeshrsFromRadio, START1, StreamKind,
    StreamScan, encode_frame_kind, encode_meshrs_from_radio, encode_meshrs_heard,
    encode_stock_packet,
};
use mesh_rak4631_ota::{HEADER_LEN, Header, ImageSource, OtaError, read_exact};
use mesh_shell_shared::control::{
    Device, MeshrsOutcome, Outcome, encode_log_record_line, encode_meshrs_outcome,
    encode_phone_outcome, encode_want_config_complete, encode_want_config_frames,
    format_time_status, from_meshrs_bytes, handle, handle_meshrs, next_log_line, to_command_bytes,
};

use crate::device::{self, BoardDevice};
use crate::heard;
use crate::logbuf;
use crate::net::FlashMutex;
use crate::ota_apply::apply_ota;
use crate::persist;

pub(crate) trait Port {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()>;
    async fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()>;
    fn prepare_ota(&mut self) {}
    fn ota_ok_payload(&self) -> &'static [u8] {
        &[]
    }
}

struct Session {
    meshrs: bool,
    radio_id: u32,
}

struct Prefixed<'a, P: Port> {
    port: &'a mut P,
    prefix: [u8; 256],
    prefix_len: usize,
    prefix_off: usize,
}

impl<P: Port> ImageSource for Prefixed<'_, P> {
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
        self.port.read(buf).await.map_err(|_| OtaError::Source)
    }
}

pub(crate) async fn serve<P: Port>(
    port: &mut P,
    flash: &'static FlashMutex,
    ipv4: Option<[u8; 4]>,
) -> Result<(), ()> {
    let mut scan = StreamScan::new();
    let mut buf = [0u8; 256];
    loop {
        let n = port.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let chunk = buf.get(..n).unwrap_or(&[]);
        for (i, &b) in chunk.iter().enumerate() {
            match scan.push(b) {
                Some(StreamKind::PhoneApi) => {
                    let rest = chunk.get(i.saturating_add(1)..).unwrap_or(&[]);
                    return phone(port, rest, ipv4, flash, FrameKind::PhoneApi).await;
                }
                Some(StreamKind::Meshrs) => {
                    let rest = chunk.get(i.saturating_add(1)..).unwrap_or(&[]);
                    return phone(port, rest, ipv4, flash, FrameKind::Meshrs).await;
                }
                Some(StreamKind::Mota) => {
                    let rest = chunk.get(i.saturating_add(1)..).unwrap_or(&[]);
                    return ota(port, rest, flash).await;
                }
                None => {}
            }
        }
    }
}

async fn phone<P: Port>(
    port: &mut P,
    rest: &[u8],
    ipv4: Option<[u8; 4]>,
    flash: &'static FlashMutex,
    kind: FrameKind,
) -> Result<(), ()> {
    let mut dev = BoardDevice::new(ipv4);
    let mut dec = FrameDecoder::new();
    let mut sess = Session {
        meshrs: false,
        radio_id: 100,
    };
    for b in [START1, kind.start2()] {
        feed(port, &mut dev, &mut dec, &mut sess, flash, b).await?;
    }
    for &b in rest {
        feed(port, &mut dev, &mut dec, &mut sess, flash, b).await?;
    }
    heard::poke();
    drain(port, &dev, &mut sess).await?;
    let mut buf = [0u8; 256];
    loop {
        match select(port.read(&mut buf), heard::NOTE.wait()).await {
            Either::First(Ok(0)) => return Ok(()),
            Either::First(Err(_)) => return Err(()),
            Either::First(Ok(n)) => {
                let chunk = buf.get(..n).unwrap_or(&[]);
                for &b in chunk {
                    feed(port, &mut dev, &mut dec, &mut sess, flash, b).await?;
                }
            }
            Either::Second(()) => drain(port, &dev, &mut sess).await?,
        }
    }
}

async fn feed<P: Port>(
    port: &mut P,
    dev: &mut BoardDevice,
    dec: &mut FrameDecoder,
    sess: &mut Session,
    flash: &'static FlashMutex,
    byte: u8,
) -> Result<(), ()> {
    match dec.push(byte) {
        Ok(Some(frame)) => {
            let mut local = [0u8; MAX_TO_FROM_RADIO];
            let n = frame.payload.len();
            let dst = local.get_mut(..n).ok_or(())?;
            dst.copy_from_slice(frame.payload);
            match frame.kind {
                FrameKind::PhoneApi => apply_phone(port, dev, flash, dst).await,
                FrameKind::Meshrs => apply_meshrs(port, dev, sess, flash, dst).await,
            }
        }
        Ok(None) => Ok(()),
        Err(_) => Err(()),
    }
}

async fn apply_phone<P: Port>(
    port: &mut P,
    dev: &mut BoardDevice,
    flash: &'static FlashMutex,
    payload: &[u8],
) -> Result<(), ()> {
    let cmd = to_command_bytes(payload).map_err(|_| ())?;
    let outcome = handle(dev, cmd).map_err(|_| ())?;
    if matches!(
        outcome,
        Outcome::ConfigSet | Outcome::OwnerSet | Outcome::PositionSet | Outcome::Reboot
    ) {
        persist::save(flash, &dev.config()).await.map_err(|_| ())?;
    }
    write_phone_outcome(port, dev, outcome).await?;
    if outcome == Outcome::Reboot {
        device::reboot();
    }
    Ok(())
}

async fn apply_meshrs<P: Port>(
    port: &mut P,
    dev: &mut BoardDevice,
    sess: &mut Session,
    flash: &'static FlashMutex,
    payload: &[u8],
) -> Result<(), ()> {
    let cmd = from_meshrs_bytes(payload).map_err(|_| ())?;
    let outcome = handle_meshrs(dev, cmd).map_err(|_| ())?;
    if matches!(outcome, MeshrsOutcome::Hello { .. }) {
        sess.meshrs = true;
        let mut drop_buf = [0u8; 16];
        let n = encode_meshrs_from_radio(MeshrsFromRadio::DropCount(heard::drops()), &mut drop_buf)
            .map_err(|_| ())?;
        write_frame(port, FrameKind::Meshrs, drop_buf.get(..n).unwrap_or(&[])).await?;
        drain(port, dev, sess).await?;
    }
    if matches!(outcome, MeshrsOutcome::ConfigExtSet) {
        persist::save(flash, &dev.config()).await.map_err(|_| ())?;
    }
    let mut out = [0u8; 64];
    let n = encode_meshrs_outcome(dev, outcome, &mut out).map_err(|_| ())?;
    if n > 0 {
        write_frame(port, FrameKind::Meshrs, out.get(..n).unwrap_or(&[])).await?;
    }
    Ok(())
}

async fn drain<P: Port>(port: &mut P, dev: &BoardDevice, sess: &mut Session) -> Result<(), ()> {
    let mode = dev.config().ext.firehose_mode;
    while let Some((slot, stock, firehose)) = heard::next(mode, sess.meshrs) {
        if stock {
            let mut payload = [0u8; MAX_TO_FROM_RADIO];
            sess.radio_id = sess.radio_id.saturating_add(1);
            let n = encode_stock_packet(sess.radio_id, &slot, &mut payload).map_err(|_| ())?;
            write_frame(port, FrameKind::PhoneApi, payload.get(..n).unwrap_or(&[])).await?;
        }
        if sess.meshrs && firehose {
            let mut payload = [0u8; MAX_TO_FROM_RADIO];
            let n = encode_meshrs_heard(&slot, &mut payload).map_err(|_| ())?;
            write_frame(port, FrameKind::Meshrs, payload.get(..n).unwrap_or(&[])).await?;
        }
    }
    Ok(())
}

async fn write_phone_outcome<P: Port>(
    port: &mut P,
    dev: &BoardDevice,
    outcome: Outcome,
) -> Result<(), ()> {
    if let Outcome::ConfigNonce(nonce) = outcome {
        let mut packed = [0u8; 512];
        let lens = encode_want_config_frames(dev, &mut packed).map_err(|_| ())?;
        let mut off = 0usize;
        let mut id = 0u32;
        for n in lens {
            let payload = packed.get(off..off.saturating_add(n)).ok_or(())?;
            write_frame(port, FrameKind::PhoneApi, payload).await?;
            off = off.saturating_add(n);
            id = id.saturating_add(1);
        }
        let mut status = [0u8; 96];
        let sn = format_time_status(dev, &mut status);
        id = id.saturating_add(1);
        write_log_line(port, id, status.get(..sn).unwrap_or(&[])).await?;
        let mut snap = [0u8; 512];
        let sn = dev.snapshot_logs(&mut snap);
        let snap = snap.get(..sn).unwrap_or(&[]);
        let mut log_off = 0usize;
        while let Some((next, line)) = next_log_line(snap, log_off) {
            log_off = next;
            id = id.saturating_add(1);
            write_log_line(port, id, line).await?;
        }
        id = id.saturating_add(1);
        let mut complete = [0u8; 32];
        let n = encode_want_config_complete(id, nonce, &mut complete).map_err(|_| ())?;
        write_frame(port, FrameKind::PhoneApi, complete.get(..n).unwrap_or(&[])).await?;
        return Ok(());
    }
    let mut payload = [0u8; 256];
    let pn = encode_phone_outcome(dev, outcome, &mut payload).map_err(|_| ())?;
    if pn == 0 {
        return Ok(());
    }
    write_frame(port, FrameKind::PhoneApi, payload.get(..pn).unwrap_or(&[])).await
}

async fn write_log_line<P: Port>(port: &mut P, id: u32, line: &[u8]) -> Result<(), ()> {
    let mut payload = [0u8; MAX_TO_FROM_RADIO];
    let n = encode_log_record_line(id, line, &mut payload).map_err(|_| ())?;
    if n == 0 {
        return Ok(());
    }
    write_frame(port, FrameKind::PhoneApi, payload.get(..n).unwrap_or(&[])).await
}

async fn write_frame<P: Port>(port: &mut P, kind: FrameKind, payload: &[u8]) -> Result<(), ()> {
    let mut framed = [0u8; 520];
    let n = encode_frame_kind(kind, payload, &mut framed).map_err(|_| ())?;
    port.write_all(framed.get(..n).unwrap_or(&[])).await
}

async fn ota<P: Port>(port: &mut P, rest: &[u8], flash: &'static FlashMutex) -> Result<(), ()> {
    port.prepare_ota();
    let mut prefix = [0u8; 256];
    let mut pos = 0usize;
    for &b in MOTA_MAGIC {
        if let Some(slot) = prefix.get_mut(pos) {
            *slot = b;
            pos = pos.saturating_add(1);
        }
    }
    let take = core::cmp::min(rest.len(), prefix.len().saturating_sub(pos));
    if let (Some(d), Some(s)) = (
        prefix.get_mut(pos..pos.saturating_add(take)),
        rest.get(..take),
    ) {
        d.copy_from_slice(s);
        pos = pos.saturating_add(take);
    }
    let mut src = Prefixed {
        port,
        prefix,
        prefix_len: pos,
        prefix_off: 0,
    };
    let mut hdr_buf = [0u8; HEADER_LEN];
    if read_exact(&mut src, &mut hdr_buf).await.is_err() {
        write_ota_err(src.port, b"trunc").await;
        return Err(());
    }
    let header = match Header::decode(&hdr_buf) {
        Ok(h) => h,
        Err(err) => {
            write_ota_err(src.port, err.as_str().as_bytes()).await;
            return Err(());
        }
    };
    match apply_ota(&mut src, flash, &header).await {
        Ok(()) => {
            logbuf::log(b"ota marked");
            if !src.port.ota_ok_payload().is_empty() {
                let _ = src.port.write_all(b"OK\n").await;
            }
            device::reboot();
        }
        Err(err) => {
            write_ota_err(src.port, err.as_str().as_bytes()).await;
            Err(())
        }
    }
}

async fn write_ota_err<P: Port>(port: &mut P, msg: &[u8]) {
    let mut buf = [0u8; 16];
    let mut pos = 0usize;
    pos = copy(&mut buf, pos, b"ERR ");
    pos = copy(&mut buf, pos, msg);
    pos = copy(&mut buf, pos, b"\n");
    if let Some(slice) = buf.get(..pos) {
        let _ = port.write_all(slice).await;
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
