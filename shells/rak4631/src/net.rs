// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_boot::FirmwareUpdater;
use embassy_boot_nrf::FirmwareUpdaterConfig;
use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_net::udp::UdpSocket;
use embassy_net_wiznet::chip::W5100S;
use embassy_net_wiznet::{Device, Runner, State};
use embassy_nrf::Peri;
use embassy_nrf::gpio::{Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::peripherals::{P0_10, P0_21, P0_26, P1_02};
use embassy_nrf::spim::Spim;
use embassy_nrf::wdt::WatchdogHandle;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Delay, Duration, Timer};
use embedded_hal_bus::spi::ExclusiveDevice;
use embedded_io_async::Write;
use mesh_data::{FrameDecoder, encode_frame};
use mesh_rak4631_ota::{ACTIVE_BYTES, HEADER_LEN, Header, ImageSource, OtaError, read_exact};
use mesh_shell_shared::control::{
    Device as ControlDevice, HttpKind, Outcome, encode_phone_outcome, encode_want_config_frames,
    format_status, handle, http_error, http_result, parse_http, to_command_bytes,
};
use static_cell::StaticCell;

use crate::device::{self, BoardDevice};
use crate::logbuf;
use crate::ota_apply::apply_ota;
use crate::radio::{MESH_GROUP, MESH_GROUP_SCOPED, MESH_PORT};

type EthSpi = ExclusiveDevice<Spim<'static>, Output<'static>, Delay>;
pub type WiznetRunner = Runner<'static, W5100S, EthSpi, Input<'static>, Output<'static>>;
pub type NetDevice = Device<'static>;

pub type FlashMutex = Mutex<NoopRawMutex, BlockingAsync<Nvmc<'static>>>;

static WIZNET_STATE: StaticCell<State<8, 8>> = StaticCell::new();
static FLASH: StaticCell<FlashMutex> = StaticCell::new();

#[embassy_executor::task]
pub async fn ethernet_task(runner: WiznetRunner) -> ! {
    runner.run().await
}

#[embassy_executor::task]
pub async fn net_task(mut runner: embassy_net::Runner<'static, NetDevice>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
pub async fn wdt_task(mut wdt: WatchdogHandle, mut led: Output<'static>) -> ! {
    loop {
        wdt.pet();
        led.set_high();
        Timer::after(Duration::from_millis(250)).await;
        led.set_low();
        Timer::after(Duration::from_millis(250)).await;
    }
}

#[embassy_executor::task]
pub async fn log_task(stack: Stack<'static>) -> ! {
    let mut rx_buf = [0u8; 512];
    let mut tx_buf = [0u8; 1024];
    loop {
        let mut sock = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
        sock.set_timeout(Some(Duration::from_secs(60)));
        if sock.accept(4404).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            continue;
        }
        logbuf::log(b"log client");
        let mut peek = [0u8; 64];
        match embassy_time::with_timeout(Duration::from_millis(400), sock.read(&mut peek)).await {
            Ok(Ok(n)) if n >= 2 && mesh_data::looks_like_phoneapi(peek.get(..n).unwrap_or(&[])) => {
                let ipv4 = stack.config_v4().map(|c| c.address.address().octets());
                let _ = phoneapi_tcp(&mut sock, peek.get(..n).unwrap_or(&[]), ipv4).await;
                continue;
            }
            _ => {}
        }
        let _ = dump_logs(&mut sock).await;
        loop {
            // Reap a dead client even if no new log line arrives (PULSE-only wait
            // left :4404 without a listener after the first disconnect).
            let _ = embassy_time::with_timeout(Duration::from_secs(1), logbuf::PULSE.wait()).await;
            if dump_logs(&mut sock).await.is_err() {
                break;
            }
        }
    }
}

#[embassy_executor::task]
pub async fn http_task(stack: Stack<'static>, flash: &'static FlashMutex) -> ! {
    let mut rx_buf = [0u8; 2048];
    let mut tx_buf = [0u8; 2048];
    loop {
        let mut sock = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
        sock.set_timeout(Some(Duration::from_secs(120)));
        if sock.accept(80).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            continue;
        }
        let mut req = [0u8; 1536];
        let n = match sock.read(&mut req).await {
            Ok(0) | Err(_) => continue,
            Ok(n) => n,
        };
        let Some(head) = req.get(..n) else {
            continue;
        };
        let ipv4 = stack.config_v4().map(|c| c.address.address().octets());
        let mut dev = BoardDevice::new(ipv4);
        match parse_http(head) {
            Ok(HttpKind::Ota) => handle_ota(&mut sock, head, flash).await,
            Ok(HttpKind::NotFound) => {
                let _ =
                    write_http(&mut sock, b"404 Not Found", b"text/plain", b"not found\n").await;
            }
            Ok(HttpKind::Command(cmd)) => match handle(&mut dev, cmd) {
                Ok(outcome) => {
                    let reboot = outcome == Outcome::Reboot;
                    let _ = write_control_http(&mut sock, &dev, outcome).await;
                    if reboot {
                        finish_http(&mut sock).await;
                        device::reboot();
                    }
                }
                Err(err) => {
                    let (st, ct, body) = http_error(err);
                    let _ = write_http(&mut sock, st, ct, body).await;
                }
            },
            Err(err) => {
                let (st, ct, body) = http_error(err);
                let _ = write_http(&mut sock, st, ct, body).await;
            }
        }
        finish_http(&mut sock).await;
    }
}

pub async fn bring_up_wiznet(
    spim: Spim<'static>,
    cs: Peri<'static, P0_26>,
    rst: Peri<'static, P0_21>,
    int: Peri<'static, P0_10>,
    mac: [u8; 6],
) -> (NetDevice, WiznetRunner) {
    let cs = Output::new(cs, Level::High, OutputDrive::Standard);
    let spi = match ExclusiveDevice::new(spim, cs, Delay) {
        Ok(s) => s,
        Err(_) => loop {
            Timer::after(Duration::from_secs(1)).await;
        },
    };
    let int = Input::new(int, Pull::Up);
    let rst = Output::new(rst, Level::High, OutputDrive::Standard);
    let state = WIZNET_STATE.init(State::new());
    match embassy_net_wiznet::new(mac, state, spi, int, rst).await {
        Ok(pair) => pair,
        Err(_) => {
            logbuf::log(b"w5100s init fail");
            loop {
                Timer::after(Duration::from_secs(1)).await;
            }
        }
    }
}

pub fn init_flash(nvmc: Peri<'static, embassy_nrf::peripherals::NVMC>) -> &'static FlashMutex {
    FLASH.init(Mutex::new(BlockingAsync::new(Nvmc::new(nvmc))))
}

pub async fn confirm_boot(flash: &'static FlashMutex) -> bool {
    let config = FirmwareUpdaterConfig::from_linkerfile(flash, flash);
    let mut magic = [0u8; 4];
    let mut updater = FirmwareUpdater::new(config, &mut magic);
    if updater.mark_booted().await.is_err() {
        logbuf::log(b"mark_booted fail");
        false
    } else {
        logbuf::log(b"boot confirmed");
        true
    }
}

pub async fn join_mesh(stack: Stack<'static>) {
    let _ = stack.join_multicast_group(MESH_GROUP);
    let _ = stack.join_multicast_group(MESH_GROUP_SCOPED);
}

pub fn mesh_socket(
    stack: Stack<'static>,
    rx_meta: &'static mut [embassy_net::udp::PacketMetadata],
    rx_buf: &'static mut [u8],
    tx_meta: &'static mut [embassy_net::udp::PacketMetadata],
    tx_buf: &'static mut [u8],
) -> Option<UdpSocket<'static>> {
    let mut sock = UdpSocket::new(stack, rx_meta, rx_buf, tx_meta, tx_buf);
    sock.bind(MESH_PORT).ok()?;
    Some(sock)
}

pub fn enable_io_power(pin: Peri<'static, P1_02>) -> Output<'static> {
    Output::new(pin, Level::High, OutputDrive::Standard)
}

async fn dump_logs(sock: &mut TcpSocket<'_>) -> Result<(), ()> {
    let mut snap = [0u8; 1024];
    let n = logbuf::RING.lock().await.snapshot(&mut snap);
    let body = snap.get(..n).unwrap_or(&[]);
    sock.write_all(body).await.map_err(|_| ())
}

async fn write_control_http(
    sock: &mut TcpSocket<'_>,
    dev: &BoardDevice,
    outcome: Outcome,
) -> Result<(), ()> {
    match outcome {
        Outcome::Status => {
            let mut body = [0u8; 384];
            let n = format_status(dev, &mut body);
            let slice = body.get(..n).unwrap_or(&[]);
            write_http(sock, b"200 OK", b"text/plain", slice).await
        }
        Outcome::Logs => {
            let mut snap = [0u8; 1024];
            let k = dev.snapshot_logs(&mut snap);
            let body = snap.get(..k).unwrap_or(&[]);
            write_http(sock, b"200 OK", b"text/plain", body).await
        }
        other => {
            let (st, ct, body) = http_result(other);
            write_http(sock, st, ct, body).await
        }
    }
}

async fn phoneapi_tcp(
    sock: &mut TcpSocket<'_>,
    prefix: &[u8],
    ipv4: Option<[u8; 4]>,
) -> Result<(), ()> {
    let mut dev = BoardDevice::new(ipv4);
    let mut dec = FrameDecoder::new();
    for b in prefix {
        match dec.push(*b) {
            Ok(Some(payload)) => {
                let mut local = [0u8; mesh_data::MAX_TO_FROM_RADIO];
                let n = payload.len();
                let dst = local.get_mut(..n).ok_or(())?;
                dst.copy_from_slice(payload);
                apply_phoneapi(sock, &mut dev, dst).await?;
            }
            Ok(None) => {}
            Err(_) => return Err(()),
        }
    }
    let mut buf = [0u8; 256];
    loop {
        let n = sock.read(&mut buf).await.map_err(|_| ())?;
        if n == 0 {
            return Ok(());
        }
        let chunk = buf.get(..n).unwrap_or(&[]);
        for b in chunk {
            match dec.push(*b) {
                Ok(Some(payload)) => {
                    let mut local = [0u8; mesh_data::MAX_TO_FROM_RADIO];
                    let n = payload.len();
                    let dst = local.get_mut(..n).ok_or(())?;
                    dst.copy_from_slice(payload);
                    apply_phoneapi(sock, &mut dev, dst).await?;
                }
                Ok(None) => {}
                Err(_) => return Err(()),
            }
        }
    }
}

async fn apply_phoneapi(
    sock: &mut TcpSocket<'_>,
    dev: &mut BoardDevice,
    payload: &[u8],
) -> Result<(), ()> {
    let cmd = to_command_bytes(payload).map_err(|_| ())?;
    let outcome = handle(dev, cmd).map_err(|_| ())?;
    write_phone_outcome(sock, dev, outcome).await?;
    if outcome == Outcome::Reboot {
        device::reboot();
    }
    Ok(())
}

async fn write_phone_outcome(
    sock: &mut TcpSocket<'_>,
    dev: &BoardDevice,
    outcome: Outcome,
) -> Result<(), ()> {
    if let Outcome::ConfigNonce(nonce) = outcome {
        let mut packed = [0u8; 256];
        let lens = encode_want_config_frames(dev, nonce, &mut packed).map_err(|_| ())?;
        let mut off = 0usize;
        for n in lens {
            let payload = packed.get(off..off.saturating_add(n)).ok_or(())?;
            write_phone_frame(sock, payload).await?;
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
    write_phone_frame(sock, payload.get(..pn).unwrap_or(&[])).await
}

async fn write_phone_frame(sock: &mut TcpSocket<'_>, payload: &[u8]) -> Result<(), ()> {
    let mut framed = [0u8; 260];
    let n = encode_frame(payload, &mut framed).map_err(|_| ())?;
    sock.write_all(framed.get(..n).unwrap_or(&[]))
        .await
        .map_err(|_| ())
}

async fn write_http(
    sock: &mut TcpSocket<'_>,
    status: &[u8],
    ctype: &[u8],
    body: &[u8],
) -> Result<(), ()> {
    let mut hdr = [0u8; 160];
    let mut pos = 0;
    pos = copy(&mut hdr, pos, b"HTTP/1.0 ");
    pos = copy(&mut hdr, pos, status);
    pos = copy(&mut hdr, pos, b"\r\nContent-Type: ");
    pos = copy(&mut hdr, pos, ctype);
    pos = copy(&mut hdr, pos, b"\r\nContent-Length: ");
    pos = write_num(&mut hdr, pos, body.len() as u32);
    pos = copy(&mut hdr, pos, b"\r\nConnection: close\r\n\r\n");
    let h = hdr.get(..pos).ok_or(())?;
    sock.write_all(h).await.map_err(|_| ())?;
    sock.write_all(body).await.map_err(|_| ())?;
    Ok(())
}

struct HttpSrc<'a, 's> {
    sock: &'a mut TcpSocket<'s>,
    prefix: &'a [u8],
    off: usize,
}

impl ImageSource for HttpSrc<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, OtaError> {
        if self.off < self.prefix.len() {
            let src = self.prefix.get(self.off..).unwrap_or(&[]);
            let n = core::cmp::min(buf.len(), src.len());
            let dst = buf.get_mut(..n).ok_or(OtaError::Align)?;
            let src = src.get(..n).ok_or(OtaError::Align)?;
            dst.copy_from_slice(src);
            self.off = self.off.saturating_add(n);
            return Ok(n);
        }
        match self.sock.read(buf).await {
            Ok(n) => Ok(n),
            Err(_) => Err(OtaError::Source),
        }
    }
}

fn ota_http_status(err: OtaError) -> (&'static [u8], &'static [u8]) {
    match err {
        OtaError::Empty | OtaError::Magic | OtaError::Version => {
            (b"400 Bad Request", b"need MOTA signed image\n")
        }
        OtaError::Oversize => (b"413 Payload Too Large", b"size\n"),
        OtaError::Truncated => (b"400 Bad Request", b"trunc\n"),
        OtaError::Crc | OtaError::Signature => (b"422 Unprocessable Entity", b"sig\n"),
        OtaError::Busy => (b"503 Service Unavailable", b"busy\n"),
        OtaError::Align | OtaError::Write | OtaError::Source => {
            (b"500 Internal Server Error", b"ota write fail\n")
        }
    }
}

async fn handle_ota(sock: &mut TcpSocket<'_>, first: &[u8], flash: &'static FlashMutex) {
    sock.set_timeout(None);
    let Some(total) = content_length(first) else {
        let _ = write_http(
            sock,
            b"411 Length Required",
            b"text/plain",
            b"need Content-Length\n",
        )
        .await;
        return;
    };
    if total < HEADER_LEN || total > HEADER_LEN.saturating_add(ACTIVE_BYTES) {
        let _ = write_http(sock, b"413 Payload Too Large", b"text/plain", b"size\n").await;
        return;
    }
    let leftover = body_after(first).unwrap_or(&[]);
    let mut src = HttpSrc {
        sock,
        prefix: leftover,
        off: 0,
    };
    let mut hdr_buf = [0u8; HEADER_LEN];
    if read_exact(&mut src, &mut hdr_buf).await.is_err() {
        let _ = write_http(src.sock, b"400 Bad Request", b"text/plain", b"trunc\n").await;
        return;
    }
    let header = match Header::decode(&hdr_buf) {
        Ok(h) => h,
        Err(e) => {
            let (st, body) = ota_http_status(e);
            let _ = write_http(src.sock, st, b"text/plain", body).await;
            return;
        }
    };
    let want = HEADER_LEN.saturating_add(header.image_len as usize);
    if total < want {
        let _ = write_http(src.sock, b"400 Bad Request", b"text/plain", b"trunc\n").await;
        return;
    }
    match apply_ota(&mut src, flash, &header).await {
        Ok(()) => {
            logbuf::log(b"ota marked");
            let _ = write_http(src.sock, b"200 OK", b"text/plain", b"updated; rebooting\n").await;
            finish_http(src.sock).await;
            device::reboot();
        }
        Err(e) => {
            let (st, body) = ota_http_status(e);
            let _ = write_http(src.sock, st, b"text/plain", body).await;
        }
    }
}

async fn finish_http(sock: &mut TcpSocket<'_>) {
    // Dropping TcpSocket aborts (RST) and can discard an unflushed response.
    let _ = sock.flush().await;
    sock.close();
    let _ = sock.flush().await;
}

fn body_after(head: &[u8]) -> Option<&[u8]> {
    const SEP: &[u8] = b"\r\n\r\n";
    let mut i: usize = 0;
    while i.saturating_add(SEP.len()) <= head.len() {
        if head.get(i..i.saturating_add(4)) == Some(SEP) {
            return head.get(i.saturating_add(4)..);
        }
        i = i.saturating_add(1);
    }
    None
}

fn content_length(head: &[u8]) -> Option<usize> {
    let mut rest = head;
    while let Some(idx) = find(rest, b"\r\n") {
        let line = rest.get(..idx)?;
        rest = rest.get(idx.saturating_add(2)..)?;
        if starts_ci(line, b"content-length:") {
            let v = line.get(15..)?;
            return parse_usize(trim_body(v));
        }
    }
    None
}

fn starts_ci(hay: &[u8], needle: &[u8]) -> bool {
    if hay.len() < needle.len() {
        return false;
    }
    hay.iter()
        .zip(needle.iter())
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let last = hay.len().saturating_sub(needle.len());
    for i in 0..=last {
        if hay.get(i..i.saturating_add(needle.len())) == Some(needle) {
            return Some(i);
        }
    }
    None
}

fn parse_usize(s: &[u8]) -> Option<usize> {
    let mut n: usize = 0;
    if s.is_empty() {
        return None;
    }
    for b in s {
        if *b < b'0' || *b > b'9' {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(usize::from(*b - b'0'))?;
    }
    Some(n)
}

fn trim_body(s: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = s.len();
    while start < end && s.get(start).copied().unwrap_or(0) <= b' ' {
        start = start.saturating_add(1);
    }
    while end > start && s.get(end.saturating_sub(1)).copied().unwrap_or(0) <= b' ' {
        end = end.saturating_sub(1);
    }
    s.get(start..end).unwrap_or(&[])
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

fn write_num(buf: &mut [u8], pos: usize, mut n: u32) -> usize {
    let mut digits = [0u8; 10];
    let mut i = 0usize;
    if n == 0 {
        if let Some(slot) = digits.get_mut(0) {
            *slot = b'0';
            i = 1;
        }
    } else {
        while n > 0 && i < digits.len() {
            if let Some(slot) = digits.get_mut(i) {
                *slot = b'0' + (n % 10) as u8;
                i = i.saturating_add(1);
            }
            n /= 10;
        }
    }
    let mut out = pos;
    while i > 0 {
        i = i.saturating_sub(1);
        if let Some(&d) = digits.get(i) {
            out = copy(buf, out, &[d]);
        }
    }
    out
}

pub async fn wait_ipv4(stack: Stack<'static>) -> [u8; 4] {
    stack.wait_config_up().await;
    loop {
        if let Some(cfg) = stack.config_v4() {
            return cfg.address.address().octets();
        }
        Timer::after(Duration::from_millis(50)).await;
    }
}
