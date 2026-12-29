// SPDX-License-Identifier: MIT OR Apache-2.0
//! nRF52840 RAK4631 Embassy firmware: Ethernet radio, USB/TCP PhoneAPI, MOTA.
#![no_std]
#![no_main]

mod battery;
mod board;
mod client;
mod clock;
mod device;
mod heard;
mod logbuf;
mod lora;
mod net;
mod node_store;
mod ota_apply;
mod ota_key;
mod persist;
mod radio;
mod rng;
mod sntp;
mod stream;
mod time;
mod usb;

use embassy_executor::Spawner;
use embassy_net::{Config, StackResources};
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::rng::Rng;
use embassy_nrf::saadc::{
    ChannelConfig, Config as SaadcConfig, Gain, Reference, Resolution, Saadc,
};
use embassy_nrf::spim::{self, Spim};
use embassy_nrf::wdt::{self, HaltConfig, SleepConfig, Watchdog};
use embassy_nrf::{bind_interrupts, peripherals};
use embassy_time::{Duration, Timer};
use mesh_data::RadioPlan;
use mesh_node::{ChannelCipher, Node};
use mesh_router::Rng as MeshRng;
use mesh_shell_shared::{MuxRadio, run};
use panic_reset as _;
use static_cell::StaticCell;

use crate::client::ChannelClient;
use crate::clock::EmbassyClock;
use crate::node_store::BoardStore;
use crate::radio::UdpMeshRadio;
use crate::rng::HwRng;

bind_interrupts!(struct Irqs {
    // TWISPI1 = SPIM1 SX1262, SPI2 = SPIM2 W5100S. Never SPIM3: nRF52840 erratum 198
    // corrupts SPIM3 TX when the CPU touches the same RAM AHB slave as the EasyDMA buffer.
    TWISPI1 => spim::InterruptHandler<peripherals::TWISPI1>;
    SPI2 => spim::InterruptHandler<peripherals::SPI2>;
    RNG => embassy_nrf::rng::InterruptHandler<peripherals::RNG>;
    USBD => embassy_nrf::usb::InterruptHandler<peripherals::USBD>;
    CLOCK_POWER => embassy_nrf::usb::vbus_detect::InterruptHandler;
    SAADC => embassy_nrf::saadc::InterruptHandler;
});

static RESOURCES: StaticCell<StackResources<10>> = StaticCell::new();
static RX_META: StaticCell<[embassy_net::udp::PacketMetadata; 4]> = StaticCell::new();
static TX_META: StaticCell<[embassy_net::udp::PacketMetadata; 4]> = StaticCell::new();
static RX_BUF: StaticCell<[u8; 1024]> = StaticCell::new();
static TX_BUF: StaticCell<[u8; 1024]> = StaticCell::new();

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let mut nrf_cfg = embassy_nrf::config::Config::default();
    // nRF52840 USBD requires the 32 MHz HFXO; Internal RC is not spec-compliant for USB.
    nrf_cfg.hfclk_source = embassy_nrf::config::HfclkSource::ExternalXtal;
    let p = embassy_nrf::init(nrf_cfg);

    // WisBlock 3V3_S is gated by P1.02 (WB_IO2). RAK13800 needs it high before SPI.
    let _io_power = net::enable_io_power(p.P1_02);
    Timer::after(Duration::from_millis(100)).await;

    let led = Output::new(p.P1_03, Level::Low, OutputDrive::Standard);
    // Must match bootloader WatchdogFlash: 30 s, Sleep=RUN, Halt=PAUSE, one RR handle.
    let wdt_cfg = wdt::Config::try_new(&p.WDT).unwrap_or_else(|| {
        let mut cfg = wdt::Config::default();
        cfg.timeout_ticks = 32768 * 30;
        cfg.action_during_sleep = SleepConfig::RUN;
        cfg.action_during_debug_halt = HaltConfig::PAUSE;
        cfg
    });
    let wdt_handle = match Watchdog::try_new(p.WDT, wdt_cfg) {
        Ok((_wdt, [handle])) => handle,
        Err(_) => loop {
            Timer::after(Duration::from_secs(1)).await;
        },
    };

    let mut spim_cfg = spim::Config::default();
    spim_cfg.frequency = spim::Frequency::M8;
    // RAK13800 W5100S on WisBlock IO SPI: SCK P0.03, MISO P0.29, MOSI P0.30, CS P0.26.
    let spim = Spim::new(p.SPI2, Irqs, p.P0_03, p.P0_29, p.P0_30, spim_cfg);
    let mac = board::mac_addr();
    // RST P0.21 (WB_IO3), INT P0.10 (WB_IO6, NFC pin; crate enables nfc-pins-as-gpio).
    let (device, eth_runner) = net::bring_up_wiznet(spim, p.P0_26, p.P0_21, p.P0_10, mac).await;
    device::spawn_or_reset(&spawner, spawner.spawn(net::ethernet_task(eth_runner)));

    let mut hw_rng = HwRng::new(Rng::new(p.RNG, Irqs));
    let seed = u64::from(MeshRng::next_u32(&mut hw_rng))
        | (u64::from(MeshRng::next_u32(&mut hw_rng)) << 32);
    let (stack, net_runner) = embassy_net::new(
        device,
        Config::dhcpv4(Default::default()),
        RESOURCES.init(StackResources::new()),
        seed,
    );
    device::spawn_or_reset(&spawner, spawner.spawn(net::net_task(net_runner)));

    logbuf::log(b"rak4631 main\n");
    logbuf::log(b"dhcp wait");
    let ip = net::wait_ipv4(stack).await;
    logbuf::log_ip(b"ipv4 ", ip);

    let flash = net::init_flash(p.NVMC);
    let cfg = persist::load(flash).await;
    persist::apply_live(cfg);
    if cfg.lora.tx_enabled {
        logbuf::log(b"cfg tx arm");
    } else {
        logbuf::log(b"cfg tx inhibit");
    }
    if net::confirm_boot(flash).await {
        device::spawn_or_reset(&spawner, spawner.spawn(net::wdt_task(wdt_handle, led)));
    }
    net::join_mesh(stack).await;

    device::spawn_or_reset(&spawner, spawner.spawn(net::phone_4403_task(stack, flash)));
    device::spawn_or_reset(&spawner, spawner.spawn(usb::usb_task(p.USBD, flash)));
    device::spawn_or_reset(&spawner, spawner.spawn(sntp::task(stack)));

    let self_num = board::node_num();
    logbuf::log_u32(b"node ", self_num.get());

    let sock = {
        let rx_meta = RX_META.init(radio::empty_meta());
        let tx_meta = TX_META.init(radio::empty_meta());
        let rx_buf = RX_BUF.init([0; 1024]);
        let tx_buf = TX_BUF.init([0; 1024]);
        match net::mesh_socket(stack, rx_meta, rx_buf, tx_meta, tx_buf) {
            Some(s) => s,
            None => {
                logbuf::log(b"udp bind fail");
                loop {
                    Timer::after(Duration::from_secs(1)).await;
                }
            }
        }
    };

    let plan = RadioPlan::from_config(&cfg);
    let cipher = match ChannelCipher::psk(plan.channel_name(), plan.channel_psk()) {
        Ok(c) => c,
        Err(_) => loop {
            Timer::after(Duration::from_secs(1)).await;
        },
    };
    let modem = mesh_router::Modem {
        spreading_factor: plan.spreading_factor,
        bandwidth_hz: plan.bandwidth_hz,
        coding_rate: plan.coding_rate,
        preamble_symbols: 8,
        cad_symbols: 4,
    };
    let mut saadc_cfg = SaadcConfig::default();
    saadc_cfg.resolution = Resolution::_12BIT;
    let mut ch = ChannelConfig::single_ended(p.P0_05);
    ch.gain = Gain::GAIN1_5;
    ch.reference = Reference::INTERNAL;
    let saadc = Saadc::new(p.SAADC, Irqs, saadc_cfg, [ch]);
    device::spawn_or_reset(&spawner, spawner.spawn(battery::sample_task(saadc)));
    let mut node: Node<ChannelCipher, BoardStore, HwRng, battery::SaadcBattery> =
        Node::new(self_num, modem, cipher, BoardStore::new(), hw_rng);
    let lora_spi = Spim::new(
        p.TWISPI1,
        Irqs,
        p.P1_11,
        p.P1_13,
        p.P1_12,
        lora::spi1_config(),
    );
    let mut lora_radio =
        lora::Sx1262Radio::new(lora_spi, p.P1_10, p.P1_06, p.P1_14, p.P1_15, p.P1_05);
    if lora_radio.init(&plan).await.is_err() {
        logbuf::log(b"sx1262 init fail");
    }
    if persist::tx_enabled() {
        logbuf::log(b"lora tx arm");
    } else {
        logbuf::log(b"lora tx inhibit");
    }
    let udp_radio = UdpMeshRadio::new(sock, self_num);
    let mut radio = MuxRadio::new(lora_radio, udp_radio);
    let clock = EmbassyClock;
    let mut client = ChannelClient::new();
    logbuf::log(b"run");
    let _ = run(&mut node, &mut radio, &clock, &mut client).await;
    loop {
        Timer::after(Duration::from_secs(1)).await;
    }
}
