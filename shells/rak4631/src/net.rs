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
use mesh_data::{
    FrameDecoder, MAX_TO_FROM_RADIO, MOTA_MAGIC, START1, START2, StreamKind, StreamScan,
    encode_frame,
};
use mesh_rak4631_ota::{HEADER_LEN, Header, ImageSource, OtaError, read_exact};
use mesh_shell_shared::control::{
    Device as ControlDevice, Outcome, encode_phone_outcome, encode_want_config_frames, handle,
    to_command_bytes,
};
use static_cell::StaticCell;

use crate::device::{self, BoardDevice};
use crate::logbuf;
use crate::ota_apply::apply_ota;
use crate::persist;
use crate::radio::{MESH_GROUP, MESH_GROUP_SCOPED, MESH_PORT};

pub const PHONE_TCP_PORT: u16 = 4403;
pub const PHONE_TCP_LEGACY_PORT: u16 = 4404;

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
pub async fn phone_4403_task(stack: Stack<'static>, flash: &'static FlashMutex) -> ! {
    serve_phone(stack, flash, PHONE_TCP_PORT).await
}

#[embassy_executor::task]
pub async fn phone_4404_task(stack: Stack<'static>, flash: &'static FlashMutex) -> ! {
    serve_phone(stack, flash, PHONE_TCP_LEGACY_PORT).await
}

async fn serve_phone(stack: Stack<'static>, flash: &'static FlashMutex, port: u16) -> ! {
    let mut rx_buf = [0u8; 2048];
    let mut tx_buf = [0u8; 2048];
    loop {
        let mut sock = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
        sock.set_timeout(Some(Duration::from_secs(120)));
        if sock.accept(port).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            continue;
        }
        logbuf::log(b"tcp client");
        let ipv4 = stack.config_v4().map(|c| c.address.address().octets());
        let _ = handle_tcp(&mut sock, flash, ipv4).await;
    }
}

async fn handle_tcp(
    sock: &mut TcpSocket<'_>,
    flash: &'static FlashMutex,
    ipv4: Option<[u8; 4]>,
) -> Result<(), ()> {
    let mut scan = StreamScan::new();
    let mut buf = [0u8; 256];
    loop {
        let n = sock.read(&mut buf).await.map_err(|_| ())?;
        if n == 0 {
            return Ok(());
        }
        let chunk = buf.get(..n).unwrap_or(&[]);
        for (i, &b) in chunk.iter().enumerate() {
            match scan.push(b) {
                Some(StreamKind::PhoneApi) => {
                    let rest = chunk.get(i.saturating_add(1)..).unwrap_or(&[]);
                    return phoneapi_tcp(sock, rest, ipv4, flash).await;
                }
                Some(StreamKind::Mota) => {
                    let rest = chunk.get(i.saturating_add(1)..).unwrap_or(&[]);
                    return handle_ota(sock, rest, flash).await;
                }
                None => {}
            }
        }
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

async fn phoneapi_tcp(
    sock: &mut TcpSocket<'_>,
    rest: &[u8],
    ipv4: Option<[u8; 4]>,
    flash: &'static FlashMutex,
) -> Result<(), ()> {
    let mut dev = BoardDevice::new(ipv4);
    let mut dec = FrameDecoder::new();
    for b in [START1, START2] {
        feed_phone(sock, &mut dev, &mut dec, flash, b).await?;
    }
    for &b in rest {
        feed_phone(sock, &mut dev, &mut dec, flash, b).await?;
    }
    let mut buf = [0u8; 256];
    loop {
        let n = sock.read(&mut buf).await.map_err(|_| ())?;
        if n == 0 {
            return Ok(());
        }
        let chunk = buf.get(..n).unwrap_or(&[]);
        for &b in chunk {
            feed_phone(sock, &mut dev, &mut dec, flash, b).await?;
        }
    }
}

async fn feed_phone(
    sock: &mut TcpSocket<'_>,
    dev: &mut BoardDevice,
    dec: &mut FrameDecoder,
    flash: &'static FlashMutex,
    byte: u8,
) -> Result<(), ()> {
    match dec.push(byte) {
        Ok(Some(payload)) => {
            let mut local = [0u8; MAX_TO_FROM_RADIO];
            let n = payload.len();
            let dst = local.get_mut(..n).ok_or(())?;
            dst.copy_from_slice(payload);
            apply_phoneapi(sock, dev, flash, dst).await
        }
        Ok(None) => Ok(()),
        Err(_) => Err(()),
    }
}

async fn apply_phoneapi(
    sock: &mut TcpSocket<'_>,
    dev: &mut BoardDevice,
    flash: &'static FlashMutex,
    payload: &[u8],
) -> Result<(), ()> {
    let cmd = to_command_bytes(payload).map_err(|_| ())?;
    let outcome = handle(dev, cmd).map_err(|_| ())?;
    if matches!(outcome, Outcome::ConfigSet | Outcome::Reboot) {
        persist::save(flash, &dev.config()).await.map_err(|_| ())?;
    }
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
        let mut packed = [0u8; 512];
        let lens = encode_want_config_frames(dev, nonce, &mut packed).map_err(|_| ())?;
        let mut off = 0usize;
        for n in lens {
            let payload = packed.get(off..off.saturating_add(n)).ok_or(())?;
            write_phone_frame(sock, payload).await?;
            off = off.saturating_add(n);
        }
        return Ok(());
    }
    let mut payload = [0u8; 256];
    let pn = encode_phone_outcome(dev, outcome, &mut payload).map_err(|_| ())?;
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

struct TcpSrc<'a, 's> {
    sock: &'a mut TcpSocket<'s>,
    prefix: [u8; 256],
    prefix_len: usize,
    prefix_off: usize,
}

impl ImageSource for TcpSrc<'_, '_> {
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
        match self.sock.read(buf).await {
            Ok(n) => Ok(n),
            Err(_) => Err(OtaError::Source),
        }
    }
}

async fn handle_ota(
    sock: &mut TcpSocket<'_>,
    rest: &[u8],
    flash: &'static FlashMutex,
) -> Result<(), ()> {
    sock.set_timeout(None);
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
    let mut src = TcpSrc {
        sock,
        prefix,
        prefix_len: pos,
        prefix_off: 0,
    };
    let mut hdr_buf = [0u8; HEADER_LEN];
    if read_exact(&mut src, &mut hdr_buf).await.is_err() {
        write_ota_err(sock, b"trunc").await;
        return Err(());
    }
    let header = match Header::decode(&hdr_buf) {
        Ok(h) => h,
        Err(err) => {
            write_ota_err(sock, err.as_str().as_bytes()).await;
            return Err(());
        }
    };
    match apply_ota(&mut src, flash, &header).await {
        Ok(()) => {
            logbuf::log(b"ota marked");
            device::reboot();
        }
        Err(err) => {
            write_ota_err(sock, err.as_str().as_bytes()).await;
            Err(())
        }
    }
}

async fn write_ota_err(sock: &mut TcpSocket<'_>, msg: &[u8]) {
    let _ = sock.write_all(b"ERR ").await;
    let _ = sock.write_all(msg).await;
    let _ = sock.write_all(b"\n").await;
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
