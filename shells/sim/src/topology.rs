// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::Snr;
use mesh_router::Rng;

use crate::rng::XorShift32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeomSpec {
    pub n: usize,
    pub seed: u32,
    pub field: u32,
    pub radius: u32,
    pub loss_percent: u8,
    pub delay_ms: u64,
}

impl GeomSpec {
    pub const LEGACY_FIELD: u32 = 100;
    pub const LEGACY_RADIUS: u32 = 50;

    pub const fn legacy(seed: u32, n: usize) -> Self {
        Self {
            n,
            seed,
            field: Self::LEGACY_FIELD,
            radius: Self::LEGACY_RADIUS,
            loss_percent: 0,
            delay_ms: 0,
        }
    }

    pub fn mesh(n: usize, seed: u32, mean_degree: u32) -> Self {
        let field = Self::LEGACY_FIELD;
        let pos = positions(seed, n, field);
        Self {
            n,
            seed,
            field,
            radius: radius_matching_degree(&pos, field, mean_degree),
            loss_percent: 0,
            delay_ms: 0,
        }
    }

    pub const fn with_loss_delay(self, loss_percent: u8, delay_ms: u64) -> Self {
        Self {
            loss_percent,
            delay_ms,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeomEdge {
    pub a: usize,
    pub b: usize,
    pub snr: Snr,
    pub loss_percent: u8,
    pub delay_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeomGraph {
    pub spec: GeomSpec,
    pub pos: Vec<(u32, u32)>,
    pub edges: Vec<GeomEdge>,
}

impl GeomGraph {
    pub fn generate(spec: GeomSpec) -> Self {
        let pos = positions(spec.seed, spec.n, spec.field);
        let mut edges = Vec::new();
        let radius2 = u64::from(spec.radius).saturating_mul(u64::from(spec.radius));
        for a in 0..spec.n {
            for b in (a.saturating_add(1))..spec.n {
                let Some(dist2) = dist2_at(&pos, a, b) else {
                    continue;
                };
                if dist2 > radius2 {
                    continue;
                }
                let dist = integer_sqrt(dist2);
                let drop = i32::try_from(dist / 4).unwrap_or(i32::MAX);
                let snr_db = i8::try_from(12i32.saturating_sub(drop)).unwrap_or(0);
                edges.push(GeomEdge {
                    a,
                    b,
                    snr: Snr::from_db(snr_db),
                    loss_percent: spec.loss_percent,
                    delay_ms: spec.delay_ms,
                });
            }
        }
        Self { spec, pos, edges }
    }

    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        let mut adj = vec![Vec::new(); self.spec.n];
        for edge in &self.edges {
            if let Some(list) = adj.get_mut(edge.a) {
                list.push(edge.b);
            }
            if let Some(list) = adj.get_mut(edge.b) {
                list.push(edge.a);
            }
        }
        adj
    }

    pub fn mean_degree_milli(&self) -> u32 {
        mean_degree_milli(self.spec.n, self.edges.len())
    }
}

fn positions(seed: u32, n: usize, field: u32) -> Vec<(u32, u32)> {
    let field = field.max(1);
    let mut rng = XorShift32::new(seed);
    let mut pos = Vec::with_capacity(n);
    for _ in 0..n {
        pos.push((rng.next_u32() % field, rng.next_u32() % field));
    }
    pos
}

fn dist2_at(pos: &[(u32, u32)], a: usize, b: usize) -> Option<u64> {
    let &(ax, ay) = pos.get(a)?;
    let &(bx, by) = pos.get(b)?;
    let dx = u64::from(ax.abs_diff(bx));
    let dy = u64::from(ay.abs_diff(by));
    Some(dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)))
}

pub fn edge_count_at_radius(pos: &[(u32, u32)], radius: u32) -> usize {
    let radius2 = u64::from(radius).saturating_mul(u64::from(radius));
    let mut n = 0usize;
    for a in 0..pos.len() {
        for b in (a.saturating_add(1))..pos.len() {
            let Some(dist2) = dist2_at(pos, a, b) else {
                continue;
            };
            if dist2 <= radius2 {
                n = n.saturating_add(1);
            }
        }
    }
    n
}

pub fn radius_matching_degree(pos: &[(u32, u32)], field: u32, mean_degree: u32) -> u32 {
    let n = pos.len();
    if n < 2 {
        return 0;
    }
    let want = (n as u64).saturating_mul(u64::from(mean_degree)) / 2;
    let want = want.max(1);
    let mut lo = 0u32;
    let mut hi = field.saturating_mul(2).max(1);
    let mut ans = hi;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        if (edge_count_at_radius(pos, mid) as u64) >= want {
            ans = mid;
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        } else if mid == u32::MAX {
            break;
        } else {
            lo = mid + 1;
        }
    }
    ans
}

pub fn mean_degree_milli(n: usize, links: usize) -> u32 {
    if n == 0 {
        return 0;
    }
    let sum = 2u64.saturating_mul(links as u64).saturating_mul(1000);
    u32::try_from(sum / n as u64).unwrap_or(u32::MAX)
}

pub fn radius_for_mean_degree(n: usize, field: u32, mean_degree: u32) -> u32 {
    let n1 = n.saturating_sub(1).max(1) as u64;
    let field = u64::from(field.max(1));
    let num = u64::from(mean_degree)
        .saturating_mul(field)
        .saturating_mul(field)
        .saturating_mul(113);
    let den = n1.saturating_mul(355).max(1);
    u32::try_from(integer_sqrt(num / den)).unwrap_or(u32::MAX)
}

pub fn hop_distances(adj: &[Vec<usize>], source: usize) -> Vec<Option<u32>> {
    let mut dist = vec![None; adj.len()];
    if adj.get(source).is_none() {
        return dist;
    }
    if let Some(slot) = dist.get_mut(source) {
        *slot = Some(0);
    }
    let mut q = vec![source];
    let mut head = 0usize;
    while let Some(&i) = q.get(head) {
        head = head.saturating_add(1);
        let Some(d) = dist.get(i).copied().flatten() else {
            continue;
        };
        let next = d.saturating_add(1);
        let Some(nbrs) = adj.get(i) else {
            continue;
        };
        for &j in nbrs {
            let Some(slot) = dist.get_mut(j) else {
                continue;
            };
            if slot.is_some() {
                continue;
            }
            *slot = Some(next);
            q.push(j);
        }
    }
    dist
}

pub fn connected_component(adj: &[Vec<usize>], source: usize) -> Vec<usize> {
    if adj.get(source).is_none() {
        return Vec::new();
    }
    let mut seen = vec![false; adj.len()];
    if let Some(flag) = seen.get_mut(source) {
        *flag = true;
    }
    let mut stack = vec![source];
    let mut out = Vec::new();
    while let Some(i) = stack.pop() {
        out.push(i);
        let Some(nbrs) = adj.get(i) else {
            continue;
        };
        for &j in nbrs {
            let Some(flag) = seen.get_mut(j) else {
                continue;
            };
            if *flag {
                continue;
            }
            *flag = true;
            stack.push(j);
        }
    }
    out.sort_unstable();
    out
}

pub fn integer_sqrt(n: u64) -> u64 {
    if n <= 1 {
        return n;
    }
    let mut x = n;
    let mut y = x.saturating_add(1) / 2;
    while y < x {
        x = y;
        y = x.saturating_add(n / x.max(1)) / 2;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_sqrt_table() {
        struct Case {
            name: &'static str,
            n: u64,
            want: u64,
        }
        let cases = [
            Case {
                name: "zero",
                n: 0,
                want: 0,
            },
            Case {
                name: "one",
                n: 1,
                want: 1,
            },
            Case {
                name: "two",
                n: 2,
                want: 1,
            },
            Case {
                name: "perfect",
                n: 2500,
                want: 50,
            },
            Case {
                name: "between",
                n: 2728,
                want: 52,
            },
        ];
        for case in cases {
            assert_eq!(integer_sqrt(case.n), case.want, "{}", case.name);
        }
    }

    #[test]
    fn radius_for_mean_degree_table() {
        struct Case {
            name: &'static str,
            n: usize,
            field: u32,
            degree: u32,
            want: u32,
        }
        let cases = [
            Case {
                name: "legacy_density",
                n: 8,
                field: 100,
                degree: 6,
                want: 52,
            },
            Case {
                name: "n25",
                n: 25,
                field: 100,
                degree: 6,
                want: 28,
            },
            Case {
                name: "n50",
                n: 50,
                field: 100,
                degree: 6,
                want: 19,
            },
            Case {
                name: "n100",
                n: 100,
                field: 100,
                degree: 6,
                want: 13,
            },
            Case {
                name: "n200",
                n: 200,
                field: 100,
                degree: 6,
                want: 9,
            },
        ];
        for case in cases {
            assert_eq!(
                radius_for_mean_degree(case.n, case.field, case.degree),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn hop_distances_table() {
        struct Case {
            name: &'static str,
            adj: &'static [&'static [usize]],
            source: usize,
            want: &'static [Option<u32>],
        }
        let cases = [
            Case {
                name: "line",
                adj: &[&[1], &[0, 2], &[1, 3], &[2]],
                source: 0,
                want: &[Some(0), Some(1), Some(2), Some(3)],
            },
            Case {
                name: "line_from_end",
                adj: &[&[1], &[0, 2], &[1, 3], &[2]],
                source: 3,
                want: &[Some(3), Some(2), Some(1), Some(0)],
            },
            Case {
                name: "split",
                adj: &[&[1], &[0], &[3], &[2]],
                source: 0,
                want: &[Some(0), Some(1), None, None],
            },
            Case {
                name: "star",
                adj: &[&[1, 2, 3], &[0], &[0], &[0]],
                source: 0,
                want: &[Some(0), Some(1), Some(1), Some(1)],
            },
            Case {
                name: "missing_source",
                adj: &[&[1], &[0]],
                source: 9,
                want: &[None, None],
            },
        ];
        for case in cases {
            let adj: Vec<Vec<usize>> = case.adj.iter().map(|r| r.to_vec()).collect();
            assert_eq!(hop_distances(&adj, case.source), case.want, "{}", case.name);
        }
    }

    #[test]
    fn connected_component_table() {
        struct Case {
            name: &'static str,
            adj: &'static [&'static [usize]],
            source: usize,
            want: &'static [usize],
        }
        let cases = [
            Case {
                name: "line",
                adj: &[&[1], &[0, 2], &[1, 3], &[2]],
                source: 0,
                want: &[0, 1, 2, 3],
            },
            Case {
                name: "split",
                adj: &[&[1], &[0], &[3], &[2]],
                source: 0,
                want: &[0, 1],
            },
            Case {
                name: "split_other",
                adj: &[&[1], &[0], &[3], &[2]],
                source: 3,
                want: &[2, 3],
            },
            Case {
                name: "isolated",
                adj: &[&[], &[2], &[1]],
                source: 0,
                want: &[0],
            },
            Case {
                name: "missing_source",
                adj: &[&[1], &[0]],
                source: 9,
                want: &[],
            },
        ];
        for case in cases {
            let adj: Vec<Vec<usize>> = case.adj.iter().map(|r| r.to_vec()).collect();
            assert_eq!(
                connected_component(&adj, case.source),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn generate_is_deterministic_and_stamps_impairment() {
        let spec = GeomSpec::legacy(0xDEAD_BEEF, 8).with_loss_delay(10, 25);
        assert_eq!(GeomGraph::generate(spec), GeomGraph::generate(spec));
        let graph = GeomGraph::generate(spec);
        assert_eq!(graph.pos.len(), 8);
        assert!(!graph.edges.is_empty());
        for edge in &graph.edges {
            assert_eq!(
                (edge.loss_percent, edge.delay_ms),
                (10, 25),
                "edge {}-{}",
                edge.a,
                edge.b
            );
        }
    }

    #[test]
    fn larger_radius_adds_edges() {
        let tight = GeomGraph::generate(GeomSpec {
            n: 12,
            seed: 7,
            field: 100,
            radius: 10,
            loss_percent: 0,
            delay_ms: 0,
        });
        let loose = GeomGraph::generate(GeomSpec {
            n: 12,
            seed: 7,
            field: 100,
            radius: 80,
            loss_percent: 0,
            delay_ms: 0,
        });
        assert_eq!(tight.pos, loose.pos);
        assert!(
            loose.edges.len() > tight.edges.len(),
            "tight={} loose={}",
            tight.edges.len(),
            loose.edges.len()
        );
    }

    #[test]
    fn radius_matching_degree_table() {
        let pos = [(0u32, 0u32), (3, 0), (10, 0)];
        struct Case {
            name: &'static str,
            degree: u32,
            want_radius: u32,
            want_edges: usize,
        }
        let cases = [
            Case {
                name: "one_link",
                degree: 1,
                want_radius: 3,
                want_edges: 1,
            },
            Case {
                name: "all_links",
                degree: 2,
                want_radius: 10,
                want_edges: 3,
            },
        ];
        for case in cases {
            let radius = radius_matching_degree(&pos, 100, case.degree);
            assert_eq!(
                (radius, edge_count_at_radius(&pos, radius)),
                (case.want_radius, case.want_edges),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn mesh_meets_target_degree() {
        for seed in [1u32, 7, 99] {
            for n in [8usize, 25] {
                let spec = GeomSpec::mesh(n, seed, 6);
                let graph = GeomGraph::generate(spec);
                let want = n as u64 * 6 / 2;
                let max = n as u64 * (n as u64 - 1) / 2;
                assert!(
                    (graph.edges.len() as u64) >= want.min(max),
                    "n={n} seed={seed} links={} want={want} r={}",
                    graph.edges.len(),
                    spec.radius
                );
            }
        }
    }

    #[test]
    fn mean_degree_milli_table() {
        struct Case {
            name: &'static str,
            n: usize,
            links: usize,
            want: u32,
        }
        let cases = [
            Case {
                name: "empty",
                n: 0,
                links: 0,
                want: 0,
            },
            Case {
                name: "pair",
                n: 2,
                links: 1,
                want: 1000,
            },
            Case {
                name: "triangle",
                n: 3,
                links: 3,
                want: 2000,
            },
        ];
        for case in cases {
            assert_eq!(
                mean_degree_milli(case.n, case.links),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
