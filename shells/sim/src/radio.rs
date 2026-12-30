// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::{Instant, Snr};
use mesh_router::Rng;

use crate::rng::XorShift32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub peer: usize,
    pub snr: Snr,
    pub loss_percent: u8,
    pub delay_ms: u64,
}

struct Air {
    sender: usize,
    start: Instant,
    end: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    Collision,
    Loss,
    NoOffer,
    Silent,
}

pub struct RxOffer {
    pub peer: usize,
    pub snr: Snr,
    pub delay_ms: u64,
    pub drop: Option<DropReason>,
}

pub struct Medium {
    links: Vec<Vec<Link>>,
    air: Vec<Air>,
    loss_rng: XorShift32,
    pub collisions: u64,
}

impl Medium {
    pub fn new(seed: u32) -> Self {
        Self {
            links: Vec::new(),
            air: Vec::new(),
            loss_rng: XorShift32::new(seed ^ 0xA5A5_A5A5),
            collisions: 0,
        }
    }

    pub fn add_node(&mut self) {
        self.links.push(Vec::new());
    }

    pub fn link_directed(
        &mut self,
        src: usize,
        dst: usize,
        snr: Snr,
        loss_percent: u8,
        delay_ms: u64,
    ) {
        if src == dst {
            return;
        }
        let Some(list) = self.links.get_mut(src) else {
            return;
        };
        if let Some(existing) = list.iter_mut().find(|l| l.peer == dst) {
            existing.snr = snr;
            existing.loss_percent = loss_percent;
            existing.delay_ms = delay_ms;
            return;
        }
        list.push(Link {
            peer: dst,
            snr,
            loss_percent,
            delay_ms,
        });
    }

    pub fn link(&mut self, a: usize, b: usize, snr: Snr, loss_percent: u8, delay_ms: u64) {
        self.link_directed(a, b, snr, loss_percent, delay_ms);
        self.link_directed(b, a, snr, loss_percent, delay_ms);
    }

    pub fn unlink_directed(&mut self, src: usize, dst: usize) {
        if let Some(list) = self.links.get_mut(src) {
            list.retain(|l| l.peer != dst);
        }
    }

    pub fn unlink(&mut self, a: usize, b: usize) {
        self.unlink_directed(a, b);
        self.unlink_directed(b, a);
    }

    pub fn neighbors(&self, a: usize) -> &[Link] {
        self.links.get(a).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn are_neighbors(&self, src: usize, dst: usize) -> bool {
        self.neighbors(src).iter().any(|l| l.peer == dst)
    }

    pub fn directed_link_count(&self) -> usize {
        self.links.iter().map(Vec::len).sum()
    }

    pub fn link_count(&self) -> usize {
        let mut n = 0usize;
        for (src, list) in self.links.iter().enumerate() {
            for link in list {
                let dst = link.peer;
                if src < dst || (src > dst && !self.are_neighbors(dst, src)) {
                    n = n.saturating_add(1);
                }
            }
        }
        n
    }

    pub fn prune(&mut self, now: Instant) {
        self.air.retain(|air| air.end > now);
    }

    pub fn air_len(&self) -> usize {
        self.air.len()
    }

    pub fn cad_busy(&self, node: usize, now: Instant) -> bool {
        self.air.iter().any(|air| {
            air.sender != node
                && now >= air.start
                && now < air.end
                && self.are_neighbors(air.sender, node)
        })
    }

    pub fn begin_tx(&mut self, sender: usize, start: Instant, end: Instant) {
        self.prune(start);
        self.air.push(Air { sender, start, end });
    }

    pub fn spread(&mut self, sender: usize, start: Instant, end: Instant) -> Vec<RxOffer> {
        let Some(links) = self.links.get(sender).cloned() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for link in links {
            if link.loss_percent > 0
                && self.loss_rng.next_u32() % 100 < u32::from(link.loss_percent)
            {
                out.push(RxOffer {
                    peer: link.peer,
                    snr: link.snr,
                    delay_ms: link.delay_ms,
                    drop: Some(DropReason::Loss),
                });
                continue;
            }
            let other = self.capture_snr(link.peer, start, end, sender);
            let drop = match other {
                Some(snr) if snr > link.snr => Some(DropReason::Collision),
                Some(snr) if snr == link.snr => {
                    self.collisions = self.collisions.saturating_add(1);
                    Some(DropReason::Collision)
                }
                Some(_) => None,
                None => None,
            };
            out.push(RxOffer {
                peer: link.peer,
                snr: link.snr,
                delay_ms: link.delay_ms,
                drop,
            });
        }
        out
    }

    fn capture_snr(
        &self,
        receiver: usize,
        start: Instant,
        end: Instant,
        except: usize,
    ) -> Option<Snr> {
        let mut best: Option<Snr> = None;
        for air in &self.air {
            if air.sender == except {
                continue;
            }
            if air.end <= start || air.start >= end {
                continue;
            }
            let Some(link) = self
                .links
                .get(air.sender)
                .and_then(|list| list.iter().find(|l| l.peer == receiver))
            else {
                continue;
            };
            best = Some(match best {
                Some(s) if s >= link.snr => s,
                _ => link.snr,
            });
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_snr_overlap_is_collision() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.add_node();
        m.link(0, 1, Snr::from_db(0), 0, 0);
        m.link(2, 1, Snr::from_db(0), 0, 0);
        let start = Instant::ZERO;
        let end = Instant::from_millis(100);
        m.begin_tx(0, start, end);
        m.begin_tx(2, start, end);
        let offers = m.spread(0, start, end);
        let to_hub = offers.iter().find(|o| o.peer == 1).expect("hub");
        assert_eq!(to_hub.drop, Some(DropReason::Collision));
        assert!(m.collisions >= 1);
    }

    #[test]
    fn higher_snr_captures() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.add_node();
        m.link(0, 1, Snr::from_db(-8), 0, 0);
        m.link(2, 1, Snr::from_db(8), 0, 0);
        let start = Instant::ZERO;
        let end = Instant::from_millis(100);
        m.begin_tx(0, start, end);
        m.begin_tx(2, start, end);
        let weak = m.spread(0, start, end);
        let strong = m.spread(2, start, end);
        assert_eq!(
            weak.iter().find(|o| o.peer == 1).expect("w").drop,
            Some(DropReason::Collision)
        );
        assert_eq!(strong.iter().find(|o| o.peer == 1).expect("s").drop, None);
    }

    #[test]
    fn cad_busy_only_for_neighbors() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.add_node();
        m.link(0, 1, Snr::from_db(0), 0, 0);
        let start = Instant::ZERO;
        let end = Instant::from_millis(50);
        m.begin_tx(0, start, end);
        assert!(m.cad_busy(1, Instant::from_millis(10)));
        assert!(!m.cad_busy(2, Instant::from_millis(10)));
        assert!(!m.cad_busy(1, Instant::from_millis(50)));
    }

    #[test]
    fn full_loss_is_drop_not_deliver() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.link(0, 1, Snr::from_db(8), 100, 0);
        let start = Instant::ZERO;
        let end = Instant::from_millis(100);
        m.begin_tx(0, start, end);
        let offers = m.spread(0, start, end);
        assert_eq!(
            offers.iter().map(|o| (o.peer, o.drop)).collect::<Vec<_>>(),
            vec![(1, Some(DropReason::Loss))]
        );
    }

    #[test]
    fn directed_spread_unlink_and_counts() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Case {
            name: &'static str,
            directed: bool,
            unlink: Option<(usize, usize, bool)>,
            spread_from: usize,
            want_peers: &'static [usize],
            want_undirected: usize,
            want_directed: usize,
        }
        const CASES: &[Case] = &[
            Case {
                name: "a_to_b_only",
                directed: true,
                unlink: None,
                spread_from: 0,
                want_peers: &[1],
                want_undirected: 1,
                want_directed: 1,
            },
            Case {
                name: "b_has_no_reverse",
                directed: true,
                unlink: None,
                spread_from: 1,
                want_peers: &[],
                want_undirected: 1,
                want_directed: 1,
            },
            Case {
                name: "symmetric_both_ways",
                directed: false,
                unlink: None,
                spread_from: 0,
                want_peers: &[1],
                want_undirected: 1,
                want_directed: 2,
            },
            Case {
                name: "unlink_directed_leaves_reverse",
                directed: false,
                unlink: Some((0, 1, true)),
                spread_from: 0,
                want_peers: &[],
                want_undirected: 1,
                want_directed: 1,
            },
            Case {
                name: "unlink_both_clears",
                directed: false,
                unlink: Some((0, 1, false)),
                spread_from: 0,
                want_peers: &[],
                want_undirected: 0,
                want_directed: 0,
            },
        ];
        let got: Vec<(&str, Vec<usize>, usize, usize)> = CASES
            .iter()
            .map(|case| {
                let mut m = Medium::new(1);
                m.add_node();
                m.add_node();
                if case.directed {
                    m.link_directed(0, 1, Snr::from_db(8), 0, 0);
                } else {
                    m.link(0, 1, Snr::from_db(8), 0, 0);
                }
                if let Some((src, dst, directed)) = case.unlink {
                    if directed {
                        m.unlink_directed(src, dst);
                    } else {
                        m.unlink(src, dst);
                    }
                }
                let start = Instant::ZERO;
                let end = Instant::from_millis(100);
                m.begin_tx(case.spread_from, start, end);
                let peers: Vec<usize> = m
                    .spread(case.spread_from, start, end)
                    .iter()
                    .map(|o| o.peer)
                    .collect();
                (case.name, peers, m.link_count(), m.directed_link_count())
            })
            .collect();
        let want: Vec<(&str, Vec<usize>, usize, usize)> = CASES
            .iter()
            .map(|case| {
                (
                    case.name,
                    case.want_peers.to_vec(),
                    case.want_undirected,
                    case.want_directed,
                )
            })
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn cad_busy_follows_tx_direction() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.link_directed(0, 1, Snr::from_db(0), 0, 0);
        let start = Instant::ZERO;
        let end = Instant::from_millis(50);
        m.begin_tx(0, start, end);
        assert_eq!(
            (
                m.cad_busy(1, Instant::from_millis(10)),
                m.cad_busy(0, Instant::from_millis(10))
            ),
            (true, false)
        );
    }

    #[test]
    fn link_directed_upserts_same_edge() {
        let mut m = Medium::new(1);
        m.add_node();
        m.add_node();
        m.link_directed(0, 1, Snr::from_db(4), 0, 0);
        m.link_directed(0, 1, Snr::from_db(-8), 10, 25);
        assert_eq!(
            m.neighbors(0),
            [Link {
                peer: 1,
                snr: Snr::from_db(-8),
                loss_percent: 10,
                delay_ms: 25,
            }]
        );
        assert_eq!(m.directed_link_count(), 1);
    }
}
