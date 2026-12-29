// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io::{self, Write};

use mesh_data::{Data, PortNum};
use mesh_node::{Delivery, Outgoing, PacketId, SendError};
use mesh_shell_shared::ClientInterface;
use mesh_wire::{Destination, Hops};
use tokio::io::{AsyncBufReadExt, BufReader, Stdin};

pub struct StdioClient {
    stdin: BufReader<Stdin>,
    line: String,
    payload: Vec<u8>,
    hop_limit: Hops,
    initial: Option<Vec<u8>>,
}

impl StdioClient {
    pub fn new(hop_limit: Hops, initial: Option<Vec<u8>>) -> Self {
        Self {
            stdin: BufReader::new(tokio::io::stdin()),
            line: String::new(),
            payload: Vec::new(),
            hop_limit,
            initial,
        }
    }
}

impl ClientInterface for StdioClient {
    async fn next_request(&mut self) -> Outgoing<'_> {
        loop {
            self.payload.clear();
            if let Some(init) = self.initial.take() {
                self.payload = init;
                break;
            }
            self.line.clear();
            match self.stdin.read_line(&mut self.line).await {
                Ok(0) => core::future::pending::<()>().await,
                Ok(_) => {
                    if let Some(text) = line_payload(&self.line) {
                        self.payload.extend_from_slice(text.as_bytes());
                        break;
                    }
                }
                Err(_) => core::future::pending::<()>().await,
            }
        }
        if self.payload.len() > mesh_data::MAX_PAYLOAD {
            self.payload.truncate(mesh_data::MAX_PAYLOAD);
        }
        Outgoing {
            dest: Destination::BROADCAST,
            hop_limit: self.hop_limit,
            want_ack: false,
            payload: &self.payload,
        }
    }

    fn on_request_result(&mut self, result: Result<PacketId, SendError>) {
        let mut out = String::new();
        match result {
            Ok(id) => {
                out.push_str("{\"event\":\"sent\",\"id\":");
                out.push_str(&id.get().to_string());
                out.push('}');
            }
            Err(err) => {
                out.push_str("{\"event\":\"send_error\",\"error\":\"");
                out.push_str(send_err_name(err));
                out.push_str("\"}");
            }
        }
        let mut stdout = io::stdout().lock();
        let _ = writeln!(stdout, "{out}");
        let _ = stdout.flush();
    }

    fn deliver(&mut self, delivery: Delivery<'_>) {
        let from = delivery.header.from.get();
        let hop_limit = delivery.header.hop_limit.as_u8();
        let hop_start = delivery.header.hop_start.as_u8();
        let text = Data::decode(delivery.plaintext)
            .ok()
            .filter(|d| d.portnum == PortNum::TEXT_MESSAGE_APP)
            .map(|d| String::from_utf8_lossy(d.payload).into_owned());
        let Some(text) = text else {
            return;
        };
        let mut out = String::from("{\"event\":\"rx\",\"from\":");
        out.push_str(&from.to_string());
        out.push_str(",\"hop_limit\":");
        out.push_str(&hop_limit.to_string());
        out.push_str(",\"hop_start\":");
        out.push_str(&hop_start.to_string());
        out.push_str(",\"text\":");
        push_json_string(&mut out, &text);
        out.push('}');
        let mut stdout = io::stdout().lock();
        let _ = writeln!(stdout, "{out}");
        let _ = stdout.flush();
    }
}

fn send_err_name(err: SendError) -> &'static str {
    match err {
        SendError::QueueFull => "QueueFull",
        SendError::PayloadTooLong => "PayloadTooLong",
        SendError::Dest => "Dest",
        SendError::Crypto => "Crypto",
    }
}

fn line_payload(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('{') {
        return json_string_field(t, "send");
    }
    Some(t)
}

fn json_string_field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut needle = String::from("\"");
    needle.push_str(key);
    needle.push('"');
    let rest = json.split(&needle).nth(1)?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':')?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut escape = false;
    for (i, b) in rest.as_bytes().iter().enumerate() {
        if escape {
            escape = false;
            continue;
        }
        if *b == b'\\' {
            escape = true;
            continue;
        }
        if *b == b'"' {
            return rest.get(..i);
        }
    }
    None
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let n = c as u32;
                out.push_str("\\u00");
                const HEX: &[u8; 16] = b"0123456789abcdef";
                if let (Some(&h), Some(&l)) =
                    (HEX.get((n >> 4) as usize), HEX.get((n & 0xf) as usize))
                {
                    out.push(char::from(h));
                    out.push(char::from(l));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_line_is_payload() {
        assert_eq!(line_payload("hello\n"), Some("hello"));
        assert_eq!(line_payload("  \n"), None);
    }

    #[test]
    fn json_send_field() {
        assert_eq!(
            line_payload("{\"send\":\"hello-chain\"}"),
            Some("hello-chain")
        );
    }
}
