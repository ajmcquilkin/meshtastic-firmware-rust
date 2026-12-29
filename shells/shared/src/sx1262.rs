// SPDX-License-Identifier: MIT OR Apache-2.0

//! SX1262 opcode encoding for Meshtastic LongFast. No I/O.

use mesh_data::RadioPlan;
use mesh_node::{Signal, Snr};

pub const US_LONGFAST_HZ: u32 = 906_875_000;
pub const XTAL_HZ: u32 = 32_000_000;
pub const MESH_SYNC: u8 = 0x2B;
pub const PREAMBLE_SYMBOLS: u16 = 16;
pub const CAD_SYMBOLS: u8 = 4;
pub const SF: u8 = 11;
pub const BW_250: u8 = 0x05;
pub const CR_4_5: u8 = 0x01;
pub const HEADER_EXPLICIT: u8 = 0x00;
pub const CRC_ON: u8 = 0x01;
pub const IQ_STANDARD: u8 = 0x00;
pub const LDRO_OFF: u8 = 0x00;
pub const STDBY_RC: u8 = 0x00;
pub const PACKET_TYPE_LORA: u8 = 0x01;
pub const DCDC: u8 = 0x01;
pub const DIO2_RF_SWITCH: u8 = 0x01;
/// SX126x `DIO3_OUTPUT_1_8` — RAK4631 TCXO is 1.8 V.
pub const TCXO_1V8: u8 = 0x02;
/// 5 ms / 15.625 µs = 320.
pub const TCXO_DELAY: [u8; 3] = [0x00, 0x01, 0x40];
/// Semtech image cal for 902–928 MHz.
pub const CAL_IMAGE_900: [u8; 2] = [0xE1, 0xE9];
pub const PA_SX1262: [u8; 4] = [0x04, 0x07, 0x00, 0x01];
pub const TX_POWER_DBM: u8 = 22;
pub const RAMP_200_US: u8 = 0x04;
pub const CAD_4_SYMB: u8 = 0x02;
pub const CAD_DET_PEAK_SF11: u8 = 25;
pub const CAD_DET_MIN: u8 = 10;
pub const CAD_ONLY: u8 = 0x00;
pub const RX_CONTINUOUS: [u8; 3] = [0xFF, 0xFF, 0xFF];

pub const OP_SET_STANDBY: u8 = 0x80;
pub const OP_SET_PACKET_TYPE: u8 = 0x8A;
pub const OP_SET_RF_FREQUENCY: u8 = 0x86;
pub const OP_SET_PA_CONFIG: u8 = 0x95;
pub const OP_SET_TX_PARAMS: u8 = 0x8E;
pub const OP_SET_BUFFER_BASE: u8 = 0x8F;
pub const OP_SET_MODULATION: u8 = 0x8B;
pub const OP_SET_PACKET: u8 = 0x8C;
pub const OP_SET_DIO_IRQ: u8 = 0x08;
pub const OP_SET_DIO2_RF: u8 = 0x9D;
pub const OP_SET_DIO3_TCXO: u8 = 0x97;
pub const OP_SET_REGULATOR: u8 = 0x96;
pub const OP_CALIBRATE: u8 = 0x89;
pub const OP_CALIBRATE_IMAGE: u8 = 0x98;
pub const OP_SET_RX: u8 = 0x82;
pub const OP_SET_TX: u8 = 0x83;
pub const OP_SET_CAD: u8 = 0xC5;
pub const OP_SET_CAD_PARAMS: u8 = 0x88;
pub const OP_GET_IRQ: u8 = 0x12;
pub const OP_CLR_IRQ: u8 = 0x02;
pub const OP_GET_RX_BUFFER: u8 = 0x13;
pub const OP_GET_PACKET_STATUS: u8 = 0x14;
pub const OP_WRITE_BUFFER: u8 = 0x0E;
pub const OP_READ_BUFFER: u8 = 0x1E;
pub const OP_WRITE_REGISTER: u8 = 0x0D;

pub const REG_SYNC_WORD: u16 = 0x0740;
pub const REG_OCP: u16 = 0x08E7;
pub const REG_IQ_POLARITY: u16 = 0x0736;
pub const OCP_140_MA: u8 = 0x38;
/// SX1262 errata: standard IQ uses 0x0D at `RegIqPolarity`.
pub const IQ_POLARITY_STANDARD: u8 = 0x0D;

pub const IRQ_TX_DONE: u16 = 1 << 0;
pub const IRQ_RX_DONE: u16 = 1 << 1;
pub const IRQ_HEADER_ERR: u16 = 1 << 5;
pub const IRQ_CRC_ERR: u16 = 1 << 6;
pub const IRQ_CAD_DONE: u16 = 1 << 7;
pub const IRQ_CAD_DETECTED: u16 = 1 << 8;
pub const IRQ_TIMEOUT: u16 = 1 << 9;

pub const IRQ_RX_MASK: u16 = IRQ_RX_DONE | IRQ_HEADER_ERR | IRQ_CRC_ERR | IRQ_TIMEOUT;
pub const IRQ_TX_MASK: u16 = IRQ_TX_DONE | IRQ_TIMEOUT;
pub const IRQ_CAD_MASK: u16 = IRQ_CAD_DONE | IRQ_CAD_DETECTED;
pub const IRQ_ALL: u16 = IRQ_RX_MASK | IRQ_TX_MASK | IRQ_CAD_MASK;

pub const INIT_CMDS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub opcode: u8,
    pub args: [u8; 8],
    pub len: u8,
}

impl Cmd {
    pub const fn op(opcode: u8) -> Self {
        Self {
            opcode,
            args: [0; 8],
            len: 0,
        }
    }

    pub const fn one(opcode: u8, a0: u8) -> Self {
        Self {
            opcode,
            args: [a0, 0, 0, 0, 0, 0, 0, 0],
            len: 1,
        }
    }

    pub const fn two(opcode: u8, a0: u8, a1: u8) -> Self {
        Self {
            opcode,
            args: [a0, a1, 0, 0, 0, 0, 0, 0],
            len: 2,
        }
    }

    pub fn args(&self) -> &[u8] {
        self.args.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

pub const fn rf_freq_word(hz: u32) -> u32 {
    let n = (hz as u64).saturating_mul(1u64 << 25);
    (n / XTAL_HZ as u64) as u32
}

pub const fn rf_freq_bytes(hz: u32) -> [u8; 4] {
    rf_freq_word(hz).to_be_bytes()
}

/// RadioLib / Semtech AN1200.22: nibble + `0x4` in each SX126x sync byte.
pub const fn sx126x_sync_word(sw: u8) -> [u8; 2] {
    [(sw & 0xF0) | 0x04, (sw & 0x0F) << 4 | 0x04]
}

pub const fn modulation_params() -> [u8; 4] {
    [SF, BW_250, CR_4_5, LDRO_OFF]
}

pub fn modulation_params_for(plan: &RadioPlan) -> [u8; 4] {
    [
        plan.spreading_factor,
        plan.sx1262_bw(),
        plan.sx1262_cr(),
        plan.ldro(),
    ]
}

pub const fn packet_params(payload_len: u8) -> [u8; 6] {
    let pre = PREAMBLE_SYMBOLS.to_be_bytes();
    match pre {
        [hi, lo] => [hi, lo, HEADER_EXPLICIT, payload_len, CRC_ON, IQ_STANDARD],
    }
}

pub const fn cad_params() -> [u8; 7] {
    [
        CAD_4_SYMB,
        CAD_DET_PEAK_SF11,
        CAD_DET_MIN,
        CAD_ONLY,
        0,
        0,
        0,
    ]
}

pub const fn dio_irq(mask: u16) -> [u8; 8] {
    let m = mask.to_be_bytes();
    match m {
        [hi, lo] => [hi, lo, hi, lo, 0, 0, 0, 0],
    }
}

pub const fn write_reg(addr: u16, data: u8) -> Cmd {
    let a = addr.to_be_bytes();
    match a {
        [hi, lo] => Cmd {
            opcode: OP_WRITE_REGISTER,
            args: [hi, lo, data, 0, 0, 0, 0, 0],
            len: 3,
        },
    }
}

pub const fn write_reg2(addr: u16, d0: u8, d1: u8) -> Cmd {
    let a = addr.to_be_bytes();
    match a {
        [hi, lo] => Cmd {
            opcode: OP_WRITE_REGISTER,
            args: [hi, lo, d0, d1, 0, 0, 0, 0],
            len: 4,
        },
    }
}

pub const fn cmd_bytes4(opcode: u8, data: [u8; 4]) -> Cmd {
    match data {
        [a, b, c, d] => Cmd {
            opcode,
            args: [a, b, c, d, 0, 0, 0, 0],
            len: 4,
        },
    }
}

pub const fn cmd_bytes6(opcode: u8, data: [u8; 6]) -> Cmd {
    match data {
        [a, b, c, d, e, f] => Cmd {
            opcode,
            args: [a, b, c, d, e, f, 0, 0],
            len: 6,
        },
    }
}

pub const fn cmd_bytes7(opcode: u8, data: [u8; 7]) -> Cmd {
    match data {
        [a, b, c, d, e, f, g] => Cmd {
            opcode,
            args: [a, b, c, d, e, f, g, 0],
            len: 7,
        },
    }
}

pub const fn cmd_bytes8(opcode: u8, data: [u8; 8]) -> Cmd {
    Cmd {
        opcode,
        args: data,
        len: 8,
    }
}

pub const fn cmd_set_rx() -> Cmd {
    match RX_CONTINUOUS {
        [a, b, c] => Cmd {
            opcode: OP_SET_RX,
            args: [a, b, c, 0, 0, 0, 0, 0],
            len: 3,
        },
    }
}

pub const fn cmd_set_tx() -> Cmd {
    Cmd {
        opcode: OP_SET_TX,
        args: [0, 0, 0, 0, 0, 0, 0, 0],
        len: 3,
    }
}

pub fn init_cmds(plan: &RadioPlan) -> [Cmd; INIT_CMDS] {
    let freq = rf_freq_bytes(plan.freq_hz);
    let sync = sx126x_sync_word(MESH_SYNC);
    let cal = plan.cal_image();
    [
        Cmd::one(OP_SET_STANDBY, STDBY_RC),
        match TCXO_DELAY {
            [d0, d1, d2] => Cmd {
                opcode: OP_SET_DIO3_TCXO,
                args: [TCXO_1V8, d0, d1, d2, 0, 0, 0, 0],
                len: 4,
            },
        },
        Cmd::one(OP_SET_DIO2_RF, DIO2_RF_SWITCH),
        Cmd::one(OP_SET_REGULATOR, DCDC),
        Cmd::one(OP_CALIBRATE, 0x7F),
        Cmd::one(OP_SET_PACKET_TYPE, PACKET_TYPE_LORA),
        cmd_bytes4(OP_SET_RF_FREQUENCY, freq),
        match cal {
            [a, b] => Cmd::two(OP_CALIBRATE_IMAGE, a, b),
        },
        cmd_bytes4(OP_SET_PA_CONFIG, PA_SX1262),
        Cmd::two(OP_SET_TX_PARAMS, TX_POWER_DBM, RAMP_200_US),
        Cmd::two(OP_SET_BUFFER_BASE, 0, 0),
        cmd_bytes4(OP_SET_MODULATION, modulation_params_for(plan)),
        cmd_bytes6(OP_SET_PACKET, packet_params(0)),
        match sync {
            [hi, lo] => write_reg2(REG_SYNC_WORD, hi, lo),
        },
        write_reg(REG_OCP, OCP_140_MA),
        write_reg(REG_IQ_POLARITY, IQ_POLARITY_STANDARD),
    ]
}

pub const fn cad_busy(irq: u16) -> bool {
    irq & IRQ_CAD_DETECTED != 0
}

pub const fn rx_ok(irq: u16) -> bool {
    irq & IRQ_RX_DONE != 0 && irq & (IRQ_CRC_ERR | IRQ_HEADER_ERR) == 0
}

pub const fn tx_ok(irq: u16) -> bool {
    irq & IRQ_TX_DONE != 0
}

pub fn packet_status_to_signal(rssi_pkt: u8, snr_pkt: i8) -> Signal {
    Signal {
        snr: Snr::from_quarter_db(snr_pkt),
        rssi_dbm: -i16::from(rssi_pkt) / 2,
    }
}

pub const fn irq_from_bytes(hi: u8, lo: u8) -> u16 {
    u16::from_be_bytes([hi, lo])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ChipMode {
        Standby,
        Rx,
        Tx,
        Cad,
    }

    #[derive(Clone, Debug)]
    struct ChipModel {
        mode: ChipMode,
        freq_word: u32,
        sync: u16,
        sf: u8,
        bw: u8,
        cr: u8,
        ldro: u8,
        preamble: u16,
        header: u8,
        crc: u8,
        iq: u8,
        dio2_rf: bool,
        tcxo: u8,
        dcdc: bool,
        cad_symbols: u8,
        irq: u16,
        cad_busy: bool,
        tx: [u8; mesh_wire::MAX_FRAME],
        tx_len: usize,
    }

    impl Default for ChipModel {
        fn default() -> Self {
            Self {
                mode: ChipMode::Standby,
                freq_word: 0,
                sync: 0,
                sf: 0,
                bw: 0,
                cr: 0,
                ldro: 0,
                preamble: 0,
                header: 0,
                crc: 0,
                iq: 0,
                dio2_rf: false,
                tcxo: 0,
                dcdc: false,
                cad_symbols: 0,
                irq: 0,
                cad_busy: false,
                tx: [0; mesh_wire::MAX_FRAME],
                tx_len: 0,
            }
        }
    }

    impl ChipModel {
        fn exec(&mut self, opcode: u8, args: &[u8]) {
            match opcode {
                OP_SET_STANDBY => self.mode = ChipMode::Standby,
                OP_SET_DIO3_TCXO => self.tcxo = args.first().copied().unwrap_or(0),
                OP_SET_DIO2_RF => {
                    self.dio2_rf = args.first().copied().unwrap_or(0) != 0;
                }
                OP_SET_REGULATOR => {
                    self.dcdc = args.first().copied() == Some(DCDC);
                }
                OP_SET_RF_FREQUENCY => {
                    if let (Some(&a), Some(&b), Some(&c), Some(&d)) =
                        (args.first(), args.get(1), args.get(2), args.get(3))
                    {
                        self.freq_word = u32::from_be_bytes([a, b, c, d]);
                    }
                }
                OP_SET_MODULATION => {
                    self.sf = args.first().copied().unwrap_or(0);
                    self.bw = args.get(1).copied().unwrap_or(0);
                    self.cr = args.get(2).copied().unwrap_or(0);
                    self.ldro = args.get(3).copied().unwrap_or(0);
                }
                OP_SET_PACKET => {
                    let hi = args.first().copied().unwrap_or(0);
                    let lo = args.get(1).copied().unwrap_or(0);
                    self.preamble = u16::from_be_bytes([hi, lo]);
                    self.header = args.get(2).copied().unwrap_or(0);
                    self.crc = args.get(4).copied().unwrap_or(0);
                    self.iq = args.get(5).copied().unwrap_or(0);
                }
                OP_SET_CAD_PARAMS => {
                    self.cad_symbols = match args.first().copied().unwrap_or(0) {
                        0 => 1,
                        1 => 2,
                        2 => 4,
                        3 => 8,
                        _ => 16,
                    };
                }
                OP_SET_CAD => {
                    self.mode = ChipMode::Cad;
                    self.irq = IRQ_CAD_DONE;
                    if self.cad_busy {
                        self.irq |= IRQ_CAD_DETECTED;
                    }
                }
                OP_SET_RX => self.mode = ChipMode::Rx,
                OP_SET_TX => {
                    self.mode = ChipMode::Tx;
                    self.irq = IRQ_TX_DONE;
                }
                OP_CLR_IRQ => self.irq = 0,
                OP_WRITE_REGISTER => {
                    if let (Some(&hi), Some(&lo)) = (args.first(), args.get(1)) {
                        let addr = u16::from_be_bytes([hi, lo]);
                        if addr == REG_SYNC_WORD
                            && let (Some(&s0), Some(&s1)) = (args.get(2), args.get(3))
                        {
                            self.sync = u16::from_be_bytes([s0, s1]);
                        }
                    }
                }
                OP_WRITE_BUFFER => {
                    let data = args.get(1..).unwrap_or(&[]);
                    let n = core::cmp::min(data.len(), self.tx.len());
                    if let (Some(dst), Some(src)) = (self.tx.get_mut(..n), data.get(..n)) {
                        dst.copy_from_slice(src);
                        self.tx_len = n;
                    }
                }
                _ => {}
            }
        }

        fn apply_init(&mut self) {
            let plan = RadioPlan::from_config(&mesh_data::DeviceConfig::FACTORY);
            for cmd in init_cmds(&plan) {
                self.exec(cmd.opcode, cmd.args());
            }
        }
    }

    #[test]
    fn us_longfast_freq_word_is_exact() {
        assert_eq!(rf_freq_word(US_LONGFAST_HZ), 0x38AE_0000);
        assert_eq!(rf_freq_bytes(US_LONGFAST_HZ), [0x38, 0xAE, 0x00, 0x00]);
        assert_eq!(rf_freq_word(915_000_000), 0x3930_0000);
    }

    #[test]
    fn mesh_sync_word_is_24b4() {
        assert_eq!(sx126x_sync_word(MESH_SYNC), [0x24, 0xB4]);
        assert_eq!(sx126x_sync_word(0x12), [0x14, 0x24]);
        assert_eq!(sx126x_sync_word(0x34), [0x34, 0x44]);
    }

    #[test]
    fn long_fast_packet_and_modulation() {
        assert_eq!(modulation_params(), [11, BW_250, CR_4_5, LDRO_OFF]);
        assert_eq!(
            packet_params(32),
            [0x00, 0x10, HEADER_EXPLICIT, 32, CRC_ON, IQ_STANDARD]
        );
        assert_eq!(cad_params()[0], CAD_4_SYMB);
        assert_eq!(CAD_SYMBOLS, 4);
    }

    #[test]
    fn packet_status_maps_rssi_and_quarter_db_snr() {
        let s = packet_status_to_signal(80, 12);
        assert_eq!(s.rssi_dbm, -40);
        assert_eq!(s.snr.quarter_db(), 12);
        let s = packet_status_to_signal(160, -32);
        assert_eq!(s.rssi_dbm, -80);
        assert_eq!(s.snr, Snr::from_quarter_db(-32));
        assert_eq!(s.snr.window(), Snr::from_db(-8).window());
    }

    #[test]
    fn cad_irq_detects_busy() {
        assert!(!cad_busy(IRQ_CAD_DONE));
        assert!(cad_busy(IRQ_CAD_DONE | IRQ_CAD_DETECTED));
        assert!(rx_ok(IRQ_RX_DONE));
        assert!(!rx_ok(IRQ_RX_DONE | IRQ_CRC_ERR));
        assert!(tx_ok(IRQ_TX_DONE));
    }

    #[test]
    fn init_sequence_programs_rak_longfast() {
        let mut chip = ChipModel::default();
        chip.apply_init();
        assert_eq!(chip.freq_word, 0x38AE_0000);
        assert_eq!(chip.sync, 0x24B4);
        assert_eq!(chip.sf, 11);
        assert_eq!(chip.bw, BW_250);
        assert_eq!(chip.cr, CR_4_5);
        assert_eq!(chip.ldro, LDRO_OFF);
        assert_eq!(chip.preamble, PREAMBLE_SYMBOLS);
        assert_eq!(chip.header, HEADER_EXPLICIT);
        assert_eq!(chip.crc, CRC_ON);
        assert_eq!(chip.iq, IQ_STANDARD);
        assert!(chip.dio2_rf);
        assert_eq!(chip.tcxo, TCXO_1V8);
        assert!(chip.dcdc);
        assert_eq!(chip.mode, ChipMode::Standby);
        let plan = RadioPlan::from_config(&mesh_data::DeviceConfig::FACTORY);
        let cmds = init_cmds(&plan);
        assert_eq!(cmds.len(), INIT_CMDS);
        assert_eq!(cmds.first().map(|c| c.opcode), Some(OP_SET_STANDBY));
    }

    #[test]
    fn cad_busy_sets_detected_irq() {
        let mut chip = ChipModel::default();
        chip.apply_init();
        chip.cad_busy = true;
        chip.exec(OP_SET_CAD_PARAMS, &cad_params());
        chip.exec(OP_SET_CAD, &[]);
        assert_eq!(chip.mode, ChipMode::Cad);
        assert_eq!(chip.cad_symbols, 4);
        assert!(cad_busy(chip.irq));
        chip.cad_busy = false;
        chip.exec(OP_CLR_IRQ, &[]);
        chip.exec(OP_SET_CAD, &[]);
        assert!(!cad_busy(chip.irq));
        assert_eq!(chip.irq & IRQ_CAD_DONE, IRQ_CAD_DONE);
    }

    #[test]
    fn write_buffer_then_tx_records_frame() {
        let mut chip = ChipModel::default();
        let frame = [0xAAu8, 0xBB, 0xCC, 0xDD];
        let mut args = [0u8; 5];
        if let Some(dst) = args.get_mut(1..) {
            dst.copy_from_slice(&frame);
        }
        chip.exec(OP_WRITE_BUFFER, &args);
        chip.exec(OP_SET_TX, &[0, 0, 0]);
        assert_eq!(chip.tx_len, 4);
        assert_eq!(chip.tx.get(..4), Some(frame.as_slice()));
        assert_eq!(chip.mode, ChipMode::Tx);
        assert!(tx_ok(chip.irq));
    }

    #[test]
    fn set_config_patch_drives_sx1262_setup() {
        use mesh_data::{DeviceConfig, LoRaConfig, LoRaPatch, ModemPreset, RegionCode};

        let live = DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: false,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
                ..LoRaConfig::FACTORY
            },
            ..DeviceConfig::FACTORY
        };
        let patch = LoRaPatch {
            tx_enabled: Some(true),
            region: Some(RegionCode::EU_868),
            modem_preset: Some(ModemPreset::SHORT_FAST),
            ..LoRaPatch::EMPTY
        };
        let cfg = DeviceConfig {
            lora: patch.merge(live.lora),
            ..live
        };
        let plan = RadioPlan::from_config(&cfg);
        assert!(plan.tx_enabled);
        assert_eq!(plan.freq_hz, 869_525_000);
        assert_eq!(plan.spreading_factor, 7);
        assert_eq!(plan.bandwidth_hz, 250_000);
        assert_eq!(plan.coding_rate, 5);
        assert_eq!(plan.channel_psk(), &[1]);

        let mut chip = ChipModel::default();
        for cmd in init_cmds(&plan) {
            chip.exec(cmd.opcode, cmd.args());
        }
        assert_eq!(chip.freq_word, rf_freq_word(869_525_000));
        assert_eq!(chip.sf, 7);
        assert_eq!(chip.bw, BW_250);
        assert_eq!(chip.cr, CR_4_5);
        assert_eq!(chip.sync, 0x24B4);

        let partial = LoRaPatch {
            tx_enabled: Some(true),
            ..LoRaPatch::EMPTY
        };
        let kept = DeviceConfig {
            lora: partial.merge(live.lora),
            ..live
        };
        let us = RadioPlan::from_config(&kept);
        let mut chip = ChipModel::default();
        for cmd in init_cmds(&us) {
            chip.exec(cmd.opcode, cmd.args());
        }
        assert_eq!(chip.freq_word, 0x38AE_0000);
        assert_eq!(chip.sf, 11);
        assert_eq!(chip.bw, BW_250);
        assert_eq!(chip.cr, CR_4_5);
    }
}
