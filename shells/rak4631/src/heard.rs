// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use mesh_data::{FirehoseMode, HeardSlot, OfflineFifo};

static FIFO: Mutex<CriticalSectionRawMutex, RefCell<OfflineFifo>> =
    Mutex::new(RefCell::new(OfflineFifo::new()));
pub(crate) static NOTE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub(crate) fn push(slot: HeardSlot) {
    FIFO.lock(|f| f.borrow_mut().push(slot));
    NOTE.signal(());
}

pub(crate) fn drops() -> u32 {
    FIFO.lock(|f| f.borrow().drops())
}

pub(crate) fn pending() -> bool {
    FIFO.lock(|f| !f.borrow().is_empty())
}

pub(crate) fn poke() {
    if pending() {
        NOTE.signal(());
    }
}

pub(crate) fn next(mode: FirehoseMode, meshrs: bool) -> Option<(HeardSlot, bool, bool)> {
    FIFO.lock(|f| f.borrow_mut().take_next(mode, meshrs))
}
