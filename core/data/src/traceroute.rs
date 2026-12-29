// SPDX-License-Identifier: MIT OR Apache-2.0
use heapless::Vec;
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

use crate::{DecodeError, EncodeError, encode_pb, map_decode};

/// nanopb `*RouteDiscovery.route max_count:8` (firmware `mesh.options`).
pub const ROUTE_SIZE: usize = 8;
/// Stock `NODENUM_BROADCAST` placeholder for hops that were not recorded.
pub const UNKNOWN_HOP: u32 = u32::MAX;
/// Stock `INT8_MIN` placeholder SNR in quarter-dB.
pub const UNKNOWN_SNR: i8 = i8::MIN;

/// `meshtastic.RouteDiscovery`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteDiscovery {
    pub route: Vec<u32, ROUTE_SIZE>,
    pub snr_towards: Vec<i8, ROUTE_SIZE>,
    pub route_back: Vec<u32, ROUTE_SIZE>,
    pub snr_back: Vec<i8, ROUTE_SIZE>,
}

impl RouteDiscovery {
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut msg = pb::RouteDiscovery::default();
        msg.decode_from_bytes(bytes).map_err(map_decode)?;
        Ok(Self {
            route: msg.route,
            snr_towards: msg.snr_towards,
            route_back: msg.route_back,
            snr_back: msg.snr_back,
        })
    }

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        encode_pb(
            &pb::RouteDiscovery {
                route: self.route.clone(),
                snr_towards: self.snr_towards.clone(),
                route_back: self.route_back.clone(),
                snr_back: self.snr_back.clone(),
            },
            out,
        )
    }

    /// Stock `getHopsAway` (`NodeDB.cpp` 2.7.26). `None` is `defaultIfUnknown = -1`.
    pub fn hops_taken(hop_start: u8, hop_limit: u8, has_bitfield: bool) -> Option<u8> {
        if hop_start == 0 && !has_bitfield {
            return None;
        }
        hop_start.checked_sub(hop_limit)
    }

    /// Relaying node: unknown-hop pad, then own node number and SNR.
    ///
    /// Stock 2.7.26 `TraceRouteModule.cpp` `alterReceivedProtobuf` / `appendMyIDandSNR`
    /// with `SNRonly = isToUs`. Relays are not `isToUs`.
    pub fn apply_relay_hop(
        &mut self,
        node: u32,
        snr_quarter_db: i8,
        hops_taken: Option<u8>,
        towards_destination: bool,
    ) {
        self.insert_unknown_hops(hops_taken, towards_destination);
        self.append_id_and_snr(node, snr_quarter_db, towards_destination, false);
    }

    fn insert_unknown_hops(&mut self, hops_taken: Option<u8>, towards: bool) {
        let Some(taken) = hops_taken else {
            return;
        };
        let (route, snr) = if towards {
            (&mut self.route, &mut self.snr_towards)
        } else {
            (&mut self.route_back, &mut self.snr_back)
        };
        let taken = usize::from(taken);
        while route.len() < taken && route.len() < ROUTE_SIZE {
            let _ = route.push(UNKNOWN_HOP);
        }
        while snr.len() < route.len() && snr.len() < ROUTE_SIZE {
            let _ = snr.push(UNKNOWN_SNR);
        }
    }

    fn append_id_and_snr(&mut self, node: u32, snr_quarter_db: i8, towards: bool, snr_only: bool) {
        let (route, snr) = if towards {
            (&mut self.route, &mut self.snr_towards)
        } else {
            (&mut self.route_back, &mut self.snr_back)
        };
        if snr.len() < ROUTE_SIZE {
            let _ = snr.push(snr_quarter_db);
        }
        if snr_only {
            return;
        }
        if route.len() < ROUTE_SIZE {
            let _ = route.push(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32s(xs: &[u32]) -> Vec<u32, ROUTE_SIZE> {
        Vec::from_slice(xs).expect("u32s")
    }

    fn i8s(xs: &[i8]) -> Vec<i8, ROUTE_SIZE> {
        Vec::from_slice(xs).expect("i8s")
    }

    fn disc(
        route: &[u32],
        snr_towards: &[i8],
        route_back: &[u32],
        snr_back: &[i8],
    ) -> RouteDiscovery {
        RouteDiscovery {
            route: u32s(route),
            snr_towards: i8s(snr_towards),
            route_back: u32s(route_back),
            snr_back: i8s(snr_back),
        }
    }

    #[test]
    fn hops_taken_matches_stock_get_hops_away() {
        struct Case {
            name: &'static str,
            hop_start: u8,
            hop_limit: u8,
            has_bitfield: bool,
            want: Option<u8>,
        }
        let cases = [
            Case {
                name: "direct_first_hop",
                hop_start: 3,
                hop_limit: 3,
                has_bitfield: true,
                want: Some(0),
            },
            Case {
                name: "one_hop_used",
                hop_start: 3,
                hop_limit: 2,
                has_bitfield: true,
                want: Some(1),
            },
            Case {
                name: "legacy_no_hop_start_no_bitfield",
                hop_start: 0,
                hop_limit: 0,
                has_bitfield: false,
                want: None,
            },
            Case {
                name: "hop_start_zero_with_bitfield",
                hop_start: 0,
                hop_limit: 0,
                has_bitfield: true,
                want: Some(0),
            },
            Case {
                name: "invalid_start_below_limit",
                hop_start: 1,
                hop_limit: 3,
                has_bitfield: true,
                want: None,
            },
        ];
        for case in cases {
            assert_eq!(
                RouteDiscovery::hops_taken(case.hop_start, case.hop_limit, case.has_bitfield),
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn apply_relay_hop_table() {
        struct Case {
            name: &'static str,
            start: RouteDiscovery,
            node: u32,
            snr: i8,
            hops_taken: Option<u8>,
            towards: bool,
            want: RouteDiscovery,
        }
        let cases = [
            Case {
                name: "empty_request_first_hop",
                start: RouteDiscovery::default(),
                node: 0x22,
                snr: 20,
                hops_taken: Some(0),
                towards: true,
                want: disc(&[0x22], &[20], &[], &[]),
            },
            Case {
                name: "request_already_has_prior_hop",
                start: disc(&[0x11], &[8], &[], &[]),
                node: 0x22,
                snr: -32,
                hops_taken: Some(1),
                towards: true,
                want: disc(&[0x11, 0x22], &[8, -32], &[], &[]),
            },
            Case {
                name: "unknown_hops_then_self",
                start: RouteDiscovery::default(),
                node: 0x22,
                snr: 4,
                hops_taken: Some(2),
                towards: true,
                want: disc(
                    &[UNKNOWN_HOP, UNKNOWN_HOP, 0x22],
                    &[UNKNOWN_SNR, UNKNOWN_SNR, 4],
                    &[],
                    &[],
                ),
            },
            Case {
                name: "reply_appends_route_back",
                start: disc(&[0x11], &[8], &[], &[]),
                node: 0x22,
                snr: 12,
                hops_taken: Some(0),
                towards: false,
                want: disc(&[0x11], &[8], &[0x22], &[12]),
            },
            Case {
                name: "full_route_keeps_existing",
                start: disc(&[1, 2, 3, 4, 5, 6, 7, 8], &[1; 8], &[], &[]),
                node: 0x99,
                snr: 3,
                hops_taken: Some(8),
                towards: true,
                want: disc(&[1, 2, 3, 4, 5, 6, 7, 8], &[1; 8], &[], &[]),
            },
        ];
        for case in cases {
            let mut got = case.start.clone();
            got.apply_relay_hop(case.node, case.snr, case.hops_taken, case.towards);
            assert_eq!(got, case.want, "case: {}", case.name);
        }
    }

    #[test]
    fn golden_empty_and_one_hop_packed() {
        // nanopb 0.4.9.3 proto3 packed `fixed32` + packed `int32`.
        const EMPTY: &[u8] = &[];
        const ONE_HOP: &[u8] = &[
            0x0A, 0x04, 0x22, 0x00, 0x00, 0x00, // route = [0x22]
            0x12, 0x01, 0x14, // snr_towards = [20]
        ];
        assert_eq!(
            RouteDiscovery::decode(EMPTY).expect("empty"),
            RouteDiscovery::default()
        );
        let one = disc(&[0x22], &[20], &[], &[]);
        assert_eq!(RouteDiscovery::decode(ONE_HOP).expect("one"), one);
        let mut buf = [0u8; 32];
        let n = one.encode(&mut buf).expect("encode");
        assert_eq!(buf.get(..n).expect("slice"), ONE_HOP);
        let n = RouteDiscovery::default()
            .encode(&mut buf)
            .expect("empty enc");
        assert_eq!(buf.get(..n).expect("slice"), EMPTY);
    }
}
