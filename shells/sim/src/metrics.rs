// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::{Hops, NodeNum, PacketId};

use crate::radio::DropReason;
use crate::topology::{GeomSpec, connected_component, hop_distances, mean_degree_milli};
use crate::{LoggedTx, Sim};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub n: usize,
    pub seed: u32,
    pub radius: u32,
    pub loss_percent: u8,
    pub delay_ms: u64,
    pub hop_limit: u8,
    pub links: usize,
    pub mean_degree_milli: u32,
    pub component: usize,
    pub delivered: usize,
    pub delivery_numer: u32,
    pub delivery_denom: u32,
    pub hop_ball: usize,
    pub hop_ball_delivered: usize,
    pub hop_delivery_numer: u32,
    pub hop_delivery_denom: u32,
    pub miss_out_of_range: usize,
    pub miss_collision: usize,
    pub miss_loss: usize,
    pub miss_no_offer: usize,
    pub miss_silent: usize,
    pub beyond_hop_delivered: usize,
    pub flood_tx_total: u64,
    pub flood_tx_per_node: Vec<u64>,
    pub duplicate_deliveries: u64,
    pub collisions: u64,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub latency_max_ms: Option<u64>,
    pub airtime_ms: u64,
    pub horizon_ms: u64,
    pub channel_util_permille: u32,
    pub events: u64,
    pub truncated: bool,
}

impl Metrics {
    pub fn collect(
        sim: &Sim,
        geom: GeomSpec,
        source: usize,
        hop_limit: Hops,
        flood_id: PacketId,
    ) -> Self {
        let n = sim.node_count();
        let adj = sim.adjacency();
        let component_nodes = connected_component(&adj, source);
        let component = component_nodes.len();
        let mut in_component = vec![false; n];
        for &i in &component_nodes {
            if let Some(flag) = in_component.get_mut(i) {
                *flag = true;
            }
        }

        let origin = sim.node(source).map(|n| n.num());

        let mut flood_tx_per_node = vec![0u64; n];
        let mut airtime_ms = 0u64;
        let mut last_ms = 0u64;
        for tx in origin
            .into_iter()
            .flat_map(|from| sim.flood_txs(from, flood_id))
        {
            airtime_ms = airtime_ms.saturating_add(u64::from(tx.airtime_ms));
            last_ms = last_ms.max(tx.at.as_millis());
            if let Some(i) = sim.index_of(tx.sender)
                && let Some(slot) = flood_tx_per_node.get_mut(i)
            {
                *slot = slot.saturating_add(1);
            }
        }

        let mut recv_count = vec![0u64; n];
        let mut first_at: Vec<Option<u64>> = vec![None; n];
        for d in &sim.deliveries {
            if !matches_flood(d.header.from, d.header.id, origin, flood_id) {
                continue;
            }
            let Some(i) = sim.index_of(d.node) else {
                continue;
            };
            last_ms = last_ms.max(d.at.as_millis());
            if let Some(slot) = recv_count.get_mut(i) {
                *slot = slot.saturating_add(1);
            }
            if let Some(slot) = first_at.get_mut(i)
                && slot.is_none()
            {
                *slot = Some(d.at.as_millis());
            }
        }

        let mut delivered = 0usize;
        let mut latencies = Vec::new();
        for (i, count) in recv_count.iter().enumerate() {
            if i == source {
                continue;
            }
            let Some(true) = in_component.get(i).copied() else {
                continue;
            };
            if *count == 0 {
                continue;
            }
            delivered = delivered.saturating_add(1);
            if let Some(Some(at)) = first_at.get(i) {
                latencies.push(*at);
            }
        }
        latencies.sort_unstable();
        let delivery_denom = u32::try_from(component.saturating_sub(1)).unwrap_or(u32::MAX);
        let delivery_numer = u32::try_from(delivered).unwrap_or(u32::MAX);

        let dist = hop_distances(&adj, source);
        let hop_lim = receive_hop_budget(hop_limit);
        let mut saw_collision = vec![false; n];
        let mut saw_loss = vec![false; n];
        for drop in &sim.drops {
            if !matches_flood(drop.from, drop.packet_id, origin, flood_id) {
                continue;
            }
            let Some(i) = sim.index_of(drop.peer) else {
                continue;
            };
            match drop.reason {
                DropReason::Collision => {
                    if let Some(flag) = saw_collision.get_mut(i) {
                        *flag = true;
                    }
                }
                DropReason::Loss => {
                    if let Some(flag) = saw_loss.get_mut(i) {
                        *flag = true;
                    }
                }
                DropReason::NoOffer | DropReason::Silent => {}
            }
        }

        let mut hop_ball = 0usize;
        let mut hop_ball_delivered = 0usize;
        let mut miss_out_of_range = 0usize;
        let mut miss_collision = 0usize;
        let mut miss_loss = 0usize;
        let mut miss_no_offer = 0usize;
        let mut miss_silent = 0usize;
        let mut beyond_hop_delivered = 0usize;
        for i in 0..n {
            if i == source {
                continue;
            }
            let Some(true) = in_component.get(i).copied() else {
                continue;
            };
            let d = dist.get(i).copied().flatten();
            let Some(d) = d else {
                miss_out_of_range = miss_out_of_range.saturating_add(1);
                continue;
            };
            let received = recv_count.get(i).copied().unwrap_or(0) > 0;
            if d > hop_lim {
                miss_out_of_range = miss_out_of_range.saturating_add(1);
                if received {
                    beyond_hop_delivered = beyond_hop_delivered.saturating_add(1);
                }
                continue;
            }
            hop_ball = hop_ball.saturating_add(1);
            if received {
                hop_ball_delivered = hop_ball_delivered.saturating_add(1);
                continue;
            }
            let neighbor_tx = sim
                .neighbors(i)
                .iter()
                .any(|link| flood_tx_per_node.get(link.peer).copied().unwrap_or(0) > 0);
            match classify_hop_miss(
                saw_collision.get(i).copied().unwrap_or(false),
                saw_loss.get(i).copied().unwrap_or(false),
                geom.loss_percent,
                neighbor_tx,
            ) {
                DropReason::Collision => miss_collision = miss_collision.saturating_add(1),
                DropReason::Loss => miss_loss = miss_loss.saturating_add(1),
                DropReason::NoOffer => miss_no_offer = miss_no_offer.saturating_add(1),
                DropReason::Silent => miss_silent = miss_silent.saturating_add(1),
            }
        }
        let hop_delivery_denom = u32::try_from(hop_ball).unwrap_or(u32::MAX);
        let hop_delivery_numer = u32::try_from(hop_ball_delivered).unwrap_or(u32::MAX);

        let horizon_ms = last_ms.max(1);
        let denom = (n as u64).saturating_mul(horizon_ms).max(1);
        let channel_util_permille =
            u32::try_from((airtime_ms.saturating_mul(1000)) / denom).unwrap_or(u32::MAX);

        Self {
            n,
            seed: geom.seed,
            radius: geom.radius,
            loss_percent: geom.loss_percent,
            delay_ms: geom.delay_ms,
            hop_limit: hop_limit.as_u8(),
            links: sim.link_count(),
            mean_degree_milli: mean_degree_milli(n, sim.link_count()),
            component,
            delivered,
            delivery_numer,
            delivery_denom,
            hop_ball,
            hop_ball_delivered,
            hop_delivery_numer,
            hop_delivery_denom,
            miss_out_of_range,
            miss_collision,
            miss_loss,
            miss_no_offer,
            miss_silent,
            beyond_hop_delivered,
            flood_tx_total: flood_tx_per_node.iter().copied().sum(),
            flood_tx_per_node,
            duplicate_deliveries: duplicate_extras(&recv_count),
            collisions: sim.collisions(),
            latency_p50_ms: percentile(&latencies, 50),
            latency_p95_ms: percentile(&latencies, 95),
            latency_max_ms: percentile(&latencies, 100),
            airtime_ms,
            horizon_ms,
            channel_util_permille,
            events: sim.event_count(),
            truncated: sim.truncated(),
        }
    }

    pub fn hop_permille(&self) -> u32 {
        ratio_permille(
            u64::from(self.hop_delivery_numer),
            u64::from(self.hop_delivery_denom),
        )
    }

    pub fn flood_tx_min(&self) -> u64 {
        self.flood_tx_per_node.iter().copied().min().unwrap_or(0)
    }

    pub fn flood_tx_max(&self) -> u64 {
        self.flood_tx_per_node.iter().copied().max().unwrap_or(0)
    }

    pub fn markdown_header() -> &'static str {
        "| n | seed | loss% | delay_ms | radius | degree | hops | links | comp | delivered | ratio | hop_ball | hop_deliv | hop_ratio | beyond | miss_range | miss_coll | miss_loss | miss_no_offer | miss_silent | flood_tx | tx_min | tx_max | dups | coll | p50_ms | p95_ms | max_ms | air_ms | horizon_ms | util‰ | events | trunc |"
    }

    pub fn markdown_row(&self) -> String {
        fn opt(v: Option<u64>) -> String {
            match v {
                Some(x) => x.to_string(),
                None => "-".to_string(),
            }
        }
        let ratio = if self.delivery_denom == 0 {
            "n/a".to_string()
        } else {
            format!("{}/{}", self.delivery_numer, self.delivery_denom)
        };
        let hop_ratio = if self.hop_delivery_denom == 0 {
            "n/a".to_string()
        } else {
            format!("{}/{}", self.hop_delivery_numer, self.hop_delivery_denom)
        };
        let degree = format!(
            "{}.{:03}",
            self.mean_degree_milli / 1000,
            self.mean_degree_milli % 1000
        );
        format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            self.n,
            self.seed,
            self.loss_percent,
            self.delay_ms,
            self.radius,
            degree,
            self.hop_limit,
            self.links,
            self.component,
            self.delivered,
            ratio,
            self.hop_ball,
            self.hop_ball_delivered,
            hop_ratio,
            self.beyond_hop_delivered,
            self.miss_out_of_range,
            self.miss_collision,
            self.miss_loss,
            self.miss_no_offer,
            self.miss_silent,
            self.flood_tx_total,
            self.flood_tx_min(),
            self.flood_tx_max(),
            self.duplicate_deliveries,
            self.collisions,
            opt(self.latency_p50_ms),
            opt(self.latency_p95_ms),
            opt(self.latency_max_ms),
            self.airtime_ms,
            self.horizon_ms,
            self.channel_util_permille,
            self.events,
            self.truncated as u8,
        )
    }
}

pub fn ratio_permille(numer: u64, denom: u64) -> u32 {
    if denom == 0 {
        return 0;
    }
    u32::try_from(numer.saturating_mul(1000) / denom).unwrap_or(u32::MAX)
}

pub fn percentile(sorted: &[u64], p: u8) -> Option<u64> {
    let len = sorted.len();
    if len == 0 {
        return None;
    }
    let p = u32::from(p.min(100));
    let idx = (p as usize).saturating_mul(len.saturating_sub(1)) / 100;
    sorted.get(idx).copied()
}

pub fn duplicate_extras(recv_count: &[u64]) -> u64 {
    recv_count.iter().map(|c| c.saturating_sub(1)).sum()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloodMatch {
    Same,
    ForeignOrigin,
    OtherId,
}

pub fn classify_flood(
    from: NodeNum,
    id: Option<PacketId>,
    origin: NodeNum,
    flood_id: PacketId,
) -> FloodMatch {
    if from != origin {
        FloodMatch::ForeignOrigin
    } else if id != Some(flood_id) {
        FloodMatch::OtherId
    } else {
        FloodMatch::Same
    }
}

fn matches_flood(
    from: NodeNum,
    id: Option<PacketId>,
    origin: Option<NodeNum>,
    flood_id: PacketId,
) -> bool {
    match origin {
        Some(origin) => classify_flood(from, id, origin, flood_id) == FloodMatch::Same,
        None => false,
    }
}

pub fn receive_hop_budget(hop_limit: Hops) -> u32 {
    u32::from(hop_limit.as_u8()).saturating_add(1)
}

pub fn classify_hop_miss(
    saw_collision: bool,
    saw_loss: bool,
    loss_percent: u8,
    neighbor_tx: bool,
) -> DropReason {
    if saw_collision {
        DropReason::Collision
    } else if saw_loss || loss_percent > 0 {
        DropReason::Loss
    } else if !neighbor_tx {
        DropReason::NoOffer
    } else {
        DropReason::Silent
    }
}

impl Sim {
    pub fn flood_txs(
        &self,
        origin: NodeNum,
        flood_id: PacketId,
    ) -> impl Iterator<Item = &LoggedTx> {
        self.txs
            .iter()
            .filter(move |t| matches_flood(t.header.from, t.header.id, Some(origin), flood_id))
    }

    pub fn index_of(&self, num: NodeNum) -> Option<usize> {
        (0..self.node_count()).find(|&i| self.node(i).map(|n| n.num()) == Some(num))
    }

    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        (0..self.node_count())
            .map(|i| self.neighbors(i).iter().map(|l| l.peer).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_permille_table() {
        struct Case {
            name: &'static str,
            numer: u64,
            denom: u64,
            want: u32,
        }
        let cases = [
            Case {
                name: "empty",
                numer: 0,
                denom: 0,
                want: 0,
            },
            Case {
                name: "full",
                numer: 21,
                denom: 21,
                want: 1000,
            },
            Case {
                name: "ninety",
                numer: 9,
                denom: 10,
                want: 900,
            },
            Case {
                name: "half",
                numer: 1,
                denom: 2,
                want: 500,
            },
            Case {
                name: "zero",
                numer: 0,
                denom: 8,
                want: 0,
            },
        ];
        for case in cases {
            assert_eq!(
                ratio_permille(case.numer, case.denom),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn percentile_table() {
        struct Case {
            name: &'static str,
            sorted: &'static [u64],
            p: u8,
            want: Option<u64>,
        }
        let cases = [
            Case {
                name: "empty",
                sorted: &[],
                p: 50,
                want: None,
            },
            Case {
                name: "single",
                sorted: &[7],
                p: 50,
                want: Some(7),
            },
            Case {
                name: "min",
                sorted: &[10, 20, 30, 40],
                p: 0,
                want: Some(10),
            },
            Case {
                name: "p50_even",
                sorted: &[10, 20, 30, 40],
                p: 50,
                want: Some(20),
            },
            Case {
                name: "p95",
                sorted: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                p: 95,
                want: Some(9),
            },
            Case {
                name: "max",
                sorted: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                p: 100,
                want: Some(10),
            },
        ];
        for case in cases {
            assert_eq!(percentile(case.sorted, case.p), case.want, "{}", case.name);
        }
    }

    #[test]
    fn receive_hop_budget_table() {
        struct Case {
            name: &'static str,
            hops: u8,
            want: u32,
        }
        let cases = [
            Case {
                name: "local",
                hops: 0,
                want: 1,
            },
            Case {
                name: "default",
                hops: 3,
                want: 4,
            },
            Case {
                name: "max",
                hops: 7,
                want: 8,
            },
        ];
        for case in cases {
            assert_eq!(
                receive_hop_budget(Hops::new(case.hops).expect("hops")),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn classify_hop_miss_table() {
        struct Case {
            name: &'static str,
            coll: bool,
            loss: bool,
            loss_percent: u8,
            neighbor_tx: bool,
            want: DropReason,
        }
        let cases = [
            Case {
                name: "local_collision",
                coll: true,
                loss: false,
                loss_percent: 0,
                neighbor_tx: true,
                want: DropReason::Collision,
            },
            Case {
                name: "collision_wins_over_loss",
                coll: true,
                loss: true,
                loss_percent: 10,
                neighbor_tx: true,
                want: DropReason::Collision,
            },
            Case {
                name: "local_loss",
                coll: false,
                loss: true,
                loss_percent: 0,
                neighbor_tx: true,
                want: DropReason::Loss,
            },
            Case {
                name: "lossy_no_offer",
                coll: false,
                loss: false,
                loss_percent: 10,
                neighbor_tx: false,
                want: DropReason::Loss,
            },
            Case {
                name: "lossless_cancel_no_neighbor_tx",
                coll: false,
                loss: false,
                loss_percent: 0,
                neighbor_tx: false,
                want: DropReason::NoOffer,
            },
            Case {
                name: "lossless_neighbor_tx_unexplained",
                coll: false,
                loss: false,
                loss_percent: 0,
                neighbor_tx: true,
                want: DropReason::Silent,
            },
        ];
        for case in cases {
            assert_eq!(
                classify_hop_miss(case.coll, case.loss, case.loss_percent, case.neighbor_tx),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn duplicate_extras_table() {
        struct Case {
            name: &'static str,
            counts: &'static [u64],
            want: u64,
        }
        let cases = [
            Case {
                name: "none",
                counts: &[0, 1, 1, 0],
                want: 0,
            },
            Case {
                name: "one_dup",
                counts: &[2, 1, 0],
                want: 1,
            },
            Case {
                name: "storm",
                counts: &[5, 3, 1],
                want: 6,
            },
        ];
        for case in cases {
            assert_eq!(duplicate_extras(case.counts), case.want, "{}", case.name);
        }
    }

    #[test]
    fn classify_flood_table() {
        let origin = NodeNum::new(31).expect("origin");
        let foreign = NodeNum::new(102).expect("foreign");
        let flood = PacketId::new(3_696_326_656).expect("flood");
        let other = PacketId::new(712_495_105).expect("other");
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            from: NodeNum,
            id: Option<PacketId>,
            want: FloodMatch,
        }
        let cases = [
            Case {
                name: "same_origin_same_id",
                from: origin,
                id: Some(flood),
                want: FloodMatch::Same,
            },
            Case {
                name: "nodeinfo_id_collision_foreign_from",
                from: foreign,
                id: Some(flood),
                want: FloodMatch::ForeignOrigin,
            },
            Case {
                name: "same_origin_other_id",
                from: origin,
                id: Some(other),
                want: FloodMatch::OtherId,
            },
            Case {
                name: "missing_id",
                from: origin,
                id: None,
                want: FloodMatch::OtherId,
            },
        ];
        for case in cases {
            assert_eq!(
                classify_flood(case.from, case.id, origin, flood),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
