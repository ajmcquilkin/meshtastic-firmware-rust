// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{Instant, Leg};

/// SX1262 CAD can miss a preamble; six tries then treat the channel as busy.
pub const CAD_TX_ROUNDS: u8 = 6;
/// CAD scans; remaining rounds TX without CAD.
pub const CAD_SCAN_ROUNDS: u8 = 4;
/// Yield after CAD busy so RX can run. SX1262 CAD_DONE path.
pub const CAD_BACKOFF_MS: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadAction {
    RunCad,
    Transmit,
    Listen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    NeedCad,
    Backoff,
    NeedTx,
    TxWait,
    Done(Leg),
}

pub struct CadTx {
    phase: Phase,
    round: u8,
    backoff_until: Instant,
}

impl CadTx {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            round: 0,
            backoff_until: Instant::ZERO,
        }
    }

    pub fn start(&mut self) {
        self.phase = Phase::NeedCad;
        self.round = 0;
        self.backoff_until = Instant::ZERO;
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    pub fn is_tx_wait(&self) -> bool {
        matches!(self.phase, Phase::TxWait)
    }

    pub fn action(&self) -> Option<CadAction> {
        match self.phase {
            Phase::NeedCad if self.round < CAD_SCAN_ROUNDS => Some(CadAction::RunCad),
            Phase::NeedCad | Phase::NeedTx => Some(CadAction::Transmit),
            Phase::Backoff => Some(CadAction::Listen),
            Phase::Idle | Phase::TxWait | Phase::Done(_) => None,
        }
    }

    pub fn next_wake(&self) -> Option<Instant> {
        match self.phase {
            Phase::Backoff => Some(self.backoff_until),
            _ => None,
        }
    }

    pub fn on_tick(&mut self, now: Instant) {
        if self.phase == Phase::Backoff && now >= self.backoff_until {
            self.phase = if self.round < CAD_SCAN_ROUNDS {
                Phase::NeedCad
            } else {
                Phase::NeedTx
            };
        }
    }

    pub fn on_cad(&mut self, now: Instant, busy: bool) {
        if !matches!(self.phase, Phase::NeedCad) {
            return;
        }
        if !busy {
            self.phase = Phase::NeedTx;
            return;
        }
        self.advance_after_block(now, true);
    }

    pub fn on_cad_failed(&mut self, now: Instant) {
        if !matches!(self.phase, Phase::NeedCad) {
            return;
        }
        self.advance_after_block(now, false);
    }

    pub fn begin_tx(&mut self) {
        if matches!(self.phase, Phase::NeedTx | Phase::NeedCad) {
            self.phase = Phase::TxWait;
        }
    }

    pub fn on_tx_leg(&mut self, now: Instant, leg: Leg) -> Leg {
        if !matches!(self.phase, Phase::TxWait | Phase::NeedTx) {
            return leg;
        }
        match leg {
            Leg::Sent | Leg::Inhibited => {
                self.phase = Phase::Idle;
                leg
            }
            Leg::Busy => {
                self.advance_after_block(now, true);
                if let Phase::Done(done) = self.phase {
                    self.phase = Phase::Idle;
                    done
                } else {
                    Leg::Busy
                }
            }
            Leg::Failed => {
                self.round = self.round.saturating_add(1);
                if self.round >= CAD_TX_ROUNDS {
                    self.phase = Phase::Idle;
                    Leg::Failed
                } else {
                    self.phase = if self.round < CAD_SCAN_ROUNDS {
                        Phase::NeedCad
                    } else {
                        Phase::NeedTx
                    };
                    Leg::Failed
                }
            }
        }
    }

    pub fn take_done(&mut self) -> Option<Leg> {
        match self.phase {
            Phase::Done(leg) => {
                self.phase = Phase::Idle;
                Some(leg)
            }
            _ => None,
        }
    }

    fn advance_after_block(&mut self, now: Instant, backoff: bool) {
        self.round = self.round.saturating_add(1);
        if self.round >= CAD_TX_ROUNDS {
            self.phase = Phase::Done(Leg::Busy);
            return;
        }
        if backoff {
            self.phase = Phase::Backoff;
            self.backoff_until = now.saturating_add_millis(u64::from(CAD_BACKOFF_MS));
        } else if self.round < CAD_SCAN_ROUNDS {
            self.phase = Phase::NeedCad;
        } else {
            self.phase = Phase::NeedTx;
        }
    }
}

impl Default for CadTx {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_four_rounds_request_cad() {
        let mut cad = CadTx::new();
        cad.start();
        assert_eq!(cad.action(), Some(CadAction::RunCad));
        cad.on_cad(Instant::ZERO, true);
        assert_eq!(cad.action(), Some(CadAction::Listen));
        assert_eq!(
            cad.next_wake(),
            Some(Instant::from_millis(u64::from(CAD_BACKOFF_MS)))
        );
    }

    #[test]
    fn rx_tick_during_backoff_does_not_abort() {
        let mut cad = CadTx::new();
        cad.start();
        cad.on_cad(Instant::ZERO, true);
        cad.on_tick(Instant::from_millis(5));
        assert_eq!(cad.action(), Some(CadAction::Listen));
        cad.on_tick(Instant::from_millis(u64::from(CAD_BACKOFF_MS)));
        assert_eq!(cad.action(), Some(CadAction::RunCad));
    }

    #[test]
    fn clear_cad_requests_tx_and_wait_is_non_blocking() {
        let mut cad = CadTx::new();
        cad.start();
        cad.on_cad(Instant::ZERO, false);
        assert_eq!(cad.action(), Some(CadAction::Transmit));
        cad.begin_tx();
        assert_eq!(cad.action(), None);
        assert!(cad.is_tx_wait());
        assert_eq!(cad.on_tx_leg(Instant::ZERO, Leg::Sent), Leg::Sent);
        assert!(cad.is_idle());
    }

    #[test]
    fn four_busy_scans_then_tx_without_cad() {
        let mut cad = CadTx::new();
        cad.start();
        let mut now = Instant::ZERO;
        for _ in 0..CAD_SCAN_ROUNDS {
            assert_eq!(cad.action(), Some(CadAction::RunCad));
            cad.on_cad(now, true);
            now = cad.next_wake().expect("backoff");
            cad.on_tick(now);
        }
        assert_eq!(cad.action(), Some(CadAction::Transmit));
    }

    #[test]
    fn cad_timeout_skips_backoff() {
        let mut cad = CadTx::new();
        cad.start();
        cad.on_cad_failed(Instant::ZERO);
        assert_eq!(cad.action(), Some(CadAction::RunCad));
        assert!(cad.next_wake().is_none());
    }
}
