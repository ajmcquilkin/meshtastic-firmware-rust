use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use mesh_node::NodeNum;
use mesh_router::Snr;
use mesh_wire::Hops;

pub const USAGE: &str = "\
mesh-host — localhost UDP virtual-radio Meshtastic node

Usage:
  mesh-host --node-num <n> [options]

Options:
  --node-num <u32>       Node number (required; not 0 or 4294967295)
  --bind <addr>          Bind address (default 127.0.0.1:0)
  --peer <addr>          Peer 127.0.0.1:port (repeatable). Optional ,snr_db
  --peer-file <path>     Wait for a file containing a --peer address
  --write-bind <path>    Write the bound address after bind
  --channel <name>       Channel name (default LongFast)
  --psk <base64>         Channel PSK (default AQ==)
  --snr <db>             Simulated SNR in dB for peers without an override (default 0)
  --hop-limit <0-7>      Hop limit for originated text (default 3)
  --send <text>          Queue one broadcast text message at startup
  --listen               Run until killed (always on)
  -h, --help             Show this help
";

#[derive(Clone, Debug)]
pub struct PeerSpec {
    pub addr: SocketAddr,
    pub snr: Snr,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub node_num: NodeNum,
    pub bind: SocketAddr,
    pub peers: Vec<PeerSpec>,
    pub peer_files: Vec<PathBuf>,
    pub write_bind: Option<PathBuf>,
    pub channel: String,
    pub psk: Vec<u8>,
    pub snr: Snr,
    pub hop_limit: Hops,
    pub send: Option<Vec<u8>>,
}

#[derive(Debug)]
pub enum ArgsError {
    Usage(&'static str),
    Msg(String),
}

impl core::fmt::Display for ArgsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Usage(s) => f.write_str(s),
            Self::Msg(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for ArgsError {}

pub fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "--help" || a == "-h")
}

pub fn parse(args: &[String]) -> Result<Config, ArgsError> {
    let mut snr = Snr::from_db(0);
    let mut first = args.iter();
    while let Some(arg) = first.next() {
        if arg == "--snr"
            && let Some(v) = first.next()
        {
            snr = Snr::from_db(parse_i8(v, "--snr")?);
        }
    }

    let mut node_num = None;
    let mut bind = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0));
    let mut peers = Vec::new();
    let mut peer_files = Vec::new();
    let mut write_bind = None;
    let mut channel = String::from("LongFast");
    let mut psk = decode_base64("AQ==")?;
    let mut hop_limit = Hops::DEFAULT;
    let mut send = None;

    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--node-num" => {
                let v = next_val(&mut args, "--node-num")?;
                let n = parse_u32(&v, "--node-num")?;
                node_num = Some(
                    NodeNum::new(n)
                        .ok_or(ArgsError::Usage("--node-num must not be 0 or 4294967295"))?,
                );
            }
            "--bind" => {
                let v = next_val(&mut args, "--bind")?;
                bind = parse_loopback(&v)?;
            }
            "--peer" => {
                let v = next_val(&mut args, "--peer")?;
                peers.push(parse_peer(&v, snr)?);
            }
            "--peer-file" => {
                let v = next_val(&mut args, "--peer-file")?;
                peer_files.push(PathBuf::from(v));
            }
            "--write-bind" => {
                let v = next_val(&mut args, "--write-bind")?;
                write_bind = Some(PathBuf::from(v));
            }
            "--channel" => {
                channel = next_val(&mut args, "--channel")?;
            }
            "--psk" => {
                let v = next_val(&mut args, "--psk")?;
                psk = decode_base64(&v)?;
            }
            "--snr" => {
                let _ = next_val(&mut args, "--snr")?;
            }
            "--hop-limit" => {
                let v = next_val(&mut args, "--hop-limit")?;
                let n = parse_u8(&v, "--hop-limit")?;
                hop_limit = Hops::new(n).ok_or(ArgsError::Usage("--hop-limit must be 0..=7"))?;
            }
            "--send" => {
                let v = next_val(&mut args, "--send")?;
                send = Some(v.into_bytes());
            }
            "--listen" => {}
            other => {
                return Err(ArgsError::Msg(format!("unknown argument: {other}")));
            }
        }
    }

    let node_num = node_num.ok_or(ArgsError::Usage("missing --node-num"))?;
    Ok(Config {
        node_num,
        bind,
        peers,
        peer_files,
        write_bind,
        channel,
        psk,
        snr,
        hop_limit,
        send,
    })
}

fn next_val<'a>(
    args: &mut impl Iterator<Item = &'a String>,
    flag: &'static str,
) -> Result<String, ArgsError> {
    args.next()
        .cloned()
        .ok_or(ArgsError::Msg(format!("missing value for {flag}")))
}

fn parse_u32(v: &str, flag: &'static str) -> Result<u32, ArgsError> {
    v.parse()
        .map_err(|_| ArgsError::Msg(format!("invalid {flag}: {v}")))
}

fn parse_u8(v: &str, flag: &'static str) -> Result<u8, ArgsError> {
    v.parse()
        .map_err(|_| ArgsError::Msg(format!("invalid {flag}: {v}")))
}

fn parse_i8(v: &str, flag: &'static str) -> Result<i8, ArgsError> {
    v.parse()
        .map_err(|_| ArgsError::Msg(format!("invalid {flag}: {v}")))
}

pub fn parse_loopback(v: &str) -> Result<SocketAddr, ArgsError> {
    let addr =
        SocketAddr::from_str(v).map_err(|_| ArgsError::Msg(format!("invalid address: {v}")))?;
    if !addr.ip().is_loopback() {
        return Err(ArgsError::Usage("bind/peer must be a loopback address"));
    }
    if !addr.ip().is_ipv4() {
        return Err(ArgsError::Usage("bind/peer must be IPv4"));
    }
    Ok(addr)
}

pub fn parse_peer(v: &str, default_snr: Snr) -> Result<PeerSpec, ArgsError> {
    let (addr_s, snr) = match v.rsplit_once(',') {
        Some((addr, snr_s)) => {
            let db = parse_i8(snr_s, "peer snr")?;
            (addr, Snr::from_db(db))
        }
        None => (v, default_snr),
    };
    Ok(PeerSpec {
        addr: parse_loopback(addr_s)?,
        snr,
    })
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, ArgsError> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for &b in input.as_bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let Some(v) = b64_val(b) else {
            return Err(ArgsError::Usage("invalid base64 in --psk"));
        };
        buf = (buf << 6) | u32::from(v);
        bits = bits.saturating_add(6);
        if bits >= 8 {
            bits = bits.saturating_sub(8);
            let byte = (buf >> bits) as u8;
            out.push(byte);
            buf &= (1u32 << bits).saturating_sub(1);
        }
    }
    Ok(out)
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c.saturating_sub(b'A')),
        b'a'..=b'z' => Some(c.saturating_sub(b'a').saturating_add(26)),
        b'0'..=b'9' => Some(c.saturating_sub(b'0').saturating_add(52)),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_psk_is_short_index_one() {
        assert_eq!(decode_base64("AQ==").expect("b64"), vec![1]);
    }

    #[test]
    fn parse_requires_node_num() {
        let err = parse(&[]).expect_err("usage");
        assert!(format!("{err}").contains("node-num"));
    }

    #[test]
    fn parse_peer_snr_override() {
        let p = parse_peer("127.0.0.1:9,-8", Snr::from_db(0)).expect("peer");
        assert_eq!(p.snr, Snr::from_db(-8));
        assert_eq!(p.addr.port(), 9);
    }
}
