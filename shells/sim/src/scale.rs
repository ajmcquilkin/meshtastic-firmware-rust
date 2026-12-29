// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::SendError;
use mesh_wire::{Destination, Hops, PacketId};

use crate::metrics::Metrics;
use crate::slotted::{SlottedTxSpec, mix_permille};
use crate::topology::GeomSpec;
use crate::{Instant, geometric_topology};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetrySpec {
    pub enabled: bool,
    pub stock_permille: u16,
}

impl RetrySpec {
    pub const OFF: Self = Self {
        enabled: false,
        stock_permille: 0,
    };

    pub const ALL: Self = Self {
        enabled: true,
        stock_permille: 0,
    };

    pub const MIX_50: Self = Self {
        enabled: true,
        stock_permille: 500,
    };

    pub fn enabled_for(self, i: usize, seed: u32) -> bool {
        if !self.enabled {
            return false;
        }
        mix_permille(i, seed) >= u32::from(self.stock_permille.min(1000))
    }

    pub const fn tx_bound(self) -> u64 {
        if self.enabled { 2 } else { 1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleSpec {
    pub geom: GeomSpec,
    pub source: usize,
    pub hop_limit: Hops,
    pub until_ms: u64,
    pub event_cap: u64,
    pub slotted: SlottedTxSpec,
    pub retry: RetrySpec,
}

impl ScaleSpec {
    pub const DEFAULT_EVENT_CAP: u64 = 2_000_000;
    pub const DEFAULT_UNTIL_MS: u64 = 60_000;
    pub const DEFAULT_MEAN_DEGREE: u32 = 6;

    pub fn mesh(n: usize, seed: u32) -> Self {
        Self {
            geom: GeomSpec::mesh(n, seed, Self::DEFAULT_MEAN_DEGREE),
            source: 0,
            hop_limit: Hops::DEFAULT,
            until_ms: Self::DEFAULT_UNTIL_MS,
            event_cap: Self::DEFAULT_EVENT_CAP,
            slotted: SlottedTxSpec::OFF,
            retry: RetrySpec::OFF,
        }
    }

    pub fn with_degree(self, mean_degree: u32) -> Self {
        Self {
            geom: GeomSpec::mesh(self.geom.n, self.geom.seed, mean_degree)
                .with_loss_delay(self.geom.loss_percent, self.geom.delay_ms),
            ..self
        }
    }

    pub const fn with_loss_delay(self, loss_percent: u8, delay_ms: u64) -> Self {
        Self {
            geom: self.geom.with_loss_delay(loss_percent, delay_ms),
            ..self
        }
    }

    pub const fn with_slotted(self, slotted: SlottedTxSpec) -> Self {
        Self { slotted, ..self }
    }

    pub const fn with_retry(self, retry: RetrySpec) -> Self {
        Self { retry, ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScaleOutcome {
    pub flood_id: PacketId,
    pub metrics: Metrics,
}

pub fn run_scale(spec: ScaleSpec) -> Result<ScaleOutcome, SendError> {
    let mut sim = geometric_topology(spec.geom);
    sim.set_slotted(spec.slotted);
    sim.set_retry(spec.retry);
    sim.set_event_cap(spec.event_cap);
    let flood_id = sim.send_text(
        spec.source,
        Instant::ZERO,
        Destination::BROADCAST,
        spec.hop_limit,
        b"flood",
    )?;
    sim.run_until(Instant::from_millis(spec.until_ms));
    Ok(ScaleOutcome {
        flood_id,
        metrics: Metrics::collect(&sim, spec.geom, spec.source, spec.hop_limit, flood_id),
    })
}

pub fn mesh_radius(n: usize, seed: u32) -> u32 {
    GeomSpec::mesh(n, seed, ScaleSpec::DEFAULT_MEAN_DEGREE).radius
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::GeomGraph;

    #[test]
    fn mesh_spec_uses_degree_radius() {
        let spec = ScaleSpec::mesh(25, 1);
        let radius = mesh_radius(25, 1);
        assert_eq!(
            spec,
            ScaleSpec {
                geom: GeomSpec {
                    n: 25,
                    seed: 1,
                    field: 100,
                    radius,
                    loss_percent: 0,
                    delay_ms: 0,
                },
                source: 0,
                hop_limit: Hops::DEFAULT,
                until_ms: 60_000,
                event_cap: 2_000_000,
                slotted: SlottedTxSpec::OFF,
                retry: RetrySpec::OFF,
            }
        );
        let graph = GeomGraph::generate(spec.geom);
        assert!(
            graph.edges.len() as u64 >= 25 * 6 / 2,
            "links={} radius={radius}",
            graph.edges.len()
        );
    }

    #[test]
    fn always_connected_pair_is_deterministic() {
        let spec = ScaleSpec {
            geom: GeomSpec {
                n: 2,
                seed: 1,
                field: 100,
                radius: 200,
                loss_percent: 0,
                delay_ms: 0,
            },
            source: 0,
            hop_limit: Hops::DEFAULT,
            until_ms: 5_000,
            event_cap: 50_000,
            slotted: SlottedTxSpec::OFF,
            retry: RetrySpec::OFF,
        };
        assert_eq!(GeomGraph::generate(spec.geom).edges.len(), 1);
        let a = run_scale(spec).expect("a");
        let b = run_scale(spec).expect("b");
        assert_eq!(a, b);
        assert_eq!(a.metrics.n, 2);
        assert_eq!(a.metrics.component, 2);
        assert_eq!(a.metrics.delivery_denom, 1);
        assert!(!a.metrics.truncated);
    }

    #[test]
    fn retry_enabled_for_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            spec: RetrySpec,
            i: usize,
            seed: u32,
            want: bool,
        }
        let cases = [
            Case {
                name: "off",
                spec: RetrySpec::OFF,
                i: 0,
                seed: 1,
                want: false,
            },
            Case {
                name: "all_on",
                spec: RetrySpec::ALL,
                i: 3,
                seed: 7,
                want: true,
            },
            Case {
                name: "mix50_matches_unslotted_split",
                spec: RetrySpec::MIX_50,
                i: 0,
                seed: 1,
                want: mix_permille(0, 1) >= 500,
            },
        ];
        for case in cases {
            assert_eq!(
                case.spec.enabled_for(case.i, case.seed),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn retry_tx_bound_table() {
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            spec: RetrySpec,
            want: u64,
        }
        let cases = [
            Case {
                name: "off",
                spec: RetrySpec::OFF,
                want: 1,
            },
            Case {
                name: "all",
                spec: RetrySpec::ALL,
                want: 2,
            },
            Case {
                name: "mix50",
                spec: RetrySpec::MIX_50,
                want: 2,
            },
        ];
        for case in cases {
            assert_eq!(case.spec.tx_bound(), case.want, "{}", case.name);
        }
    }
}
