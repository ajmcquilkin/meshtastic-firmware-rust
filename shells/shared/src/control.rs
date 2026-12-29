// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{
    ClientPacket, ConfigExt, ConfigKind, DecodeError, DeviceConfig, FromRadio, LoRaPatch,
    MESHRS_VERSION, MeshrsFromRadio, MeshrsToRadio, Owner, PersistError, SavedPosition, ToRadio,
    WANT_CONFIG_FRAMES, decode_meshrs_to_radio, encode_from_radio, encode_from_radio_id,
    encode_meshrs_from_radio,
};
use mesh_node::{ClientTime, TimeQuality, TimeSource, UnixMillis};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    Invalid,
    PayloadTooLong,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    SetConfig(LoRaPatch),
    GetConfig(ConfigKind),
    SendPacket(ClientPacket<'a>),
    SetOwner(Owner),
    SetFixedPosition(SavedPosition),
    RemoveFixedPosition,
    SetTime(UnixMillis),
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
    OwnerSet,
    PositionSet,
    TimeSet,
    Reboot,
    ConfigNonce(u32),
    Heartbeat,
    Disconnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshrsCommand {
    Hello { version: u32 },
    SetConfigExt(ConfigExt),
    GetConfigExt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshrsOutcome {
    Hello { version: u32 },
    ConfigExt,
    ConfigExtSet,
}

pub trait Device {
    fn config(&self) -> DeviceConfig;
    fn set_config(&mut self, cfg: DeviceConfig) -> Result<(), ControlError>;
    fn lora_rssi_dbm(&self) -> i16;
    fn lora_snr_quarter(&self) -> i8;
    fn queue_packet(&mut self, pkt: ClientPacket<'_>) -> Result<(), ControlError>;
    fn snapshot_logs(&self, out: &mut [u8]) -> usize;
    fn node_num(&self) -> u32;
    fn ipv4(&self) -> Option<[u8; 4]>;
    fn client_time(&self) -> ClientTime;
    fn set_client_time(&mut self, time: ClientTime) -> Result<(), ControlError>;

    fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
        self.client_time().now_unix()
    }

    fn last_sync_age_ms(&self) -> Option<u64> {
        None
    }
}

pub fn handle<D: Device>(dev: &mut D, cmd: Command<'_>) -> Result<Outcome, ControlError> {
    match cmd {
        Command::SetConfig(patch) => {
            let mut live = dev.config();
            live.lora = patch.merge(live.lora);
            live.validate().map_err(map_persist)?;
            dev.set_config(live)?;
            Ok(Outcome::ConfigSet)
        }
        Command::GetConfig(ConfigKind::Lora) => Ok(Outcome::Config),
        Command::SendPacket(pkt) => {
            if pkt.channel != 0 {
                return Err(ControlError::Invalid);
            }
            dev.queue_packet(pkt)?;
            Ok(Outcome::Queued)
        }
        Command::SetOwner(owner) => {
            let mut live = dev.config();
            live.owner = owner;
            live.validate().map_err(map_persist)?;
            dev.set_config(live)?;
            Ok(Outcome::OwnerSet)
        }
        Command::SetFixedPosition(pos) => {
            let mut live = dev.config();
            live.position = Some(pos);
            live.validate().map_err(map_persist)?;
            dev.set_config(live)?;
            Ok(Outcome::PositionSet)
        }
        Command::RemoveFixedPosition => {
            let mut live = dev.config();
            live.position = None;
            live.validate().map_err(map_persist)?;
            dev.set_config(live)?;
            Ok(Outcome::PositionSet)
        }
        Command::SetTime(unix) => {
            dev.set_client_time(ClientTime::from_unix(unix))?;
            Ok(Outcome::TimeSet)
        }
        Command::Reboot => Ok(Outcome::Reboot),
        Command::WantConfig(id) => Ok(Outcome::ConfigNonce(id)),
        Command::Heartbeat => Ok(Outcome::Heartbeat),
        Command::Disconnect => Ok(Outcome::Disconnect),
    }
}

pub fn handle_meshrs<D: Device>(
    dev: &mut D,
    cmd: MeshrsCommand,
) -> Result<MeshrsOutcome, ControlError> {
    match cmd {
        MeshrsCommand::Hello { version: 0 } => Err(ControlError::Invalid),
        MeshrsCommand::Hello { .. } => Ok(MeshrsOutcome::Hello {
            version: MESHRS_VERSION,
        }),
        MeshrsCommand::SetConfigExt(ext) => {
            let mut live = dev.config();
            live.ext = ext;
            live.validate().map_err(map_persist)?;
            dev.set_config(live)?;
            Ok(MeshrsOutcome::ConfigExtSet)
        }
        MeshrsCommand::GetConfigExt => Ok(MeshrsOutcome::ConfigExt),
    }
}

pub fn from_meshrs_bytes(bytes: &[u8]) -> Result<MeshrsCommand, ControlError> {
    match decode_meshrs_to_radio(bytes).map_err(map_decode)? {
        MeshrsToRadio::Hello { version } => Ok(MeshrsCommand::Hello { version }),
        MeshrsToRadio::SetConfig(ext) => Ok(MeshrsCommand::SetConfigExt(ext)),
        MeshrsToRadio::GetConfig => Ok(MeshrsCommand::GetConfigExt),
    }
}

pub fn encode_meshrs_outcome<D: Device>(
    dev: &D,
    outcome: MeshrsOutcome,
    out: &mut [u8],
) -> Result<usize, mesh_data::EncodeError> {
    match outcome {
        MeshrsOutcome::Hello { version } => {
            encode_meshrs_from_radio(MeshrsFromRadio::Hello { version }, out)
        }
        MeshrsOutcome::ConfigExt | MeshrsOutcome::ConfigExtSet => {
            encode_meshrs_from_radio(MeshrsFromRadio::Config(dev.config().ext), out)
        }
    }
}

pub fn from_to_radio(msg: ToRadio<'_>) -> Result<Command<'_>, ControlError> {
    match msg {
        ToRadio::SetConfig(patch) => Ok(Command::SetConfig(patch)),
        ToRadio::GetConfig(kind) => Ok(Command::GetConfig(kind)),
        ToRadio::Packet(pkt) => Ok(Command::SendPacket(pkt)),
        ToRadio::SetOwner(owner) => Ok(Command::SetOwner(owner)),
        ToRadio::SetFixedPosition(pos) => Ok(Command::SetFixedPosition(pos)),
        ToRadio::RemoveFixedPosition => Ok(Command::RemoveFixedPosition),
        ToRadio::SetTime { unix_secs } => Ok(Command::SetTime(UnixMillis::from_secs(unix_secs))),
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
        Outcome::Queued
        | Outcome::Heartbeat
        | Outcome::Disconnect
        | Outcome::OwnerSet
        | Outcome::PositionSet
        | Outcome::TimeSet => Ok(0),
        Outcome::Reboot => encode_from_radio(FromRadio::Rebooted, out),
        Outcome::ConfigNonce(id) => encode_from_radio(FromRadio::ConfigComplete(id), out),
    }
}

pub fn encode_want_config_frames<D: Device>(
    dev: &D,
    out: &mut [u8],
) -> Result<[usize; WANT_CONFIG_FRAMES], mesh_data::EncodeError> {
    let node = dev.node_num();
    let msgs = [
        FromRadio::MyInfo { node_num: node },
        FromRadio::Metadata,
        FromRadio::NodeInfo {
            node_num: node,
            owner: dev.config().owner,
        },
        FromRadio::Config(dev.config()),
        FromRadio::ChannelPrimary,
    ];
    let mut pos = 0usize;
    let mut lens = [0usize; WANT_CONFIG_FRAMES];
    for (i, msg) in msgs.into_iter().enumerate() {
        let id = u32::try_from(i.saturating_add(1)).unwrap_or(1);
        let n = encode_from_radio_id(id, msg, out.get_mut(pos..).unwrap_or(&mut []))?;
        if let Some(slot) = lens.get_mut(i) {
            *slot = n;
        }
        pos = pos.saturating_add(n);
    }
    Ok(lens)
}

pub fn encode_want_config_complete(
    id: u32,
    nonce: u32,
    out: &mut [u8],
) -> Result<usize, mesh_data::EncodeError> {
    encode_from_radio_id(id, FromRadio::ConfigComplete(nonce), out)
}

pub const LOG_RECORD_MAX: usize = 256;

pub fn next_log_line(bytes: &[u8], from: usize) -> Option<(usize, &[u8])> {
    let rest = bytes.get(from..)?;
    if rest.is_empty() {
        return None;
    }
    match rest.iter().position(|&b| b == b'\n') {
        Some(i) => Some((
            from.saturating_add(i).saturating_add(1),
            rest.get(..i).unwrap_or(&[]),
        )),
        None => Some((from.saturating_add(rest.len()), rest)),
    }
}

pub fn encode_log_record_line(
    id: u32,
    line: &[u8],
    out: &mut [u8],
) -> Result<usize, mesh_data::EncodeError> {
    if line.is_empty() || core::str::from_utf8(line).is_err() {
        return Ok(0);
    }
    let n = core::cmp::min(line.len(), LOG_RECORD_MAX);
    let line = line.get(..n).unwrap_or(&[]);
    encode_from_radio_id(id, FromRadio::LogRecord(line), out)
}

pub fn format_time_status<D: Device>(dev: &D, out: &mut [u8]) -> usize {
    match dev.now_unix() {
        Some((unix, TimeQuality::Ntp { stratum })) => {
            let mut pos = 0usize;
            pos = copy_at(out, pos, b"sntp stratum=");
            pos = write_u32_at(out, pos, u32::from(stratum));
            pos = copy_at(out, pos, b" sntp age_ms=");
            let age = dev
                .last_sync_age_ms()
                .and_then(|a| u32::try_from(a).ok())
                .unwrap_or(u32::MAX);
            pos = write_u32_at(out, pos, age);
            pos = copy_at(out, pos, b" unix_s=");
            pos = write_u32_at(out, pos, unix_secs(unix));
            pos
        }
        Some((unix, _)) => {
            let mut pos = 0usize;
            pos = copy_at(out, pos, b"unix_s=");
            pos = write_u32_at(out, pos, unix_secs(unix));
            pos
        }
        None => copy_at(out, 0, b"sntp none"),
    }
}

fn unix_secs(unix: UnixMillis) -> u32 {
    u32::try_from(unix.as_millis() / 1_000).unwrap_or(u32::MAX)
}

fn copy_at(buf: &mut [u8], pos: usize, bytes: &[u8]) -> usize {
    let Some(dst) = buf.get_mut(pos..) else {
        return pos;
    };
    let n = core::cmp::min(dst.len(), bytes.len());
    if let (Some(d), Some(s)) = (dst.get_mut(..n), bytes.get(..n)) {
        d.copy_from_slice(s);
        return pos.saturating_add(n);
    }
    pos
}

fn write_u32_at(buf: &mut [u8], pos: usize, mut n: u32) -> usize {
    let mut digits = [0u8; 10];
    let mut i = 0usize;
    if n == 0 {
        if let Some(slot) = digits.get_mut(0) {
            *slot = b'0';
            i = 1;
        }
    } else {
        while n > 0 && i < digits.len() {
            if let Some(slot) = digits.get_mut(i) {
                *slot = b'0' + (n % 10) as u8;
                i = i.saturating_add(1);
            }
            n /= 10;
        }
    }
    let mut out = pos;
    while i > 0 {
        i = i.saturating_sub(1);
        if let Some(&d) = digits.get(i) {
            out = copy_at(buf, out, &[d]);
        }
    }
    out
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
        ConfigExt, ConfigStore, DecodedFromRadio, FirehoseMode, FrameDecoder, FrameKind, FromRadio,
        LoRaConfig, LoRaPatch, MESHRS_VERSION, MeshrsToRadio, ModemPreset, RamConfigStore,
        RegionCode, WANT_CONFIG_FRAMES, decode_from_radio, encode_frame, encode_from_radio_id,
        encode_meshrs_to_radio, encode_to_radio_get_config, encode_to_radio_heartbeat,
        encode_to_radio_packet, encode_to_radio_reboot, encode_to_radio_set_config,
        encode_to_radio_set_fixed_position, encode_to_radio_set_owner, encode_to_radio_set_time,
        encode_to_radio_want_config,
    };
    use mesh_node::{CoarseTime, TimeQuality, TimeSource, UnixMillis};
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
        time: ClientTime,
        clock: Option<(UnixMillis, TimeQuality)>,
        age_ms: Option<u64>,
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
                time: ClientTime::MISSING,
                clock: None,
                age_ms: None,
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
        fn queue_packet(&mut self, pkt: ClientPacket<'_>) -> Result<(), ControlError> {
            if self.fail_long {
                return Err(ControlError::PayloadTooLong);
            }
            if self.busy {
                return Err(ControlError::Busy);
            }
            self.queued.push(pkt.data.payload.to_vec());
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
        fn client_time(&self) -> ClientTime {
            self.time
        }
        fn set_client_time(&mut self, time: ClientTime) -> Result<(), ControlError> {
            self.time = time;
            Ok(())
        }
        fn now_unix(&self) -> Option<(UnixMillis, TimeQuality)> {
            self.clock.or_else(|| self.time.now_unix())
        }
        fn last_sync_age_ms(&self) -> Option<u64> {
            self.age_ms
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
                hop_limit: mesh_data::HOP_LIMIT_DEFAULT,
            },
            ..DeviceConfig::FACTORY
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
            Command::SetConfig(armed().into()),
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
        let payload = phone_cmd(|b| {
            encode_to_radio_packet(
                ClientPacket {
                    to: u32::MAX,
                    channel: 0,
                    id: 0,
                    hop_limit: 3,
                    want_ack: false,
                    data: mesh_data::Data {
                        portnum: mesh_data::PortNum::TEXT_MESSAGE_APP,
                        payload: b"ping",
                        ..mesh_data::Data::default()
                    },
                },
                b,
            )
        });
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
        let pkt = ClientPacket {
            to: u32::MAX,
            channel: 0,
            id: 0,
            hop_limit: 3,
            want_ack: false,
            data: mesh_data::Data {
                portnum: mesh_data::PortNum::TEXT_MESSAGE_APP,
                payload: b"x",
                ..mesh_data::Data::default()
            },
        };
        assert_eq!(
            handle(&mut fake, Command::SendPacket(pkt)),
            Err(ControlError::PayloadTooLong)
        );
        fake.fail_long = false;
        fake.busy = true;
        assert_eq!(
            handle(&mut fake, Command::SendPacket(pkt)),
            Err(ControlError::Busy)
        );
        assert_eq!(
            handle(
                &mut fake,
                Command::SendPacket(ClientPacket { channel: 1, ..pkt })
            ),
            Err(ControlError::Invalid)
        );
    }

    #[test]
    fn want_config_dump_echoes_nonce_and_cli_fields() {
        let fake = Fake {
            node: 0xC0D0_F6BA,
            ..Fake::default()
        };
        let nonce = 0xDEAD_BEEF;
        let mut packed = [0u8; 512];
        let lens = encode_want_config_frames(&fake, &mut packed).unwrap();
        assert_eq!(lens.len(), WANT_CONFIG_FRAMES);
        let mut off = 0usize;
        let mut last_id = 0u32;
        let mut saw_my = false;
        let mut saw_node = false;
        let mut saw_meta = false;
        let mut saw_channel = false;
        let mut saw_lora = false;
        for n in lens {
            let bytes = packed.get(off..off.saturating_add(n)).expect("frame slice");
            let decoded = decode_from_radio(bytes).expect("decode FromRadio");
            let radio_id = match decoded {
                DecodedFromRadio::MyInfo { radio_id, node_num } => {
                    saw_my = node_num == fake.node;
                    radio_id
                }
                DecodedFromRadio::NodeInfo { radio_id, node_num } => {
                    saw_node = node_num == fake.node;
                    radio_id
                }
                DecodedFromRadio::Metadata { radio_id } => {
                    saw_meta = true;
                    radio_id
                }
                DecodedFromRadio::Config { radio_id, cfg } => {
                    saw_lora = !cfg.lora.tx_enabled;
                    radio_id
                }
                DecodedFromRadio::Channel { radio_id } => {
                    saw_channel = true;
                    radio_id
                }
                DecodedFromRadio::LogRecord { radio_id }
                | DecodedFromRadio::ConfigComplete { radio_id, .. }
                | DecodedFromRadio::Other { radio_id } => radio_id,
            };
            assert!(radio_id > last_id);
            last_id = radio_id;
            off = off.saturating_add(n);
        }
        let mut complete = [0u8; 32];
        let n =
            encode_want_config_complete(last_id.saturating_add(1), nonce, &mut complete).unwrap();
        assert_eq!(
            decode_from_radio(complete.get(..n).unwrap()).unwrap(),
            DecodedFromRadio::ConfigComplete {
                radio_id: last_id.saturating_add(1),
                nonce
            }
        );
        assert!(saw_my && saw_node && saw_meta && saw_channel && saw_lora);
        assert_ne!(nonce, 1);
    }

    #[test]
    fn next_log_line_table() {
        struct Case {
            name: &'static str,
            bytes: &'static [u8],
            from: usize,
            want: Option<(usize, &'static [u8])>,
        }
        let cases = [
            Case {
                name: "empty",
                bytes: b"",
                from: 0,
                want: None,
            },
            Case {
                name: "one_nl",
                bytes: b"t=1 hi\n",
                from: 0,
                want: Some((7, b"t=1 hi")),
            },
            Case {
                name: "second",
                bytes: b"a\nb\n",
                from: 2,
                want: Some((4, b"b")),
            },
            Case {
                name: "no_nl",
                bytes: b"abc",
                from: 0,
                want: Some((3, b"abc")),
            },
            Case {
                name: "past_end",
                bytes: b"x\n",
                from: 2,
                want: None,
            },
        ];
        for case in cases {
            assert_eq!(
                next_log_line(case.bytes, case.from),
                case.want,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn format_time_status_table() {
        struct Case {
            name: &'static str,
            clock: Option<(UnixMillis, TimeQuality)>,
            age_ms: Option<u64>,
            want: &'static [u8],
        }
        let unix = UnixMillis::from_secs(1_700_000_000);
        let cases = [
            Case {
                name: "none",
                clock: None,
                age_ms: None,
                want: b"sntp none",
            },
            Case {
                name: "ntp",
                clock: Some((unix, TimeQuality::Ntp { stratum: 2 })),
                age_ms: Some(45),
                want: b"sntp stratum=2 sntp age_ms=45 unix_s=1700000000",
            },
            Case {
                name: "client_set",
                clock: Some((unix, TimeQuality::ClientSet)),
                age_ms: None,
                want: b"unix_s=1700000000",
            },
        ];
        for case in cases {
            let fake = Fake {
                clock: case.clock,
                age_ms: case.age_ms,
                ..Fake::default()
            };
            let mut buf = [0u8; 96];
            let n = format_time_status(&fake, &mut buf);
            assert_eq!(buf.get(..n), Some(case.want), "{}", case.name);
        }
    }

    #[test]
    fn want_config_log_records_before_complete() {
        let fake = Fake {
            logs: b"t=1 sntp stratum=3\nt=2 sntp age_ms=0\n".to_vec(),
            clock: Some((
                UnixMillis::from_secs(1_700_000_000),
                TimeQuality::Ntp { stratum: 3 },
            )),
            age_ms: Some(0),
            node: 7,
            ..Fake::default()
        };
        let nonce = 9;
        let mut packed = [0u8; 512];
        let lens = encode_want_config_frames(&fake, &mut packed).unwrap();
        let mut frames = Vec::new();
        let mut off = 0usize;
        for n in lens {
            frames.push(packed.get(off..off.saturating_add(n)).unwrap().to_vec());
            off = off.saturating_add(n);
        }
        let mut status = [0u8; 96];
        let sn = format_time_status(&fake, &mut status);
        let mut rec = [0u8; 128];
        let rn = encode_log_record_line(6, status.get(..sn).unwrap(), &mut rec).unwrap();
        frames.push(rec.get(..rn).unwrap().to_vec());
        let mut snap_off = 0usize;
        let mut id = 7u32;
        while let Some((next, line)) = next_log_line(&fake.logs, snap_off) {
            snap_off = next;
            let n = encode_log_record_line(id, line, &mut rec).unwrap();
            if n > 0 {
                frames.push(rec.get(..n).unwrap().to_vec());
                id = id.saturating_add(1);
            }
        }
        let n = encode_want_config_complete(id, nonce, &mut rec).unwrap();
        frames.push(rec.get(..n).unwrap().to_vec());

        let kinds: Vec<_> = frames
            .iter()
            .map(|f| decode_from_radio(f).unwrap())
            .collect();
        assert_eq!(
            kinds.last(),
            Some(&DecodedFromRadio::ConfigComplete {
                radio_id: id,
                nonce
            })
        );
        let logs: Vec<_> = kinds
            .iter()
            .filter(|k| matches!(k, DecodedFromRadio::LogRecord { .. }))
            .collect();
        assert_eq!(logs.len(), 3);
        let mut live = [0u8; 128];
        let want_live = encode_from_radio_id(
            6,
            FromRadio::LogRecord(b"sntp stratum=3 sntp age_ms=0 unix_s=1700000000"),
            &mut live,
        )
        .unwrap();
        assert_eq!(
            frames.get(5).map(Vec::as_slice),
            Some(live.get(..want_live).unwrap())
        );
        let mut ring0 = [0u8; 128];
        let w0 = encode_from_radio_id(7, FromRadio::LogRecord(b"t=1 sntp stratum=3"), &mut ring0)
            .unwrap();
        assert_eq!(
            frames.get(6).map(Vec::as_slice),
            Some(ring0.get(..w0).unwrap())
        );
        let mut ring1 = [0u8; 128];
        let w1 = encode_from_radio_id(8, FromRadio::LogRecord(b"t=2 sntp age_ms=0"), &mut ring1)
            .unwrap();
        assert_eq!(
            frames.get(7).map(Vec::as_slice),
            Some(ring1.get(..w1).unwrap())
        );
        for (prev, next) in kinds.iter().zip(kinds.iter().skip(1)) {
            let a = radio_id(*prev);
            let b = radio_id(*next);
            assert!(b > a, "{prev:?} then {next:?}");
        }
    }

    fn radio_id(decoded: DecodedFromRadio) -> u32 {
        match decoded {
            DecodedFromRadio::MyInfo { radio_id, .. }
            | DecodedFromRadio::NodeInfo { radio_id, .. }
            | DecodedFromRadio::Metadata { radio_id }
            | DecodedFromRadio::Config { radio_id, .. }
            | DecodedFromRadio::Channel { radio_id }
            | DecodedFromRadio::LogRecord { radio_id }
            | DecodedFromRadio::ConfigComplete { radio_id, .. }
            | DecodedFromRadio::Other { radio_id } => radio_id,
        }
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
        assert_eq!(body.kind, FrameKind::PhoneApi);
        assert_eq!(
            drive_phone(&mut phone, body.payload),
            Ok(Outcome::ConfigSet)
        );
        assert!(phone.config().lora.tx_enabled);
    }

    #[test]
    fn meshrs_hello_and_config_ext_persist() {
        let mut fake = Fake::default();
        let mut buf = [0u8; 32];
        let n = encode_meshrs_to_radio(MeshrsToRadio::Hello { version: 1 }, &mut buf).unwrap();
        let cmd = from_meshrs_bytes(buf.get(..n).unwrap()).unwrap();
        assert_eq!(
            handle_meshrs(&mut fake, cmd),
            Ok(MeshrsOutcome::Hello {
                version: MESHRS_VERSION
            })
        );
        let ext = ConfigExt {
            firehose_mode: FirehoseMode::ALL,
        };
        assert_eq!(
            handle_meshrs(&mut fake, MeshrsCommand::SetConfigExt(ext)),
            Ok(MeshrsOutcome::ConfigExtSet)
        );
        assert_eq!(fake.config().ext, ext);
        assert!(!fake.config().lora.tx_enabled);
        fake.set_config(armed()).unwrap();
        assert_eq!(
            handle_meshrs(&mut fake, MeshrsCommand::SetConfigExt(ext)),
            Ok(MeshrsOutcome::ConfigExtSet)
        );
        assert!(fake.config().lora.tx_enabled);
        assert_eq!(fake.config().ext.firehose_mode, FirehoseMode::ALL);
        let store = fake.store;
        let rebooted = Fake {
            store,
            ..Fake::default()
        };
        assert_eq!(rebooted.config().ext.firehose_mode, FirehoseMode::ALL);
        assert!(rebooted.config().lora.tx_enabled);
        assert_eq!(
            handle_meshrs(&mut Fake::default(), MeshrsCommand::Hello { version: 0 }),
            Err(ControlError::Invalid)
        );
    }

    #[test]
    fn set_owner_persists_and_stock_config_keeps_it() {
        let mut fake = Fake::default();
        let owner = Owner::from_bytes(b"ab", b"Ada", &[0x42; 32]).unwrap();
        let payload = phone_cmd(|b| encode_to_radio_set_owner(owner, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::OwnerSet));
        assert_eq!(fake.config().owner, owner);
        handle(&mut fake, Command::SetConfig(armed().into())).unwrap();
        assert_eq!(fake.config().owner, owner);
        let store = fake.store;
        let rebooted = Fake {
            store,
            ..Fake::default()
        };
        assert_eq!(rebooted.config().owner, owner);
    }

    #[test]
    fn set_fixed_position_persists_and_stock_config_keeps_it() {
        let mut fake = Fake::default();
        let pos = mesh_data::SavedPosition {
            latitude_i: 375_118_047,
            longitude_i: -1_220_800_000,
            altitude: Some(12),
            precision_bits: 13,
            location_source: mesh_data::LocSource::MANUAL,
        };
        let payload = phone_cmd(|b| encode_to_radio_set_fixed_position(pos, b));
        assert_eq!(drive_phone(&mut fake, &payload), Ok(Outcome::PositionSet));
        assert_eq!(fake.config().position, Some(pos));
        handle(&mut fake, Command::SetConfig(armed().into())).unwrap();
        assert_eq!(fake.config().position, Some(pos));
        let store = fake.store;
        let rebooted = Fake {
            store,
            ..Fake::default()
        };
        assert_eq!(rebooted.config().position, Some(pos));
        assert_eq!(
            handle(&mut fake, Command::RemoveFixedPosition),
            Ok(Outcome::PositionSet)
        );
        assert_eq!(fake.config().position, None);
    }

    #[test]
    fn client_set_time_via_control_api() {
        struct Case {
            name: &'static str,
            unix_secs: u32,
        }
        let cases = [
            Case {
                name: "epoch",
                unix_secs: 0,
            },
            Case {
                name: "phone_unix",
                unix_secs: 1_700_000_000,
            },
            Case {
                name: "overwrite",
                unix_secs: 1_800_000_000,
            },
        ];
        let mut fake = Fake::default();
        assert_eq!(
            (
                fake.client_time().now_unix(),
                fake.client_time().require_precise(),
            ),
            (None, Err(CoarseTime::Missing))
        );
        for case in cases {
            let unix = UnixMillis::from_secs(case.unix_secs);
            let payload = phone_cmd(|b| encode_to_radio_set_time(case.unix_secs, b));
            assert_eq!(
                (
                    drive_phone(&mut fake, &payload),
                    fake.client_time(),
                    fake.client_time().now_unix(),
                    fake.client_time().require_precise(),
                ),
                (
                    Ok(Outcome::TimeSet),
                    ClientTime::from_unix(unix),
                    Some((unix, TimeQuality::ClientSet)),
                    Err(CoarseTime::Quality(TimeQuality::ClientSet)),
                ),
                "{}",
                case.name
            );
        }
        handle(&mut fake, Command::SetConfig(armed().into())).unwrap();
        let unix = UnixMillis::from_secs(1_800_000_000);
        assert_eq!(
            (
                fake.client_time().now_unix(),
                fake.client_time().require_precise(),
            ),
            (
                Some((unix, TimeQuality::ClientSet)),
                Err(CoarseTime::Quality(TimeQuality::ClientSet)),
            )
        );
        let store = fake.store;
        let rebooted = Fake {
            store,
            ..Fake::default()
        };
        assert_eq!(rebooted.client_time(), ClientTime::MISSING);
        assert_eq!(
            handle(
                &mut fake,
                Command::SetTime(UnixMillis::from_secs(1_234_567_890))
            ),
            Ok(Outcome::TimeSet)
        );
        assert_eq!(
            fake.client_time().now_unix(),
            Some((UnixMillis::from_secs(1_234_567_890), TimeQuality::ClientSet))
        );
    }

    #[test]
    fn stock_set_config_does_not_own_config_ext() {
        let mut fake = Fake::default();
        let ext = ConfigExt {
            firehose_mode: FirehoseMode::ALL,
        };
        handle_meshrs(&mut fake, MeshrsCommand::SetConfigExt(ext)).unwrap();
        handle(&mut fake, Command::SetConfig(armed().into())).unwrap();
        assert_eq!(fake.config().ext.firehose_mode, FirehoseMode::ALL);
        assert!(fake.config().lora.tx_enabled);
    }

    #[test]
    fn partial_lora_patch_preserves_region_and_preset() {
        let mut fake = Fake::default();
        handle(
            &mut fake,
            Command::SetConfig(
                DeviceConfig {
                    lora: LoRaConfig {
                        tx_enabled: false,
                        region: RegionCode::EU_868,
                        modem_preset: ModemPreset::SHORT_FAST,
                        hop_limit: 5,
                    },
                    ..DeviceConfig::FACTORY
                }
                .into(),
            ),
        )
        .unwrap();
        handle(
            &mut fake,
            Command::SetConfig(LoRaPatch {
                tx_enabled: Some(true),
                region: None,
                modem_preset: None,
                hop_limit: None,
            }),
        )
        .unwrap();
        let cfg = fake.config();
        assert!(cfg.lora.tx_enabled);
        assert_eq!(cfg.lora.region, RegionCode::EU_868);
        assert_eq!(cfg.lora.modem_preset, ModemPreset::SHORT_FAST);
        assert_eq!(cfg.lora.hop_limit, 5);
    }
}
