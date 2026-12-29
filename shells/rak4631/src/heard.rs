// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use mesh_data::{FirehoseMode, HeardSlot, OfflineFifo};

static FIFO: Mutex<CriticalSectionRawMutex, RefCell<OfflineFifo>> =
    Mutex::new(RefCell::new(OfflineFifo::new()));
pub static NOTE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub fn push(slot: HeardSlot) {
    FIFO.lock(|f| f.borrow_mut().push(slot));
    NOTE.signal(());
}

pub fn drops() -> u32 {
    FIFO.lock(|f| f.borrow().drops())
}

pub fn pending() -> bool {
    FIFO.lock(|f| !f.borrow().is_empty())
}

pub fn poke() {
    if pending() {
        NOTE.signal(());
    }
}

pub fn next(mode: FirehoseMode, meshrs: bool) -> Option<(HeardSlot, bool, bool)> {
    FIFO.lock(|f| f.borrow_mut().take_next(mode, meshrs))
}
