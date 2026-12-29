// SPDX-License-Identifier: MIT OR Apache-2.0
use heapless::Vec;
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

use crate::{DecodeError, EncodeError, encode_pb, map_decode};

/// nanopb `*NeighborInfo.neighbors max_count:10` (`mesh.options`).
pub const NEIGHBOR_LIST_SIZE: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Neighbor {
    pub node_id: u32,
    pub snr_quarter_db: i8,
    pub last_rx_time: u32,
    pub node_broadcast_interval_secs: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NeighborInfo {
    pub node_id: u32,
    pub last_sent_by_id: u32,
    pub node_broadcast_interval_secs: u32,
    pub neighbors: Vec<Neighbor, NEIGHBOR_LIST_SIZE>,
}

impl NeighborInfo {
    /// Stock 2.7.26 `NeighborInfoModule.cpp:166` dummy intercept packet.
    pub fn is_dummy(&self) -> bool {
        matches!(
            self.neighbors.as_slice(),
            [Neighbor {
                node_id: 0,
                snr_quarter_db: 0,
                ..
            }]
        )
    }
}

pub fn encode_neighbor_info(
    info: &NeighborInfo,
    mesh: bool,
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let mut neighbors = Vec::new();
    for n in info.neighbors.iter() {
        neighbors
            .push(pb_neighbor(*n, mesh))
            .map_err(|_| EncodeError::PayloadTooLong)?;
    }
    encode_pb(
        &pb::NeighborInfo {
            node_id: info.node_id,
            last_sent_by_id: info.last_sent_by_id,
            node_broadcast_interval_secs: info.node_broadcast_interval_secs,
            neighbors,
        },
        out,
    )
}

pub fn decode_neighbor_info(bytes: &[u8]) -> Result<NeighborInfo, DecodeError> {
    let mut msg = pb::NeighborInfo::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    let mut neighbors = Vec::new();
    for n in msg.neighbors.iter() {
        neighbors
            .push(from_pb_neighbor(n))
            .map_err(|_| DecodeError::PayloadTooLong)?;
    }
    Ok(NeighborInfo {
        node_id: msg.node_id,
        last_sent_by_id: msg.last_sent_by_id,
        node_broadcast_interval_secs: msg.node_broadcast_interval_secs,
        neighbors,
    })
}

fn pb_neighbor(n: Neighbor, mesh: bool) -> pb::Neighbor {
    pb::Neighbor {
        node_id: n.node_id,
        snr: snr_to_db(n.snr_quarter_db),
        // Stock 2.7.26 `NeighborInfoModule.cpp:74-75`: omit last_rx_time and
        // node_broadcast_interval_secs on the mesh.
        last_rx_time: if mesh { 0 } else { n.last_rx_time },
        node_broadcast_interval_secs: if mesh {
            0
        } else {
            n.node_broadcast_interval_secs
        },
    }
}

fn from_pb_neighbor(n: &pb::Neighbor) -> Neighbor {
    Neighbor {
        node_id: n.node_id,
        snr_quarter_db: snr_from_db(n.snr),
        last_rx_time: n.last_rx_time,
        node_broadcast_interval_secs: n.node_broadcast_interval_secs,
    }
}

fn snr_to_db(quarter_db: i8) -> f32 {
    f32::from(quarter_db) / 4.0
}

fn snr_from_db(db: f32) -> i8 {
    if !db.is_finite() {
        return 0;
    }
    let q = db * 4.0;
    if q >= 127.0 {
        127
    } else if q <= -128.0 {
        -128
    } else {
        q as i8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// nanopb 0.4.9.3 proto3: node 2, last_sent_by 2, interval 21600, one neighbor
    /// id 9 snr 2.0. Mesh TX omits last_rx_time and per-neighbor interval.
    const GOLDEN_MESH: &[u8] = &[
        0x08, 0x02, 0x10, 0x02, 0x18, 0xE0, 0xA8, 0x01, 0x22, 0x07, 0x08, 0x09, 0x15, 0x00, 0x00,
        0x00, 0x40,
    ];

    fn one_neighbor() -> NeighborInfo {
        let mut neighbors = Vec::new();
        neighbors
            .push(Neighbor {
                node_id: 9,
                snr_quarter_db: 8,
                last_rx_time: 1_700_000_000,
                node_broadcast_interval_secs: 21_600,
            })
            .expect("n");
        NeighborInfo {
            node_id: 2,
            last_sent_by_id: 2,
            node_broadcast_interval_secs: 21_600,
            neighbors,
        }
    }

    fn mesh_one_neighbor() -> NeighborInfo {
        let mut info = one_neighbor();
        if let Some(n) = info.neighbors.get_mut(0) {
            n.last_rx_time = 0;
            n.node_broadcast_interval_secs = 0;
        }
        info
    }

    #[test]
    fn golden_mesh_omits_local_neighbor_fields() {
        let want = mesh_one_neighbor();
        assert_eq!(decode_neighbor_info(GOLDEN_MESH).expect("decode"), want);
        let mut buf = [0u8; 64];
        let n = encode_neighbor_info(&one_neighbor(), true, &mut buf).expect("encode");
        assert_eq!(buf.get(..n).expect("slice"), GOLDEN_MESH);
        assert_eq!(
            decode_neighbor_info(buf.get(..n).expect("slice")).expect("rt"),
            want
        );
    }

    #[test]
    fn encode_decode_table() {
        struct Case {
            name: &'static str,
            info: NeighborInfo,
            mesh: bool,
        }
        let mut empty = NeighborInfo {
            node_id: 2,
            last_sent_by_id: 2,
            node_broadcast_interval_secs: 21_600,
            neighbors: Vec::new(),
        };
        let mut local = one_neighbor();
        let cases = [
            Case {
                name: "empty_neighbors",
                info: empty.clone(),
                mesh: true,
            },
            Case {
                name: "mesh_drops_local_fields",
                info: one_neighbor(),
                mesh: true,
            },
            Case {
                name: "local_keeps_rx_time",
                info: local.clone(),
                mesh: false,
            },
        ];
        for case in cases {
            let mut buf = [0u8; 128];
            let n = encode_neighbor_info(&case.info, case.mesh, &mut buf).expect(case.name);
            let got = decode_neighbor_info(buf.get(..n).expect(case.name)).expect(case.name);
            let want = if case.mesh {
                let mut w = case.info.clone();
                for nbr in w.neighbors.iter_mut() {
                    nbr.last_rx_time = 0;
                    nbr.node_broadcast_interval_secs = 0;
                }
                w
            } else {
                case.info.clone()
            };
            assert_eq!(got, want, "{}", case.name);
        }
        empty.last_sent_by_id = 11;
        let mut buf = [0u8; 64];
        let n = encode_neighbor_info(&empty, true, &mut buf).expect("rewrite");
        let got = decode_neighbor_info(buf.get(..n).expect("slice")).expect("dec");
        assert_eq!(got.last_sent_by_id, 11);
        local.neighbors.clear();
        assert!(!one_neighbor().is_dummy());
    }

    #[test]
    fn dummy_and_reject_truncated() {
        struct Case {
            name: &'static str,
            bytes: &'static [u8],
            want: Result<bool, DecodeError>,
        }
        let dummy_wire: &[u8] = &[0x22, 0x00];
        let cases = [
            Case {
                name: "empty",
                bytes: &[],
                want: Ok(false),
            },
            Case {
                name: "dummy_empty_neighbor",
                bytes: dummy_wire,
                want: Ok(true),
            },
            Case {
                name: "truncated",
                bytes: &[0x22, 0x07, 0x08],
                want: Err(DecodeError::Truncated),
            },
        ];
        for case in cases {
            assert_eq!(
                decode_neighbor_info(case.bytes).map(|i| i.is_dummy()),
                case.want,
                "{}",
                case.name
            );
        }
    }
}
