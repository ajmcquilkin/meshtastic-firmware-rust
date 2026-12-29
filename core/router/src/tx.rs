// SPDX-License-Identifier: MIT OR Apache-2.0

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leg {
    Sent,
    Busy,
    Failed,
    Inhibited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxReport {
    pub lora: Leg,
    pub udp: Leg,
}

impl TxReport {
    pub const fn lora_only(leg: Leg) -> Self {
        Self {
            lora: leg,
            udp: Leg::Inhibited,
        }
    }

    pub const fn udp_only(leg: Leg) -> Self {
        Self {
            lora: Leg::Inhibited,
            udp: leg,
        }
    }

    /// LoRa is the mesh medium unless it is inhibited (TX off / no radio).
    pub const fn merge(self) -> Leg {
        if matches!(self.lora, Leg::Inhibited) {
            self.udp
        } else {
            self.lora
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inhibited_is_not_sent() {
        assert_ne!(
            TxReport {
                lora: Leg::Inhibited,
                udp: Leg::Inhibited
            }
            .merge(),
            Leg::Sent
        );
        assert_eq!(TxReport::lora_only(Leg::Inhibited).merge(), Leg::Inhibited);
    }

    #[test]
    fn lora_busy_not_masked_by_udp_sent() {
        let report = TxReport {
            lora: Leg::Busy,
            udp: Leg::Sent,
        };
        assert_eq!(report.merge(), Leg::Busy);
    }

    #[test]
    fn inhibited_lora_falls_back_to_udp() {
        assert_eq!(
            TxReport {
                lora: Leg::Inhibited,
                udp: Leg::Sent
            }
            .merge(),
            Leg::Sent
        );
    }

    #[test]
    fn lora_sent_is_sent() {
        assert_eq!(
            TxReport {
                lora: Leg::Sent,
                udp: Leg::Failed
            }
            .merge(),
            Leg::Sent
        );
    }
}
