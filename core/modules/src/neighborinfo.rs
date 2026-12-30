// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{
    DecodeError, EncodeError, NeighborInfo as NeighborInfoPb, NeighborInfoConfig, PortNum,
    decode_neighbor_info, encode_neighbor_info,
};
use mesh_router::{Instant, Snr};
use mesh_wire::{Destination, NodeNum};

use crate::broadcast::{Broadcast, BroadcastPolicy, BroadcastSkip, PRIMARY_CHANNEL, PeriodicGates};
use crate::neighbors::{NEIGHBOR_INTERVAL_SECS, NeighborEntry, NeighborHear, Neighbors};
use crate::port::{PortEvent, PortGates, PortModule, PortTx};

/// Stock 2.7.26 `MeshModule.h:12` `MESHMODULE_MIN_BROADCAST_DELAY_MS`.
pub const NEIGHBORINFO_START_DELAY_MS: u64 = 30_000;
/// Stock 2.7.26 `Default.h:29` `default_neighbor_info_broadcast_secs` (`6 * 60 * 60`).
pub const NEIGHBORINFO_INTERVAL_MS: u64 = 21_600_000;
/// Stock 2.7.26 `NeighborInfoModule.cpp:139` reply throttle `3 * 60 * 1000`.
pub const NEIGHBORINFO_REPLY_THROTTLE_MS: u64 = 180_000;
/// Stock 2.7.26 `airtime.h:71` `polite_channel_util_percent`.
pub const NEIGHBORINFO_POLITE_UTIL_PERCENT: u8 = 25;

impl BroadcastPolicy {
    pub const NEIGHBORINFO: Self = Self {
        interval_ms: NEIGHBORINFO_INTERVAL_MS,
        throttle_ms: NEIGHBORINFO_REPLY_THROTTLE_MS,
        channel: PRIMARY_CHANNEL,
        unicast_util_percent: NEIGHBORINFO_POLITE_UTIL_PERCENT,
        hop_slack: None,
        periodic_channel_util_percent: Some(NEIGHBORINFO_POLITE_UTIL_PERCENT),
        periodic_air_util_percent: None,
        unarmed_is_due: false,
    };
}

pub struct NeighborInfo {
    num: NodeNum,
    enabled: bool,
    transmit_over_lora: bool,
    tx_enabled: bool,
    interval_secs: u32,
    neighbors: Neighbors,
    broadcast: Broadcast,
}

impl NeighborInfo {
    pub const fn new(num: NodeNum) -> Self {
        Self {
            num,
            enabled: true,
            transmit_over_lora: true,
            tx_enabled: false,
            interval_secs: NEIGHBOR_INTERVAL_SECS,
            neighbors: Neighbors::new(),
            broadcast: Broadcast::new(BroadcastPolicy::NEIGHBORINFO),
        }
    }

    pub fn set_config(&mut self, now: Instant, cfg: NeighborInfoConfig) {
        self.enabled = cfg.enabled;
        self.transmit_over_lora = cfg.transmit_over_lora;
        self.interval_secs = interval_secs(cfg.update_interval_secs);
        self.broadcast
            .set_interval_ms(u64::from(self.interval_secs).saturating_mul(1_000));
        if !self.enabled {
            self.broadcast.clear_next();
        } else if self.broadcast.next_wake().is_none() {
            self.broadcast
                .arm(now.saturating_add_millis(NEIGHBORINFO_START_DELAY_MS));
        }
    }

    pub fn set_tx_enabled(&mut self, tx_enabled: bool) {
        self.tx_enabled = tx_enabled;
    }

    pub const fn neighbors(&self) -> &Neighbors {
        &self.neighbors
    }

    pub fn hear(&mut self, now: Instant, pkt: NeighborHear) -> Option<NeighborEntry> {
        self.neighbors.hear(now, pkt)
    }

    pub fn hear_info(
        &mut self,
        now: Instant,
        original: NodeNum,
        last_sent_by: Option<NodeNum>,
        snr: Snr,
        interval_secs: u32,
    ) -> Option<NeighborEntry> {
        self.neighbors
            .hear_info(now, original, last_sent_by, self.num, snr, interval_secs)
    }

    pub fn expire(&mut self, now: Instant) {
        self.neighbors.expire(now);
    }

    pub fn collect(&self) -> NeighborInfoPb {
        let mut info = NeighborInfoPb {
            node_id: self.num.get(),
            last_sent_by_id: self.num.get(),
            node_broadcast_interval_secs: self.interval_secs,
            neighbors: Default::default(),
        };
        for e in self.neighbors.entries() {
            if e.num == self.num {
                continue;
            }
            let _ = info.neighbors.push(mesh_data::Neighbor {
                node_id: e.num.get(),
                snr_quarter_db: e.snr.quarter_db(),
                last_rx_time: 0,
                node_broadcast_interval_secs: e.interval_secs,
            });
        }
        info
    }

    pub fn alloc_reply(&mut self, now: Instant, from: NodeNum, gates: PortGates) -> Option<PortTx> {
        if !self.enabled {
            return None;
        }
        self.broadcast
            .allow_unicast(
                now,
                crate::broadcast::UnicastGates {
                    channel: gates.channel,
                    channel_util_percent: gates.channel_util_percent,
                    hops_used: gates.hops_used,
                    hop_limit: gates.hop_limit,
                },
            )
            .ok()?;
        self.neighbors.expire(now);
        if self.neighbors.is_empty() {
            return None;
        }
        Some(PortTx {
            dest: Destination::from(from),
            want_response: false,
        })
    }

    fn over_lora(&self) -> bool {
        self.enabled && self.transmit_over_lora && self.tx_enabled
    }
}

impl PortModule for NeighborInfo {
    type Decoded = NeighborInfoPb;

    fn portnum(&self) -> PortNum {
        PortNum::NEIGHBORINFO_APP
    }

    fn encode(&self, buf: &mut [u8]) -> Result<usize, EncodeError> {
        encode_neighbor_info(&self.collect(), true, buf)
    }

    fn decode(payload: &[u8]) -> Result<Self::Decoded, DecodeError> {
        decode_neighbor_info(payload)
    }

    fn handle(&mut self, now: Instant, event: PortEvent, gates: PortGates) -> Option<PortTx> {
        if !self.enabled {
            return None;
        }
        match event {
            PortEvent::Boot => {
                self.broadcast
                    .arm(now.saturating_add_millis(NEIGHBORINFO_START_DELAY_MS));
                None
            }
            PortEvent::Tick => {
                match self.broadcast.allow_periodic(
                    now,
                    PeriodicGates {
                        channel: gates.channel,
                        channel_util_percent: gates.channel_util_percent,
                        air_util_percent: gates.air_util_percent,
                    },
                ) {
                    Ok(()) => {}
                    Err(BroadcastSkip::ChannelUtil | BroadcastSkip::AirUtil) => {
                        self.broadcast.defer_util(now);
                        return None;
                    }
                    Err(_) => return None,
                }
                self.neighbors.expire(now);
                if self.neighbors.is_empty() {
                    self.broadcast.mark(now, true);
                    return None;
                }
                Some(PortTx {
                    dest: if self.over_lora() {
                        Destination::BROADCAST
                    } else {
                        Destination::BROADCAST_NO_LORA
                    },
                    want_response: false,
                })
            }
            PortEvent::Unknown { .. } => None,
        }
    }

    fn next_wake(&self) -> Option<Instant> {
        if self.enabled {
            self.broadcast.next_wake()
        } else {
            None
        }
    }

    fn mark(&mut self, now: Instant, dest_broadcast: bool) {
        self.broadcast.mark(now, dest_broadcast);
    }
}

fn interval_secs(configured: u32) -> u32 {
    if configured == 0 {
        NEIGHBOR_INTERVAL_SECS
    } else {
        configured
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broadcast::PRIMARY_CHANNEL;

    fn num() -> NodeNum {
        NodeNum::new(2).expect("node")
    }

    fn peer() -> NodeNum {
        NodeNum::new(9).expect("peer")
    }

    fn quiet() -> PortGates {
        PortGates {
            channel: PRIMARY_CHANNEL,
            channel_util_percent: 0,
            air_util_percent: 0,
            hop_limit: 3,
            hops_used: Some(0),
        }
    }

    fn seeded() -> NeighborInfo {
        let mut info = NeighborInfo::new(num());
        info.set_tx_enabled(true);
        let _ = info.hear(
            Instant::from_millis(1),
            NeighborHear {
                from: peer(),
                us: num(),
                hop_start: mesh_wire::Hops::new(3).expect("h"),
                hop_limit: mesh_wire::Hops::new(3).expect("h"),
                relay_node: Some(peer().relay_byte()),
                via_mqtt: false,
                has_bitfield: true,
                snr: Snr::from_quarter_db(8),
            },
        );
        info
    }

    #[test]
    fn policy_matches_stock_constants() {
        assert_eq!(
            BroadcastPolicy::NEIGHBORINFO,
            BroadcastPolicy {
                interval_ms: NEIGHBORINFO_INTERVAL_MS,
                throttle_ms: NEIGHBORINFO_REPLY_THROTTLE_MS,
                channel: PRIMARY_CHANNEL,
                unicast_util_percent: NEIGHBORINFO_POLITE_UTIL_PERCENT,
                hop_slack: None,
                periodic_channel_util_percent: Some(NEIGHBORINFO_POLITE_UTIL_PERCENT),
                periodic_air_util_percent: None,
                unarmed_is_due: false,
            }
        );
        assert_eq!(interval_secs(0), NEIGHBOR_INTERVAL_SECS);
        assert_eq!(interval_secs(14_400), 14_400);
    }

    #[test]
    fn encode_collects_direct_neighbors_without_local_fields() {
        let info = seeded();
        assert_eq!(info.portnum(), PortNum::NEIGHBORINFO_APP);
        let mut buf = [0u8; 64];
        let n = info.encode(&mut buf).expect("encode");
        let got = NeighborInfo::decode(buf.get(..n).expect("p")).expect("decode");
        let mut want = NeighborInfoPb {
            node_id: 2,
            last_sent_by_id: 2,
            node_broadcast_interval_secs: NEIGHBOR_INTERVAL_SECS,
            neighbors: Default::default(),
        };
        want.neighbors
            .push(mesh_data::Neighbor {
                node_id: 9,
                snr_quarter_db: 8,
                last_rx_time: 0,
                node_broadcast_interval_secs: 0,
            })
            .expect("n");
        assert_eq!(got, want);
    }

    #[test]
    fn handle_boot_tick_gates_and_config() {
        struct Case {
            name: &'static str,
            cfg: Option<NeighborInfoConfig>,
            tx_enabled: bool,
            seed: bool,
            event: PortEvent,
            now_ms: u64,
            gates: PortGates,
            want: Option<PortTx>,
        }
        let bcast = PortTx {
            dest: Destination::BROADCAST,
            want_response: false,
        };
        let phone = PortTx {
            dest: Destination::BROADCAST_NO_LORA,
            want_response: false,
        };
        let cases = [
            Case {
                name: "boot_arms_no_tx",
                cfg: None,
                tx_enabled: true,
                seed: true,
                event: PortEvent::Boot,
                now_ms: 0,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_before_start_delay",
                cfg: None,
                tx_enabled: true,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS.saturating_sub(1),
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tick_at_start_delay",
                cfg: None,
                tx_enabled: true,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: quiet(),
                want: Some(bcast),
            },
            Case {
                name: "empty_table_skips",
                cfg: None,
                tx_enabled: true,
                seed: false,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "tx_disabled_phone_only",
                cfg: None,
                tx_enabled: false,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: quiet(),
                want: Some(phone),
            },
            Case {
                name: "polite_util_at_limit",
                cfg: None,
                tx_enabled: true,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: PortGates {
                    channel_util_percent: NEIGHBORINFO_POLITE_UTIL_PERCENT,
                    ..quiet()
                },
                want: None,
            },
            Case {
                name: "disabled",
                cfg: Some(NeighborInfoConfig {
                    enabled: false,
                    update_interval_secs: 0,
                    transmit_over_lora: true,
                }),
                tx_enabled: true,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: quiet(),
                want: None,
            },
            Case {
                name: "no_lora_flag_phone_only",
                cfg: Some(NeighborInfoConfig {
                    enabled: true,
                    update_interval_secs: 0,
                    transmit_over_lora: false,
                }),
                tx_enabled: true,
                seed: true,
                event: PortEvent::Tick,
                now_ms: NEIGHBORINFO_START_DELAY_MS,
                gates: quiet(),
                want: Some(phone),
            },
        ];
        for case in cases {
            let mut info = if case.seed {
                seeded()
            } else {
                let mut i = NeighborInfo::new(num());
                i.set_tx_enabled(case.tx_enabled);
                i
            };
            info.set_tx_enabled(case.tx_enabled);
            info.handle(Instant::ZERO, PortEvent::Boot, quiet());
            if let Some(cfg) = case.cfg {
                info.set_config(Instant::ZERO, cfg);
            }
            assert_eq!(
                info.handle(Instant::from_millis(case.now_ms), case.event, case.gates),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn reply_unicast_and_wake() {
        let mut info = seeded();
        info.handle(Instant::ZERO, PortEvent::Boot, quiet());
        assert_eq!(
            info.next_wake(),
            Some(Instant::from_millis(NEIGHBORINFO_START_DELAY_MS))
        );
        let reply = info.alloc_reply(Instant::ZERO, peer(), quiet());
        assert_eq!(
            reply,
            Some(PortTx {
                dest: Destination::from(peer()),
                want_response: false,
            })
        );
        info.mark(Instant::ZERO, false);
        assert_eq!(
            info.alloc_reply(
                Instant::from_millis(NEIGHBORINFO_REPLY_THROTTLE_MS.saturating_sub(1)),
                peer(),
                quiet()
            ),
            None
        );
        info.set_config(
            Instant::ZERO,
            NeighborInfoConfig {
                enabled: false,
                update_interval_secs: 0,
                transmit_over_lora: true,
            },
        );
        assert_eq!(info.next_wake(), None);
    }
}
