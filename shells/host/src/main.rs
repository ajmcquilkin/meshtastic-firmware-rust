mod args;
mod client;
mod radio;

use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use mesh_driver::{Clock, run_node};
use mesh_node::{ChannelCipher, Instant, Node, RamNodeStore};
use mesh_router::{Modem, Rng};
use tokio::net::UdpSocket;
use tokio::time::{Instant as TokioInstant, sleep};

use args::{Config, USAGE, parse_peer, wants_help};
use client::StdioClient;
use radio::{UdpVirtualRadio, write_bind_file};

const PEER_WAIT: Duration = Duration::from_secs(8);
const STORE: usize = 16;

struct TokioClock {
    origin: TokioInstant,
}

impl TokioClock {
    fn new() -> Self {
        Self {
            origin: TokioInstant::now(),
        }
    }
}

impl Clock for TokioClock {
    fn now(&self) -> Instant {
        let ms = self.origin.elapsed().as_millis();
        Instant::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }

    async fn sleep_until(&self, at: Instant) {
        let target = at.as_millis();
        let now = self.now().as_millis();
        if target > now {
            sleep(Duration::from_millis(target.saturating_sub(now))).await;
        }
    }
}

struct HostRng(u32);

impl HostRng {
    fn new(seed: u32) -> Self {
        Self(seed | 1)
    }
}

impl Rng for HostRng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}

enum HostError {
    Args(args::ArgsError),
    Io(io::Error),
    Psk(mesh_crypto::PskError),
    PeerTimeout(std::path::PathBuf),
}

impl core::fmt::Display for HostError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Args(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Psk(e) => write!(f, "psk: {e:?}"),
            Self::PeerTimeout(p) => write!(f, "timed out waiting for peer file {}", p.display()),
        }
    }
}

impl From<io::Error> for HostError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<args::ArgsError> for HostError {
    fn from(e: args::ArgsError) -> Self {
        Self::Args(e)
    }
}

fn main() {
    if let Err(err) = start() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

fn start() -> Result<(), HostError> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if wants_help(&raw) {
        eprint!("{USAGE}");
        return Ok(());
    }
    let cfg = args::parse(&raw)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, run(cfg))
}

async fn run(cfg: Config) -> Result<(), HostError> {
    let sock = UdpSocket::bind(cfg.bind).await?;
    let bound = sock.local_addr()?;
    args::parse_loopback(&bound.to_string())?;
    if let Some(path) = &cfg.write_bind {
        write_bind_file(path, bound)?;
    }
    {
        let mut err = io::stderr().lock();
        let _ = writeln!(err, "bound {bound}");
        let _ = err.flush();
    }

    let mut peers = cfg.peers;
    for path in &cfg.peer_files {
        let peer = wait_peer_file(path, cfg.snr).await?;
        if peer.addr == bound {
            continue;
        }
        peers.push(peer);
    }

    let cipher = ChannelCipher::psk(&cfg.channel, &cfg.psk).map_err(HostError::Psk)?;
    let seed = cfg
        .node_num
        .get()
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(now_seed());
    let mut node: Node<ChannelCipher, RamNodeStore<STORE>, HostRng> = Node::new(
        cfg.node_num,
        Modem::LONG_FAST,
        cipher,
        RamNodeStore::<STORE>::new(),
        HostRng::new(seed),
    );
    let mut radio = UdpVirtualRadio::new(sock, peers);
    let clock = TokioClock::new();
    let mut client = StdioClient::new(cfg.hop_limit, cfg.send);
    run_node(&mut node, &mut radio, &clock, &mut client)
        .await
        .map_err(HostError::Io)
}

async fn wait_peer_file(
    path: &Path,
    default_snr: mesh_router::Snr,
) -> Result<crate::args::PeerSpec, HostError> {
    let start = TokioInstant::now();
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            let line = text.lines().next().unwrap_or("").trim();
            if !line.is_empty()
                && let Ok(peer) = parse_peer(line, default_snr)
            {
                return Ok(peer);
            }
        }
        if start.elapsed() >= PEER_WAIT {
            return Err(HostError::PeerTimeout(path.to_path_buf()));
        }
        sleep(Duration::from_millis(20)).await;
    }
}

fn now_seed() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
        .unwrap_or(1)
}
