// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_executor::Spawner;
use mesh_data::DeviceConfig;
use mesh_node::{ClientTime, TimeQuality, TimeSource, UnixMillis};
use mesh_shell_shared::control::{ControlError, Device};

use crate::client;
use crate::logbuf;
use crate::lora;
use crate::persist;

pub(crate) struct BoardDevice {
    ipv4: Option<[u8; 4]>,
}

impl BoardDevice {
    pub(crate) fn new(ipv4: Option<[u8; 4]>) -> Self {
        Self { ipv4 }
    }
}

impl Device for BoardDevice {
    fn config(&self) -> DeviceConfig {
        persist::live()
    }

    fn set_config(&mut self, cfg: DeviceConfig) -> Result<(), ControlError> {
        persist::apply_live(cfg);
        if cfg.lora.tx_enabled {
            logbuf::log(b"lora tx arm");
        } else {
            logbuf::log(b"lora tx inhibit");
        }
        Ok(())
    }

    fn lora_rssi_dbm(&self) -> i16 {
        lora::last_rssi_dbm()
    }

    fn lora_snr_quarter(&self) -> i8 {
        lora::last_snr_quarter()
    }

    fn queue_packet(&mut self, pkt: mesh_data::ClientPacket<'_>) -> Result<(), ControlError> {
        let max = mesh_wire::Hops::new(persist::live().lora.hop_limit)
            .unwrap_or(mesh_wire::Hops::DEFAULT);
        let msg = client::PacketOut::from_client(pkt, max).ok_or(ControlError::PayloadTooLong)?;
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

    fn client_time(&self) -> ClientTime {
        persist::client_time()
    }

    fn set_client_time(&mut self, time: ClientTime) -> Result<(), ControlError> {
        persist::apply_client_time(time);
        Ok(())
    }

    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        crate::time::RakTime.now_unix()
    }

    fn last_sync_age_ms(&self) -> Option<u64> {
        crate::time::RakTime.last_sync_age_ms()
    }
}

pub(crate) fn reboot() -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

pub(crate) fn spawn_or_reset(_spawner: &Spawner, result: Result<(), embassy_executor::SpawnError>) {
    if result.is_err() {
        reboot();
    }
}
