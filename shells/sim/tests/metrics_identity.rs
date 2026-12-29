// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    Destination, GeomSpec, Hops, Instant, LoggedDelivery, Metrics, NodeNum, PacketId, Sim, Snr,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HopSplit {
    hop_ball: usize,
    hop_delivered: usize,
    miss_range: usize,
    beyond: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inject {
    None,
    ForeignSameId,
    OriginSameId,
}

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn line3() -> Sim {
    let mut sim = Sim::new(1);
    let a = sim.add_node(n(1), 1, &[1]).unwrap_or(0);
    let b = sim.add_node(n(2), 2, &[1]).unwrap_or(0);
    let c = sim.add_node(n(3), 3, &[1]).unwrap_or(0);
    sim.link(a, b, Snr::from_db(8), 0, 0);
    sim.link(b, c, Snr::from_db(8), 0, 0);
    sim
}

fn split_of(sim: &Sim, id: PacketId) -> HopSplit {
    let geom = GeomSpec {
        n: 3,
        seed: 1,
        field: 100,
        radius: 1,
        loss_percent: 0,
        delay_ms: 0,
    };
    let m = Metrics::collect(sim, geom, 0, Hops::ZERO, id);
    HopSplit {
        hop_ball: m.hop_ball,
        hop_delivered: m.hop_ball_delivered,
        miss_range: m.miss_out_of_range,
        beyond: m.beyond_hop_delivered,
    }
}

fn flood_id(sim: &Sim) -> PacketId {
    sim.txs
        .first()
        .and_then(|t| t.header.id)
        .unwrap_or(PacketId::ONE)
}

fn inject_at_far(sim: &mut Sim, from: NodeNum, id: PacketId) {
    let Some(header_src) = sim.txs.iter().find(|t| t.header.id == Some(id)) else {
        return;
    };
    let mut header = header_src.header;
    header.from = from;
    header.id = Some(id);
    let node = sim.node(2).map(|n| n.num()).unwrap_or(n(3));
    sim.deliveries.push(LoggedDelivery {
        at: Instant::from_millis(1),
        node,
        header,
        plaintext: Vec::new(),
        portnum: None,
    });
}

#[test]
fn colliding_id_from_foreign_origin_is_not_beyond() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        inject: Inject,
        want: HopSplit,
    }
    let in_ball = HopSplit {
        hop_ball: 1,
        hop_delivered: 1,
        miss_range: 1,
        beyond: 0,
    };
    let real_leak = HopSplit {
        hop_ball: 1,
        hop_delivered: 1,
        miss_range: 1,
        beyond: 1,
    };
    let cases = [
        Case {
            name: "no_inject",
            inject: Inject::None,
            want: in_ball,
        },
        Case {
            name: "foreign_same_id_nodeinfo_collision",
            inject: Inject::ForeignSameId,
            want: in_ball,
        },
        Case {
            name: "origin_same_id_is_real_beyond",
            inject: Inject::OriginSameId,
            want: real_leak,
        },
    ];
    for case in cases {
        let mut sim = line3();
        let id = sim
            .send_text(
                0,
                Instant::ZERO,
                Destination::BROADCAST,
                Hops::ZERO,
                b"flood",
            )
            .expect(case.name);
        sim.run_until(Instant::from_millis(5_000));
        assert_eq!(flood_id(&sim), id, "{}", case.name);
        match case.inject {
            Inject::None => {}
            Inject::ForeignSameId => inject_at_far(&mut sim, n(102), id),
            Inject::OriginSameId => inject_at_far(&mut sim, n(1), id),
        }
        assert_eq!(split_of(&sim, id), case.want, "{}", case.name);
    }
}

#[test]
fn loaded_n200_seed7_has_no_beyond() {
    use mesh_sim::{LoadSpec, SweepConfig, run_loaded};
    let spec = SweepConfig::Baseline.scale(200, 7);
    let agg = run_loaded(spec, LoadSpec::rate(60)).expect("loaded");
    assert_eq!((agg.beyond, agg.dups, agg.truncated), (0, 0, false));
}
