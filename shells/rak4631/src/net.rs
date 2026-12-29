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
use static_cell::StaticCell;

use crate::logbuf;
use crate::radio::{MESH_GROUP, MESH_GROUP_SCOPED, MESH_PORT};
use crate::stream::{self, Port};

pub(crate) const PHONE_TCP_PORT: u16 = 4403;

type EthSpi = ExclusiveDevice<Spim<'static>, Output<'static>, Delay>;
pub(crate) type WiznetRunner = Runner<'static, W5100S, EthSpi, Input<'static>, Output<'static>>;
pub(crate) type NetDevice = Device<'static>;

pub(crate) type FlashMutex = Mutex<NoopRawMutex, BlockingAsync<Nvmc<'static>>>;

static WIZNET_STATE: StaticCell<State<2, 2>> = StaticCell::new();
static FLASH: StaticCell<FlashMutex> = StaticCell::new();

#[embassy_executor::task]
pub(crate) async fn ethernet_task(runner: WiznetRunner) -> ! {
    runner.run().await
}

#[embassy_executor::task]
pub(crate) async fn net_task(mut runner: embassy_net::Runner<'static, NetDevice>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
pub(crate) async fn wdt_task(mut wdt: WatchdogHandle, mut led: Output<'static>) -> ! {
    loop {
        wdt.pet();
        led.set_high();
        Timer::after(Duration::from_millis(250)).await;
        led.set_low();
        Timer::after(Duration::from_millis(250)).await;
    }
}

struct TcpPort<'a, 's> {
    sock: &'a mut TcpSocket<'s>,
}

impl Port for TcpPort<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        self.sock.read(buf).await.map_err(|_| ())
    }

    async fn write_all(&mut self, bytes: &[u8]) -> Result<(), ()> {
        self.sock.write_all(bytes).await.map_err(|_| ())
    }

    fn prepare_ota(&mut self) {
        self.sock.set_timeout(None);
    }
}

#[embassy_executor::task]
pub(crate) async fn phone_4403_task(stack: Stack<'static>, flash: &'static FlashMutex) -> ! {
    let mut rx_buf = [0u8; 2048];
    let mut tx_buf = [0u8; 2048];
    loop {
        let mut sock = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
        sock.set_timeout(Some(Duration::from_secs(120)));
        if sock.accept(PHONE_TCP_PORT).await.is_err() {
            Timer::after(Duration::from_millis(100)).await;
            continue;
        }
        logbuf::log(b"tcp client");
        let ipv4 = stack.config_v4().map(|c| c.address.address().octets());
        let mut port = TcpPort { sock: &mut sock };
        let _ = stream::serve(&mut port, flash, ipv4).await;
    }
}

pub(crate) async fn bring_up_wiznet(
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

pub(crate) fn init_flash(
    nvmc: Peri<'static, embassy_nrf::peripherals::NVMC>,
) -> &'static FlashMutex {
    FLASH.init(Mutex::new(BlockingAsync::new(Nvmc::new(nvmc))))
}

pub(crate) async fn confirm_boot(flash: &'static FlashMutex) -> bool {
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

pub(crate) async fn join_mesh(stack: Stack<'static>) {
    let _ = stack.join_multicast_group(MESH_GROUP);
    let _ = stack.join_multicast_group(MESH_GROUP_SCOPED);
}

pub(crate) fn mesh_socket(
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

pub(crate) fn enable_io_power(pin: Peri<'static, P1_02>) -> Output<'static> {
    Output::new(pin, Level::High, OutputDrive::Standard)
}

pub(crate) async fn wait_ipv4(stack: Stack<'static>) -> [u8; 4] {
    stack.wait_config_up().await;
    loop {
        if let Some(cfg) = stack.config_v4() {
            return cfg.address.address().octets();
        }
        Timer::after(Duration::from_millis(50)).await;
    }
}
