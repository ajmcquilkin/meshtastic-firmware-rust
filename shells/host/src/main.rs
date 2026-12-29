// SPDX-License-Identifier: MIT OR Apache-2.0
//! Linux UDP node binary.
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use mesh_node::{ChannelCipher, Node};
use mesh_shell_shared::run;
use tokio::time::{Instant as TokioInstant, sleep};

use mesh_host::args::{Config, USAGE, parse_peer, wants_help};
use mesh_host::client::StdioClient;
use mesh_host::clock::TokioClock;
use mesh_host::node_store::HostStore;
use mesh_host::radio::{UdpVirtualRadio, write_bind_file};
use mesh_host::rng::HostRng;

const PEER_WAIT: Duration = Duration::from_secs(8);

enum HostError {
    Args(mesh_host::args::ArgsError),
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

impl From<mesh_host::args::ArgsError> for HostError {
    fn from(e: mesh_host::args::ArgsError) -> Self {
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
    let cfg = mesh_host::args::parse(&raw)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, run_host(cfg))
}

async fn run_host(cfg: Config) -> Result<(), HostError> {
    let multicast = !cfg.groups.is_empty();
    let mut radio =
        UdpVirtualRadio::bind(cfg.bind, Vec::new(), cfg.groups, cfg.node_num, cfg.snr).await?;
    let bound = radio.local_addr();
    if !multicast {
        mesh_host::args::parse_loopback(&bound.to_string())?;
    }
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
    radio.set_peers(peers);

    let cipher = ChannelCipher::psk(&cfg.channel, &cfg.psk).map_err(HostError::Psk)?;
    let seed = cfg
        .node_num
        .get()
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(now_seed());
    let mut node: Node<ChannelCipher, HostStore, HostRng, mesh_host::battery::HostBattery> =
        Node::new(
            cfg.node_num,
            mesh_router::Modem::LONG_FAST,
            cipher,
            HostStore::new(),
            HostRng::new(seed),
        );
    let clock = TokioClock::new();
    let mut client = StdioClient::new(cfg.hop_limit, cfg.send);
    run(&mut node, &mut radio, &clock, &mut client)
        .await
        .map_err(HostError::Io)
}

async fn wait_peer_file(
    path: &Path,
    default_snr: mesh_router::Snr,
) -> Result<mesh_host::args::PeerSpec, HostError> {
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
