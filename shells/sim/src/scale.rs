// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::SendError;
use mesh_wire::{Destination, Hops, PacketId};

use crate::metrics::Metrics;
use crate::scenario::Scenario;
use crate::topology::{GeomGraph, GeomSpec};
use crate::{Instant, Sim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleSpec {
    pub geom: GeomSpec,
    pub runtime_seed: u32,
    pub source: usize,
    pub hop_limit: Hops,
    pub until_ms: u64,
    pub event_cap: u64,
}

impl ScaleSpec {
    pub const DEFAULT_EVENT_CAP: u64 = 2_000_000;
    pub const DEFAULT_UNTIL_MS: u64 = 60_000;
    pub const DEFAULT_MEAN_DEGREE: u32 = 6;

    pub fn mesh(n: usize, seed: u32) -> Self {
        Self {
            geom: GeomSpec::mesh(n, seed, Self::DEFAULT_MEAN_DEGREE),
            runtime_seed: seed,
            source: 0,
            hop_limit: Hops::DEFAULT,
            until_ms: Self::DEFAULT_UNTIL_MS,
            event_cap: Self::DEFAULT_EVENT_CAP,
        }
    }

    pub const fn with_runtime_seed(self, runtime_seed: u32) -> Self {
        Self {
            runtime_seed,
            ..self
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScaleOutcome {
    pub flood_id: PacketId,
    pub metrics: Metrics,
}

pub fn run_scale(spec: ScaleSpec) -> Result<ScaleOutcome, SendError> {
    let graph = GeomGraph::generate(spec.geom);
    let mut sim = Sim::from_scenario(&Scenario::from_graph(&graph), spec.runtime_seed);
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
                runtime_seed: 1,
                source: 0,
                hop_limit: Hops::DEFAULT,
                until_ms: 60_000,
                event_cap: 2_000_000,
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
            runtime_seed: 1,
            source: 0,
            hop_limit: Hops::DEFAULT,
            until_ms: 5_000,
            event_cap: 50_000,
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
}
