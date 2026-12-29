// SPDX-License-Identifier: MIT OR Apache-2.0
//! embassy-boot nRF52840 dual-slot loader.
#![no_std]
#![no_main]

use core::cell::RefCell;

use cortex_m_rt::entry;
use embassy_boot_nrf::{BootLoader, BootLoaderConfig, WatchdogFlash};
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::wdt::{self, HaltConfig, SleepConfig};
use embassy_sync::blocking_mutex::Mutex;

#[entry]
fn main() -> ! {
    let p = embassy_nrf::init(Default::default());

    let mut wdt_config = wdt::Config::default();
    // nRF WDT cannot be reconfigured after WatchdogFlash::start. 30 s covers W5100S link + DHCP
    // before the app may pet; a hung image never reaches mark_booted and is rolled back.
    wdt_config.timeout_ticks = 32768 * 30;
    wdt_config.action_during_sleep = SleepConfig::RUN;
    wdt_config.action_during_debug_halt = HaltConfig::PAUSE;

    let flash = WatchdogFlash::start(Nvmc::new(p.NVMC), p.WDT, wdt_config);
    let flash = Mutex::new(RefCell::new(flash));
    let config = BootLoaderConfig::from_linkerfile_blocking(&flash, &flash, &flash);
    let active_offset = config.active.offset();
    let bl: BootLoader = match BootLoader::try_prepare(config) {
        Ok(bl) => bl,
        Err(_) => cortex_m::peripheral::SCB::sys_reset(),
    };
    #[expect(
        unsafe_code,
        reason = "BootLoader::load remaps VTOR to the active slot and never returns"
    )]
    unsafe {
        bl.load(active_offset)
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    cortex_m::asm::udf()
}
