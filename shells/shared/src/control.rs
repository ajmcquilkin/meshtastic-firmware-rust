// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{DecodeError, FromRadio, ToRadio, encode_from_radio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    Invalid,
    PayloadTooLong,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    SetLoraTxArmed(bool),
    SendText(&'a [u8]),
    Reboot,
    GetStatus,
    GetLogs,
    GetLoraConfig,
    WantConfig(u32),
    Heartbeat,
    Disconnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Armed,
    Inhibit,
    Queued,
    Reboot,
    Status,
    Logs,
    LoraConfig,
    ConfigNonce(u32),
    Heartbeat,
    Disconnect,
}

pub trait Device {
    fn set_lora_tx_armed(&mut self, armed: bool);
    fn lora_tx_armed(&self) -> bool;
    fn lora_rssi_dbm(&self) -> i16;
    fn lora_snr_quarter(&self) -> i8;
    fn queue_text(&mut self, text: &[u8]) -> Result<(), ControlError>;
    fn snapshot_logs(&self, out: &mut [u8]) -> usize;
    fn node_num(&self) -> u32;
    fn ipv4(&self) -> Option<[u8; 4]>;
}

pub fn handle<D: Device>(dev: &mut D, cmd: Command<'_>) -> Result<Outcome, ControlError> {
    match cmd {
        Command::SetLoraTxArmed(true) => {
            dev.set_lora_tx_armed(true);
            Ok(Outcome::Armed)
        }
        Command::SetLoraTxArmed(false) => {
            dev.set_lora_tx_armed(false);
            Ok(Outcome::Inhibit)
        }
        Command::SendText(text) => {
            if text.is_empty() {
                return Err(ControlError::Invalid);
            }
            dev.queue_text(text)?;
            Ok(Outcome::Queued)
        }
        Command::Reboot => Ok(Outcome::Reboot),
        Command::GetStatus => Ok(Outcome::Status),
        Command::GetLogs => Ok(Outcome::Logs),
        Command::GetLoraConfig => Ok(Outcome::LoraConfig),
        Command::WantConfig(id) => Ok(Outcome::ConfigNonce(id)),
        Command::Heartbeat => Ok(Outcome::Heartbeat),
        Command::Disconnect => Ok(Outcome::Disconnect),
    }
}

pub fn from_to_radio(msg: ToRadio<'_>) -> Result<Command<'_>, ControlError> {
    match msg {
        ToRadio::SetLoraTx(armed) => Ok(Command::SetLoraTxArmed(armed)),
        ToRadio::SendText(text) => Ok(Command::SendText(text)),
        ToRadio::Reboot { seconds } if seconds >= 0 => Ok(Command::Reboot),
        ToRadio::Reboot { .. } => Err(ControlError::Invalid),
        ToRadio::GetLoraConfig => Ok(Command::GetLoraConfig),
        ToRadio::WantConfig(id) => Ok(Command::WantConfig(id)),
        ToRadio::Heartbeat { .. } => Ok(Command::Heartbeat),
        ToRadio::Disconnect => Ok(Command::Disconnect),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpKind<'a> {
    Command(Command<'a>),
    Ota,
    NotFound,
}

pub fn parse_http(head: &[u8]) -> Result<HttpKind<'_>, ControlError> {
    if starts_with(head, b"GET /logs") {
        return Ok(HttpKind::Command(Command::GetLogs));
    }
    if starts_with(head, b"POST /lora/tx") {
        let body = trim_body(body_after(head).unwrap_or(&[]));
        return match body {
            b"arm" | b"on" => Ok(HttpKind::Command(Command::SetLoraTxArmed(true))),
            b"inhibit" | b"off" => Ok(HttpKind::Command(Command::SetLoraTxArmed(false))),
            _ => Err(ControlError::Invalid),
        };
    }
    if starts_with(head, b"POST /send") {
        let text = trim_body(body_after(head).unwrap_or(&[]));
        if text.is_empty() {
            return Err(ControlError::Invalid);
        }
        return Ok(HttpKind::Command(Command::SendText(text)));
    }
    if starts_with(head, b"POST /reboot") {
        return Ok(HttpKind::Command(Command::Reboot));
    }
    if starts_with(head, b"POST /ota") {
        return Ok(HttpKind::Ota);
    }
    if starts_with(head, b"GET / ")
        || starts_with(head, b"GET /HTTP")
        || starts_with(head, b"GET /\r")
    {
        return Ok(HttpKind::Command(Command::GetStatus));
    }
    Ok(HttpKind::NotFound)
}

pub fn http_result(outcome: Outcome) -> (&'static [u8], &'static [u8], &'static [u8]) {
    match outcome {
        Outcome::Armed => (b"200 OK", b"text/plain", b"armed\n"),
        Outcome::Inhibit => (b"200 OK", b"text/plain", b"inhibit\n"),
        Outcome::Queued => (b"202 Accepted", b"text/plain", b"queued\n"),
        Outcome::Reboot => (b"200 OK", b"text/plain", b"reboot\n"),
        Outcome::Heartbeat
        | Outcome::Disconnect
        | Outcome::ConfigNonce(_)
        | Outcome::LoraConfig => (b"200 OK", b"text/plain", b"ok\n"),
        Outcome::Status | Outcome::Logs => (b"200 OK", b"text/plain", b""),
    }
}

pub fn http_error(err: ControlError) -> (&'static [u8], &'static [u8], &'static [u8]) {
    match err {
        ControlError::Invalid => (b"400 Bad Request", b"text/plain", b"invalid\n"),
        ControlError::PayloadTooLong => (b"400 Bad Request", b"text/plain", b"too long\n"),
        ControlError::Busy => (b"503 Service Unavailable", b"text/plain", b"busy\n"),
    }
}

pub fn format_status<D: Device>(dev: &D, out: &mut [u8]) -> usize {
    let mut pos = 0;
    pos = copy(out, pos, b"mesh-rak4631\n");
    if let Some(oct) = dev.ipv4() {
        pos = copy(out, pos, b"ip=");
        pos = write_ip(out, pos, oct);
        pos = copy(out, pos, b"\n");
    } else {
        pos = copy(out, pos, b"ip=none\n");
    }
    pos = copy(
        out,
        pos,
        b"mesh=224.0.0.69:4403\nlora=sx1262 906.875 LongFast\nlora_tx=",
    );
    if dev.lora_tx_armed() {
        pos = copy(out, pos, b"armed\n");
    } else {
        pos = copy(out, pos, b"inhibit\n");
    }
    pos = copy(out, pos, b"lora_rssi=");
    pos = write_i16(out, pos, dev.lora_rssi_dbm());
    pos = copy(out, pos, b"\nlora_snr_q=");
    pos = write_i16(out, pos, i16::from(dev.lora_snr_quarter()));
    copy(
        out,
        pos,
        b"\nlogs=tcp/4404\nota=POST /ota MOTA\nsend=POST /send\nlora_arm=control\nusb=cdc MOTA|0x94 0xC3\nphoneapi=tcp/4404\n",
    )
}

pub fn encode_phone_outcome<D: Device>(
    dev: &D,
    outcome: Outcome,
    logs: &[u8],
    out: &mut [u8],
) -> Result<usize, mesh_data::EncodeError> {
    match outcome {
        Outcome::Armed | Outcome::Inhibit | Outcome::LoraConfig => encode_from_radio(
            FromRadio::LoraTx {
                armed: dev.lora_tx_armed(),
            },
            out,
        ),
        Outcome::Queued | Outcome::Heartbeat => Ok(0),
        Outcome::Reboot => encode_from_radio(FromRadio::Rebooted, out),
        Outcome::Status => encode_from_radio(
            FromRadio::MyInfo {
                node_num: dev.node_num(),
            },
            out,
        ),
        Outcome::Logs => encode_from_radio(FromRadio::LogRecord(logs), out),
        Outcome::ConfigNonce(id) => encode_from_radio(FromRadio::ConfigComplete(id), out),
        Outcome::Disconnect => Ok(0),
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
        FromRadio::LoraTx {
            armed: dev.lora_tx_armed(),
        },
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

fn starts_with(hay: &[u8], needle: &[u8]) -> bool {
    hay.get(..needle.len()) == Some(needle)
}

pub fn body_after(head: &[u8]) -> Option<&[u8]> {
    const SEP: &[u8] = b"\r\n\r\n";
    let mut i: usize = 0;
    while i.saturating_add(SEP.len()) <= head.len() {
        if head.get(i..i.saturating_add(4)) == Some(SEP) {
            return head.get(i.saturating_add(4)..);
        }
        i = i.saturating_add(1);
    }
    None
}

pub fn trim_body(s: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = s.len();
    while start < end && s.get(start).copied().unwrap_or(0) <= b' ' {
        start = start.saturating_add(1);
    }
    while end > start && s.get(end.saturating_sub(1)).copied().unwrap_or(0) <= b' ' {
        end = end.saturating_sub(1);
    }
    s.get(start..end).unwrap_or(&[])
}

fn copy(buf: &mut [u8], pos: usize, bytes: &[u8]) -> usize {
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

fn write_num(buf: &mut [u8], pos: usize, mut n: u32) -> usize {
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
            out = copy(buf, out, &[d]);
        }
    }
    out
}

fn write_i16(buf: &mut [u8], pos: usize, n: i16) -> usize {
    if n < 0 {
        let pos = copy(buf, pos, b"-");
        write_num(buf, pos, u32::from(n.unsigned_abs()))
    } else {
        write_num(buf, pos, u32::from(n as u16))
    }
}

fn write_ip(buf: &mut [u8], pos: usize, oct: [u8; 4]) -> usize {
    let mut out = pos;
    for i in 0..4 {
        if i > 0 {
            out = copy(buf, out, b".");
        }
        let v = oct.get(i).copied().unwrap_or(0);
        out = write_num(buf, out, u32::from(v));
    }
    out
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::contract::{assert_control_boot_tx_inhibited, assert_control_handle};
    use mesh_data::{
        FrameDecoder, encode_frame, encode_to_radio_get_lora_config, encode_to_radio_heartbeat,
        encode_to_radio_reboot, encode_to_radio_set_lora_tx, encode_to_radio_text,
        encode_to_radio_want_config,
    };
    use std::vec::Vec;

    #[derive(Default)]
    struct Fake {
        armed: bool,
        rssi: i16,
        snr_q: i8,
        queued: Vec<Vec<u8>>,
        logs: Vec<u8>,
        node: u32,
        ip: Option<[u8; 4]>,
        busy: bool,
        fail_long: bool,
    }

    impl Device for Fake {
        fn set_lora_tx_armed(&mut self, armed: bool) {
            self.armed = armed;
        }
        fn lora_tx_armed(&self) -> bool {
            self.armed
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

    fn drive_http(dev: &mut Fake, req: &[u8]) -> Result<Outcome, ControlError> {
        match parse_http(req)? {
            HttpKind::Command(cmd) => handle(dev, cmd),
            HttpKind::Ota | HttpKind::NotFound => Err(ControlError::Invalid),
        }
    }

    fn drive_phone(dev: &mut Fake, payload: &[u8]) -> Result<Outcome, ControlError> {
        let cmd = to_command_bytes(payload)?;
        handle(dev, cmd)
    }

    #[test]
    fn boot_tx_is_inhibited() {
        let fake = Fake::default();
        assert_control_boot_tx_inhibited(&fake).unwrap();
        assert!(!fake.lora_tx_armed());
        let mut status = [0u8; 384];
        let n = format_status(&fake, &mut status);
        let body = status.get(..n).unwrap();
        assert!(
            body.windows(b"lora_tx=inhibit".len())
                .any(|w| w == b"lora_tx=inhibit")
        );
    }

    #[test]
    fn http_and_phoneapi_arm_inhibit_match() {
        let mut http = Fake::default();
        let mut phone = Fake::default();
        let req = b"POST /lora/tx HTTP/1.0\r\n\r\narm";
        assert_eq!(drive_http(&mut http, req), Ok(Outcome::Armed));
        assert_control_handle(
            &mut Fake::default(),
            Command::SetLoraTxArmed(true),
            Ok(Outcome::Armed),
        )
        .unwrap();
        let payload = phone_cmd(|b| encode_to_radio_set_lora_tx(true, b));
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::Armed));
        assert_eq!(http.armed, phone.armed);
        assert!(http.armed);

        let req = b"POST /lora/tx HTTP/1.0\r\n\r\ninhibit";
        assert_eq!(drive_http(&mut http, req), Ok(Outcome::Inhibit));
        let payload = phone_cmd(|b| encode_to_radio_set_lora_tx(false, b));
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::Inhibit));
        assert!(!http.armed);
        assert!(!phone.armed);
    }

    #[test]
    fn http_and_phoneapi_send_reboot_status_logs() {
        let mut http = Fake {
            logs: b"hello-log".to_vec(),
            node: 42,
            ip: Some([192, 168, 2, 5]),
            ..Fake::default()
        };
        let mut phone = Fake {
            logs: b"hello-log".to_vec(),
            node: 42,
            ip: Some([192, 168, 2, 5]),
            ..Fake::default()
        };

        let send = b"POST /send HTTP/1.0\r\n\r\nping";
        assert_eq!(drive_http(&mut http, send), Ok(Outcome::Queued));
        let payload = phone_cmd(|b| encode_to_radio_text(b"ping", b));
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::Queued));
        assert_eq!(http.queued, phone.queued);

        assert_eq!(
            drive_http(&mut http, b"POST /reboot HTTP/1.0\r\n\r\n"),
            Ok(Outcome::Reboot)
        );
        let payload = phone_cmd(|b| encode_to_radio_reboot(1, b));
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::Reboot));

        assert_eq!(
            drive_http(&mut http, b"GET / HTTP/1.0\r\n\r\n"),
            Ok(Outcome::Status)
        );
        assert_eq!(
            drive_http(&mut http, b"GET /logs HTTP/1.0\r\n\r\n"),
            Ok(Outcome::Logs)
        );
        let payload = phone_cmd(|b| encode_to_radio_want_config(3, b));
        assert_eq!(
            drive_phone(&mut phone, &payload),
            Ok(Outcome::ConfigNonce(3))
        );
        let payload = phone_cmd(encode_to_radio_get_lora_config);
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::LoraConfig));
        let payload = phone_cmd(|b| encode_to_radio_heartbeat(1, b));
        assert_eq!(drive_phone(&mut phone, &payload), Ok(Outcome::Heartbeat));
    }

    #[test]
    fn invalid_input_is_rejected_on_both_adapters() {
        assert_eq!(
            parse_http(b"POST /lora/tx HTTP/1.0\r\n\r\nnope"),
            Err(ControlError::Invalid)
        );
        assert_eq!(
            parse_http(b"POST /send HTTP/1.0\r\n\r\n"),
            Err(ControlError::Invalid)
        );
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
        assert!(matches!(
            parse_http(b"GET /missing HTTP/1.0\r\n\r\n"),
            Ok(HttpKind::NotFound)
        ));
        assert!(matches!(
            parse_http(b"POST /ota HTTP/1.0\r\n\r\n"),
            Ok(HttpKind::Ota)
        ));
    }

    #[test]
    fn framed_phoneapi_matches_http_arm() {
        let mut http = Fake::default();
        let mut phone = Fake::default();
        assert_eq!(
            drive_http(&mut http, b"POST /lora/tx HTTP/1.0\r\n\r\narm"),
            Ok(Outcome::Armed)
        );
        let mut payload = [0u8; 64];
        let n = encode_to_radio_set_lora_tx(true, &mut payload).unwrap();
        let mut framed = [0u8; 80];
        let flen = encode_frame(payload.get(..n).unwrap(), &mut framed).unwrap();
        let mut dec = FrameDecoder::new();
        let mut got = None;
        for b in framed.get(..flen).unwrap() {
            got = dec.push(*b).unwrap();
        }
        let body = got.expect("frame");
        assert_eq!(drive_phone(&mut phone, body), Ok(Outcome::Armed));
        assert_eq!(http.armed, phone.armed);
    }

    #[test]
    fn http_error_bodies() {
        let (st, _, body) = http_error(ControlError::Invalid);
        assert_eq!(st, b"400 Bad Request");
        assert_eq!(body, b"invalid\n");
        let (st, _, body) = http_result(Outcome::Armed);
        assert_eq!(st, b"200 OK");
        assert_eq!(body, b"armed\n");
        let (st, _, queued) = http_result(Outcome::Queued);
        assert_eq!(st, b"202 Accepted");
        assert_eq!(queued, b"queued\n");
    }
}
