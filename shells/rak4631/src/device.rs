// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_executor::Spawner;
use mesh_shell_shared::control::{ControlError, Device};

use crate::client::{self, TextOut};
use crate::logbuf;
use crate::lora;

pub struct BoardDevice {
    ipv4: Option<[u8; 4]>,
}

impl BoardDevice {
    pub fn new(ipv4: Option<[u8; 4]>) -> Self {
        Self { ipv4 }
    }
}

impl Device for BoardDevice {
    fn set_lora_tx_armed(&mut self, armed: bool) {
        lora::set_tx_armed(armed);
        if armed {
            logbuf::log(b"lora tx arm");
        } else {
            logbuf::log(b"lora tx inhibit");
        }
    }

    fn lora_tx_armed(&self) -> bool {
        lora::tx_armed()
    }

    fn lora_rssi_dbm(&self) -> i16 {
        lora::last_rssi_dbm()
    }

    fn lora_snr_quarter(&self) -> i8 {
        lora::last_snr_quarter()
    }

    fn queue_text(&mut self, text: &[u8]) -> Result<(), ControlError> {
        let msg = TextOut::from_bytes(text).ok_or(ControlError::PayloadTooLong)?;
        client::SEND.try_send(msg).map_err(|_| ControlError::Busy)
    }

    fn snapshot_logs(&self, out: &mut [u8]) -> usize {
        match logbuf::RING.try_lock() {
            Ok(ring) => ring.snapshot(out),
            Err(_) => 0,
        }
    }

    fn node_num(&self) -> u32 {
        crate::board::node_num().get()
    }

    fn ipv4(&self) -> Option<[u8; 4]> {
        self.ipv4
    }
}

pub fn reboot() -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

pub fn spawn_or_reset(_spawner: &Spawner, result: Result<(), embassy_executor::SpawnError>) {
    if result.is_err() {
        reboot();
    }
}
