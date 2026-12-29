// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_boot::FirmwareUpdater;
use embassy_boot_nrf::FirmwareUpdaterConfig;
use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_executor::Spawner;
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
use static_cell::StaticCell;

use crate::client::{self, TextOut};
use crate::logbuf;
use crate::radio::{MESH_GROUP, MESH_GROUP_SCOPED, MESH_PORT};

// ld/app.x FLASH LENGTH. DFU is 396K; embassy-boot copies DFU into this slot.
const ACTIVE_BYTES: usize = 392 * 1024;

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
        if head.starts_with(b"GET /logs") {
            let mut snap = [0u8; 1024];
            let k = logbuf::RING.lock().await.snapshot(&mut snap);
            let body = snap.get(..k).unwrap_or(&[]);
            let _ = write_http(&mut sock, b"200 OK", b"text/plain", body).await;
        } else if head.starts_with(b"POST /send") {
            let body = body_after(head).unwrap_or(&[]);
            let text = trim_body(body);
            if let Some(msg) = TextOut::from_bytes(text) {
                let _ = client::SEND.try_send(msg);
                let _ = write_http(&mut sock, b"202 Accepted", b"text/plain", b"queued\n").await;
            } else {
                let _ =
                    write_http(&mut sock, b"400 Bad Request", b"text/plain", b"too long\n").await;
            }
        } else if head.starts_with(b"POST /ota") {
            handle_ota(&mut sock, head, flash).await;
        } else if head.starts_with(b"POST /reboot") {
            let _ = write_http(&mut sock, b"200 OK", b"text/plain", b"reboot\n").await;
            finish_http(&mut sock).await;
            cortex_m::peripheral::SCB::sys_reset();
        } else if head.starts_with(b"GET / ")
            || head.starts_with(b"GET /HTTP")
            || head.starts_with(b"GET /\r")
        {
            let _ = write_status(&mut sock, stack).await;
        } else {
            let _ = write_http(&mut sock, b"404 Not Found", b"text/plain", b"not found\n").await;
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

pub fn spawn_or_reset(_spawner: &Spawner, result: Result<(), embassy_executor::SpawnError>) {
    if result.is_err() {
        cortex_m::peripheral::SCB::sys_reset();
    }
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

async fn write_http(
    sock: &mut TcpSocket<'_>,
    status: &[u8],
    ctype: &[u8],
    body: &[u8],
) -> Result<(), ()> {
    let mut hdr = [0u8; 96];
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

async fn write_status(sock: &mut TcpSocket<'_>, stack: Stack<'static>) -> Result<(), ()> {
    let mut body = [0u8; 192];
    let mut pos = 0;
    pos = copy(&mut body, pos, b"mesh-rak4631\n");
    if let Some(cfg) = stack.config_v4() {
        let oct = cfg.address.address().octets();
        pos = copy(&mut body, pos, b"ip=");
        pos = write_ip(&mut body, pos, oct);
        pos = copy(&mut body, pos, b"\n");
    } else {
        pos = copy(&mut body, pos, b"ip=none\n");
    }
    pos = copy(
        &mut body,
        pos,
        b"mesh=224.0.0.69:4403\nlogs=tcp/4404\nota=POST /ota\nsend=POST /send\n",
    );
    let slice = body.get(..pos).unwrap_or(&[]);
    write_http(sock, b"200 OK", b"text/plain", slice).await
}

async fn handle_ota(sock: &mut TcpSocket<'_>, first: &[u8], flash: &'static FlashMutex) {
    sock.set_timeout(None);
    let Some(len) = content_length(first) else {
        let _ = write_http(
            sock,
            b"411 Length Required",
            b"text/plain",
            b"need Content-Length\n",
        )
        .await;
        return;
    };
    if len == 0 || len > ACTIVE_BYTES {
        let _ = write_http(sock, b"413 Payload Too Large", b"text/plain", b"size\n").await;
        return;
    }
    let config = FirmwareUpdaterConfig::from_linkerfile(flash, flash);
    let mut magic = [0u8; 4];
    let mut updater = FirmwareUpdater::new(config, &mut magic);
    let mut page = [0xFFu8; 256];
    let mut fill = 0usize;
    let mut offset = 0usize;
    let mut remaining = len;
    let mut incoming = [0u8; 512];
    let mut in_len = 0usize;
    let mut in_off = 0usize;
    if let Some(b) = body_after(first) {
        let n = core::cmp::min(b.len(), incoming.len());
        if let (Some(d), Some(s)) = (incoming.get_mut(..n), b.get(..n)) {
            d.copy_from_slice(s);
            in_len = n;
        }
    }

    let mut fail = false;
    while remaining > 0 && !fail {
        if in_off >= in_len {
            match sock.read(&mut incoming).await {
                Ok(0) | Err(_) => {
                    fail = true;
                    break;
                }
                Ok(n) => {
                    in_len = n;
                    in_off = 0;
                }
            }
        }
        let avail = in_len.saturating_sub(in_off);
        let take = core::cmp::min(
            remaining,
            core::cmp::min(avail, page.len().saturating_sub(fill)),
        );
        if let (Some(dst), Some(src)) = (
            page.get_mut(fill..fill.saturating_add(take)),
            incoming.get(in_off..in_off.saturating_add(take)),
        ) {
            dst.copy_from_slice(src);
            fill = fill.saturating_add(take);
            remaining = remaining.saturating_sub(take);
            in_off = in_off.saturating_add(take);
        } else {
            fail = true;
            break;
        }
        if fill == page.len() || remaining == 0 {
            let write_len = if remaining == 0 {
                core::cmp::max(fill.saturating_add(3) & !3, 4)
            } else {
                fill
            };
            if write_len % 4 != 0 {
                fail = true;
                break;
            }
            let Some(chunk) = page.get(..write_len) else {
                fail = true;
                break;
            };
            if updater.write_firmware(offset, chunk).await.is_err() {
                fail = true;
                break;
            }
            offset = offset.saturating_add(write_len);
            page = [0xFF; 256];
            fill = 0;
        }
    }

    if fail {
        let _ = write_http(
            sock,
            b"500 Internal Server Error",
            b"text/plain",
            b"ota write fail\n",
        )
        .await;
        return;
    }
    if updater.mark_updated().await.is_err() {
        let _ = write_http(
            sock,
            b"500 Internal Server Error",
            b"text/plain",
            b"mark_updated fail\n",
        )
        .await;
        return;
    }
    logbuf::log(b"ota marked");
    let _ = write_http(sock, b"200 OK", b"text/plain", b"updated; rebooting\n").await;
    finish_http(sock).await;
    cortex_m::peripheral::SCB::sys_reset();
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

fn write_ip(buf: &mut [u8], pos: usize, oct: [u8; 4]) -> usize {
    let mut out = pos;
    for i in 0..4 {
        if i > 0 {
            out = copy(buf, out, b".");
        }
        let v = oct.get(i).copied().unwrap_or(0);
        out = write_num(buf, out, u32::from(v));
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
