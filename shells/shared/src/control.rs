// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{
    ConfigKind, DecodeError, DeviceConfig, FromRadio, PersistError, ToRadio, encode_from_radio,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    Invalid,
    PayloadTooLong,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    SetConfig(DeviceConfig),
    GetConfig(ConfigKind),
    SendText(&'a [u8]),
    Reboot,
    WantConfig(u32),
    Heartbeat,
    Disconnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    ConfigSet,
    Config,
    Queued,
    Reboot,
    ConfigNonce(u32),
    Heartbeat,
    Disconnect,
}

pub trait Device {
    fn config(&self) -> DeviceConfig;
    fn set_config(&mut self, cfg: DeviceConfig) -> Result<(), ControlError>;
    fn lora_rssi_dbm(&self) -> i16;
    fn lora_snr_quarter(&self) -> i8;
    fn queue_text(&mut self, text: &[u8]) -> Result<(), ControlError>;
    fn snapshot_logs(&self, out: &mut [u8]) -> usize;
    fn node_num(&self) -> u32;
    fn ipv4(&self) -> Option<[u8; 4]>;
}

pub fn handle<D: Device>(dev: &mut D, cmd: Command<'_>) -> Result<Outcome, ControlError> {
    match cmd {
        Command::SetConfig(cfg) => {
            cfg.validate().map_err(map_persist)?;
            dev.set_config(cfg)?;
            Ok(Outcome::ConfigSet)
        }
        Command::GetConfig(ConfigKind::Lora) => Ok(Outcome::Config),
        Command::SendText(text) => {
            if text.is_empty() {
                return Err(ControlError::Invalid);
            }
            dev.queue_text(text)?;
            Ok(Outcome::Queued)
        }
        Command::Reboot => Ok(Outcome::Reboot),
        Command::WantConfig(id) => Ok(Outcome::ConfigNonce(id)),
        Command::Heartbeat => Ok(Outcome::Heartbeat),
        Command::Disconnect => Ok(Outcome::Disconnect),
    }
}

pub fn from_to_radio(msg: ToRadio<'_>) -> Result<Command<'_>, ControlError> {
    match msg {
        ToRadio::SetConfig(cfg) => Ok(Command::SetConfig(cfg)),
        ToRadio::GetConfig(kind) => Ok(Command::GetConfig(kind)),
        ToRadio::SendText(text) => Ok(Command::SendText(text)),
        ToRadio::Reboot { seconds } if seconds >= 0 => Ok(Command::Reboot),
        ToRadio::Reboot { .. } => Err(ControlError::Invalid),
        ToRadio::WantConfig(id) => Ok(Command::WantConfig(id)),
        ToRadio::Heartbeat { .. } => Ok(Command::Heartbeat),
        ToRadio::Disconnect => Ok(Command::Disconnect),
    }
}

pub fn encode_phone_outcome<D: Device>(
    dev: &D,
    outcome: Outcome,
    out: &mut [u8],
) -> Result<usize, mesh_data::EncodeError> {
    match outcome {
        Outcome::ConfigSet | Outcome::Config => {
            encode_from_radio(FromRadio::Config(dev.config()), out)
        }
        Outcome::Queued | Outcome::Heartbeat | Outcome::Disconnect => Ok(0),
        Outcome::Reboot => encode_from_radio(FromRadio::Rebooted, out),
        Outcome::ConfigNonce(id) => encode_from_radio(FromRadio::ConfigComplete(id), out),
    }
}

pub fn encode_want_config_frames<D: Device>(
    dev: &D,
    nonce: u32,
    out: &mut [u8],
) -> Result<[usize; 3], mesh_data::EncodeError> {
    let mut pos = 0usize;
    let a = encode_from_radio(
        FromRadio::MyInfo {
            node_num: dev.node_num(),
        },
        out.get_mut(pos..).unwrap_or(&mut []),
    )?;
    pos = pos.saturating_add(a);
    let b = encode_from_radio(
        FromRadio::Config(dev.config()),
        out.get_mut(pos..).unwrap_or(&mut []),
    )?;
    pos = pos.saturating_add(b);
    let c = encode_from_radio(
        FromRadio::ConfigComplete(nonce),
        out.get_mut(pos..).unwrap_or(&mut []),
    )?;
    Ok([a, b, c])
}

pub fn to_command_bytes(bytes: &[u8]) -> Result<Command<'_>, ControlError> {
    let msg = mesh_data::decode_to_radio(bytes).map_err(map_decode)?;
    from_to_radio(msg)
}

fn map_decode(err: DecodeError) -> ControlError {
    match err {
        DecodeError::PayloadTooLong => ControlError::PayloadTooLong,
        _ => ControlError::Invalid,
    }
}

fn map_persist(err: PersistError) -> ControlError {
    match err {
        PersistError::Invalid | PersistError::Corrupt => ControlError::Invalid,
        PersistError::BufferFull => ControlError::PayloadTooLong,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::contract::{
        assert_config_persists_across_reboot, assert_control_boot_tx_inhibited,
        assert_control_handle,
    };
    use mesh_data::{
        ConfigStore, FrameDecoder, LoRaConfig, ModemPreset, RamConfigStore, RegionCode,
        encode_frame, encode_to_radio_get_config, encode_to_radio_heartbeat,
        encode_to_radio_reboot, encode_to_radio_set_config, encode_to_radio_text,
        encode_to_radio_want_config,
    };
    use std::vec::Vec;

    struct Fake {
        store: RamConfigStore,
        rssi: i16,
        snr_q: i8,
        queued: Vec<Vec<u8>>,
        logs: Vec<u8>,
        node: u32,
        ip: Option<[u8; 4]>,
        busy: bool,
        fail_long: bool,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                store: RamConfigStore::new(),
                rssi: 0,
                snr_q: 0,
                queued: Vec::new(),
                logs: Vec::new(),
                node: 0,
                ip: None,
                busy: false,
                fail_long: false,
            }
        }
    }

    impl Device for Fake {
        fn config(&self) -> DeviceConfig {
            self.store.load()
        }
        fn set_config(&mut self, cfg: DeviceConfig) -> Result<(), ControlError> {
            self.store.save(&cfg).map_err(map_persist)
        }
        fn lora_rssi_dbm(&self) -> i16 {
            self.rssi
        }
        fn lora_snr_quarter(&self) -> i8 {
            self.snr_q
        }
        fn queue_text(&mut self, text: &[u8]) -> Result<(), ControlError> {
            if self.fail_long {
                return Err(ControlError::PayloadTooLong);
            }
            if self.busy {
                return Err(ControlError::Busy);
            }
            self.queued.push(text.to_vec());
            Ok(())
        }
        fn snapshot_logs(&self, out: &mut [u8]) -> usize {
            let n = core::cmp::min(out.len(), self.logs.len());
            if let (Some(d), Some(s)) = (out.get_mut(..n), self.logs.get(..n)) {
                d.copy_from_slice(s);
            }
            n
        }
        fn node_num(&self) -> u32 {
            self.node
        }
        fn ipv4(&self) -> Option<[u8; 4]> {
            self.ip
        }
    }

    fn phone_cmd(encode: impl Fn(&mut [u8]) -> Result<usize, mesh_data::EncodeError>) -> Vec<u8> {
        let mut buf = [0u8; 512];
        let n = encode(&mut buf).unwrap();
        buf.get(..n).unwrap().to_vec()
    }

    fn drive_phone(dev: &mut Fake, payload: &[u8]) -> Result<Outcome, ControlError> {
        let cmd = to_command_bytes(payload)?;
        handle(dev, cmd)
    }

    fn armed() -> DeviceConfig {
        DeviceConfig {
            lora: LoRaConfig {
                tx_enabled: true,
                region: RegionCode::US,
                modem_preset: ModemPreset::LONG_FAST,
            },
        }
    }

    #[test]
    fn boot_tx_is_inhibited() {
        let fake = Fake::default();
        assert_control_boot_tx_inhibited(&fake).unwrap();
        assert!(!fake.config().lora.tx_enabled);
    }

    #[test]
    fn set_get_config_and_validation() {
        let mut fake = Fake::default();
        assert_control_handle(
            &mut Fake::default(),
            Command::SetConfig(armed()),
            Ok(Outcome::ConfigSet),
        )
        .unwrap();
        let payload = phone_cmd(|b| encode_to_radio_set_config(armed(), b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::ConfigSet));
        assert!(fake.config().lora.tx_enabled);
        let payload = phone_cmd(|b| encode_to_radio_get_config(ConfigKind::Lora, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::Config));
        let payload = phone_cmd(|b| encode_to_radio_set_config(DeviceConfig::FACTORY, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::ConfigSet));
        assert!(!fake.config().lora.tx_enabled);
    }

    #[test]
    fn persist_across_reboot() {
        let mut fake = Fake::default();
        fake.set_config(armed()).unwrap();
        let store = fake.store;
        let rebooted = Fake {
            store,
            ..Fake::default()
        };
        assert_config_persists_across_reboot(&rebooted, armed()).unwrap();
    }

    #[test]
    fn send_reboot_want_config() {
        let mut fake = Fake {
            logs: b"hello-log".to_vec(),
            node: 42,
            ip: Some([192, 168, 2, 5]),
            ..Fake::default()
        };
        let payload = phone_cmd(|b| encode_to_radio_text(b"ping", b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::Queued));
        let payload = phone_cmd(|b| encode_to_radio_reboot(1, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::Reboot));
        let payload = phone_cmd(|b| encode_to_radio_want_config(3, b));
        assert_eq!(
            drive_phone(&mut fake, &payload),
            Ok(Outcome::ConfigNonce(3))
        );
        let payload = phone_cmd(|b| encode_to_radio_heartbeat(1, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::Heartbeat));
    }

    #[test]
    fn invalid_input_is_rejected() {
        assert_eq!(to_command_bytes(&[0xff, 0x00]), Err(ControlError::Invalid));
        let mut buf = [0u8; 512];
        let n = encode_to_radio_reboot(-1, &mut buf).unwrap();
        assert_eq!(
            to_command_bytes(buf.get(..n).unwrap()),
            Err(ControlError::Invalid)
        );
        let mut fake = Fake {
            fail_long: true,
            ..Fake::default()
        };
        assert_eq!(
            handle(&mut fake, Command::SendText(b"x")),
            Err(ControlError::PayloadTooLong)
        );
        fake.fail_long = false;
        fake.busy = true;
        assert_eq!(
            handle(&mut fake, Command::SendText(b"x")),
            Err(ControlError::Busy)
        );
        assert_eq!(
            handle(&mut fake, Command::SendText(b"")),
            Err(ControlError::Invalid)
        );
    }

    #[test]
    fn framed_phoneapi_set_config() {
        let mut phone = Fake::default();
        let mut payload = [0u8; 64];
        let n = encode_to_radio_set_config(armed(), &mut payload).unwrap();
        let mut framed = [0u8; 80];
        let flen = encode_frame(payload.get(..n).unwrap(), &mut framed).unwrap();
        let mut dec = FrameDecoder::new();
        let mut got = None;
        for b in framed.get(..flen).unwrap() {
            got = dec.push(*b).unwrap();
        }
        let body = got.expect("frame");
        assert_eq!(drive_phone(&mut phone, body), Ok(Outcome::ConfigSet));
        assert!(phone.config().lora.tx_enabled);
    }
}
