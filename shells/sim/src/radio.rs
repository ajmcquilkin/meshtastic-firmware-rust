// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::{Instant, Snr};
use mesh_router::Rng;

use crate::rng::XorShift32;

#[derive(Clone, Copy, Debug)]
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
}

pub(crate) struct RxOffer {
    pub peer: usize,
    pub snr: Snr,
    pub delay_ms: u64,
    pub drop: Option<DropReason>,
}

pub(crate) struct Medium {
    links: Vec<Vec<Link>>,
    air: Vec<Air>,
    loss_rng: XorShift32,
    pub collisions: u64,
}

impl Medium {
    pub(crate) fn new(seed: u32) -> Self {
        Self {
            links: Vec::new(),
            air: Vec::new(),
            loss_rng: XorShift32::new(seed ^ 0xA5A5_A5A5),
            collisions: 0,
        }
    }

    pub(crate) fn add_node(&mut self) {
        self.links.push(Vec::new());
    }

    pub(crate) fn link(&mut self, a: usize, b: usize, snr: Snr, loss_percent: u8, delay_ms: u64) {
        if a == b {
            return;
        }
        if let Some(list) = self.links.get_mut(a) {
            list.push(Link {
                peer: b,
                snr,
                loss_percent,
                delay_ms,
            });
        }
        if let Some(list) = self.links.get_mut(b) {
            list.push(Link {
                peer: a,
                snr,
                loss_percent,
                delay_ms,
            });
        }
    }

    pub(crate) fn neighbors(&self, a: usize) -> &[Link] {
        self.links.get(a).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn are_neighbors(&self, a: usize, b: usize) -> bool {
        self.neighbors(a).iter().any(|l| l.peer == b)
    }

    pub(crate) fn prune(&mut self, now: Instant) {
        self.air.retain(|air| air.end > now);
    }

    pub(crate) fn air_len(&self) -> usize {
        self.air.len()
    }

    pub(crate) fn cad_busy(&self, node: usize, now: Instant) -> bool {
        self.air.iter().any(|air| {
            air.sender != node
                && now >= air.start
                && now < air.end
                && self.are_neighbors(node, air.sender)
        })
    }

    pub(crate) fn begin_tx(&mut self, sender: usize, start: Instant, end: Instant) {
        self.prune(start);
        self.air.push(Air { sender, start, end });
    }

    pub(crate) fn spread(&mut self, sender: usize, start: Instant, end: Instant) -> Vec<RxOffer> {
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
}
