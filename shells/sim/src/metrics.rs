// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::{Hops, PacketId};

use crate::topology::{GeomSpec, connected_component, mean_degree_milli};
use crate::{LoggedTx, NodeNum, Sim};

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

        let mut flood_tx_per_node = vec![0u64; n];
        let mut airtime_ms = 0u64;
        let mut last_ms = 0u64;
        for tx in sim.flood_txs(flood_id) {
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
            if d.header.id != Some(flood_id) {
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

    pub fn flood_tx_min(&self) -> u64 {
        self.flood_tx_per_node.iter().copied().min().unwrap_or(0)
    }

    pub fn flood_tx_max(&self) -> u64 {
        self.flood_tx_per_node.iter().copied().max().unwrap_or(0)
    }

    pub fn markdown_header() -> &'static str {
        "| n | seed | loss% | delay_ms | radius | degree | hops | links | comp | delivered | ratio | flood_tx | tx_min | tx_max | dups | coll | p50_ms | p95_ms | max_ms | air_ms | horizon_ms | util‰ | events | trunc |"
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
        let degree = format!(
            "{}.{:03}",
            self.mean_degree_milli / 1000,
            self.mean_degree_milli % 1000
        );
        format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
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

impl Sim {
    pub fn flood_txs(&self, flood_id: PacketId) -> impl Iterator<Item = &LoggedTx> {
        self.txs
            .iter()
            .filter(move |t| t.header.id == Some(flood_id))
    }

    pub fn index_of(&self, num: NodeNum) -> Option<usize> {
        (0..self.node_count()).find(|&i| self.node(i).map(|n| n.num()) == Some(num))
    }

    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        (0..self.node_count())
            .map(|i| self.neighbors(i).iter().map(|l| l.peer).collect())
            .collect()
    }

    pub fn link_count(&self) -> usize {
        self.adjacency().iter().map(Vec::len).sum::<usize>() / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
