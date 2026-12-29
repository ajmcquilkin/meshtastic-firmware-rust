// SPDX-License-Identifier: MIT OR Apache-2.0

use embassy_futures::select::{Either, select};
use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address, Stack};
use embassy_time::{Duration, Instant, Timer};
use mesh_node::TimeSource;
use mesh_shell_shared::sntp::{
    NTP_PORT, NtpTimestamp, SntpError, decode_response, encode_request, ntp_from_unix, sample,
};
use static_cell::StaticCell;

use crate::logbuf;
use crate::persist;
use crate::time::RakTime;

// Stock 2.7.26 src/mesh/eth/ethClient.cpp: success 12 h, fail 5 min.
const SUCCESS_SECS: u64 = 43_200;
const FAIL_SECS: u64 = 300;
const RECV_TIMEOUT: Duration = Duration::from_secs(3);
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const SNTP_BIND: u16 = 50_123;

static RX_META: StaticCell<[PacketMetadata; 2]> = StaticCell::new();
static TX_META: StaticCell<[PacketMetadata; 2]> = StaticCell::new();
static RX_BUF: StaticCell<[u8; 128]> = StaticCell::new();
static TX_BUF: StaticCell<[u8; 128]> = StaticCell::new();

#[embassy_executor::task]
pub(crate) async fn task(stack: Stack<'static>) -> ! {
    let mut sock = UdpSocket::new(
        stack,
        RX_META.init([PacketMetadata::EMPTY; 2]),
        RX_BUF.init([0; 128]),
        TX_META.init([PacketMetadata::EMPTY; 2]),
        TX_BUF.init([0; 128]),
    );
    if sock.bind(SNTP_BIND).is_err() {
        logbuf::log(b"sntp bind fail");
        loop {
            Timer::after(Duration::from_secs(FAIL_SECS)).await;
        }
    }
    loop {
        let wait = if poll(stack, &mut sock).await {
            SUCCESS_SECS
        } else {
            FAIL_SECS
        };
        Timer::after(Duration::from_secs(wait)).await;
    }
}

async fn poll(stack: Stack<'static>, sock: &mut UdpSocket<'_>) -> bool {
    let cfg = persist::live();
    let Some(host) = cfg.ntp_server.as_str() else {
        logbuf::log(b"sntp host");
        return false;
    };
    let Some(ip) = resolve(stack, host).await else {
        logbuf::log(b"sntp dns fail");
        return false;
    };
    let originate = RakTime
        .now_unix()
        .and_then(|(unix, _)| ntp_from_unix(unix))
        .unwrap_or_else(|| NtpTimestamp::from_parts(Instant::now().as_millis() as u32, 0));
    let req = encode_request(originate);
    let dest = IpEndpoint::new(IpAddress::Ipv4(ip), NTP_PORT);
    let t1_mono = Instant::now();
    if sock.send_to(&req, dest).await.is_err() {
        logbuf::log(b"sntp tx fail");
        return false;
    }
    let mut buf = [0u8; 128];
    let (n, _meta) = match select(sock.recv_from(&mut buf), Timer::after(RECV_TIMEOUT)).await {
        Either::First(Ok(pair)) => pair,
        _ => {
            logbuf::log(b"sntp rx timeout");
            return false;
        }
    };
    let rtt_ms = Instant::now()
        .as_millis()
        .saturating_sub(t1_mono.as_millis());
    let bytes = buf.get(..n).unwrap_or(&[]);
    let pkt = match decode_response(bytes) {
        Ok(p) => p,
        Err(_) => {
            logbuf::log(b"sntp decode");
            return false;
        }
    };
    let t4 = RakTime.now_unix().and_then(|(unix, _)| ntp_from_unix(unix));
    match sample(&pkt, originate, t4, rtt_ms) {
        Ok(got) => {
            RakTime::discipline(got.unix, got.stratum);
            logbuf::log_u32(b"sntp stratum=", u32::from(RakTime.stratum().unwrap_or(0)));
            logbuf::log_u32(
                b"sntp age_ms=",
                RakTime
                    .last_sync_age_ms()
                    .and_then(|a| u32::try_from(a).ok())
                    .unwrap_or(u32::MAX),
            );
            logbuf::log_u32(
                b"sntp unix_s=",
                u32::try_from(got.unix.as_millis() / 1_000).unwrap_or(u32::MAX),
            );
            true
        }
        Err(SntpError::Kiss) => {
            logbuf::log(b"sntp kiss");
            false
        }
        Err(_) => {
            logbuf::log(b"sntp reject");
            false
        }
    }
}

async fn resolve(stack: Stack<'static>, host: &str) -> Option<Ipv4Address> {
    if let Some(oct) = parse_ipv4(host) {
        return Some(Ipv4Address::new(
            *oct.first()?,
            *oct.get(1)?,
            *oct.get(2)?,
            *oct.get(3)?,
        ));
    }
    match select(
        stack.dns_query(host, DnsQueryType::A),
        Timer::after(DNS_TIMEOUT),
    )
    .await
    {
        Either::First(Ok(addrs)) => addrs.first().copied().map(|IpAddress::Ipv4(ip)| ip),
        _ => None,
    }
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for slot in out.iter_mut() {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        let mut n = 0u16;
        for b in p.bytes() {
            if !b.is_ascii_digit() {
                return None;
            }
            n = n.saturating_mul(10).saturating_add(u16::from(b - b'0'));
        }
        *slot = u8::try_from(n).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}
