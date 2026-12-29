// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    Destination, Hops, Instant, Metrics, NodeClock, PacketId, ScaleSpec, Sim, SlottedTxSpec, Snr,
    geometric_topology, next_slot_ms, slot_time_ms,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Align {
    start_ms: u64,
    local_mod_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Invariants {
    dups: u64,
    tx_max: u64,
    beyond: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Trace {
    txs: Vec<(u64, u32, u32, u8)>,
    collisions: u64,
    events: u64,
}

fn pair_sim(seed: u32) -> (Sim, usize, usize) {
    let mut sim = Sim::new(seed);
    let a = sim.add_node(n(1), seed ^ 1, &[1]).unwrap_or(0);
    let b = sim.add_node(n(2), seed ^ 2, &[1]).unwrap_or(0);
    sim.link(a, b, Snr::from_db(8), 0, 0);
    (sim, a, b)
}

fn n(v: u32) -> mesh_sim::NodeNum {
    mesh_sim::NodeNum::new(v).unwrap_or(mesh_sim::NodeNum::ONE)
}

fn send_at(sim: &mut Sim, i: usize, ms: u64) {
    let _ = sim.send_text(
        i,
        Instant::from_millis(ms),
        Destination::BROADCAST,
        Hops::ZERO,
        b"ping",
    );
}

fn run(sim: &mut Sim) {
    sim.run_until(Instant::from_millis(5_000));
}

fn local_mod_ms(start_ms: u64, error_us: i32) -> u64 {
    let slot = i64::from(slot_time_ms());
    let error_ms = i64::from(error_us / 1000);
    let start = i64::try_from(start_ms).unwrap_or(0);
    let local = start.saturating_add(error_ms);
    u64::try_from(local.rem_euclid(slot)).unwrap_or(0)
}

fn origin_tx(sim: &Sim, i: usize) -> Align {
    let num = sim
        .node(i)
        .map(|n| n.num())
        .unwrap_or(mesh_sim::NodeNum::ONE);
    let clock = sim.node_clock(i);
    let start_ms = sim
        .txs
        .iter()
        .find(|t| t.sender == num)
        .map(|t| t.at.as_millis())
        .unwrap_or(u64::MAX);
    Align {
        start_ms,
        local_mod_ms: local_mod_ms(start_ms, clock.error_us()),
    }
}

fn stock_start(seed: u32, send_ms: u64) -> u64 {
    let (mut sim, a, _) = pair_sim(seed);
    send_at(&mut sim, a, send_ms);
    run(&mut sim);
    origin_tx(&sim, a).start_ms
}

fn trace_of(sim: &Sim) -> Trace {
    Trace {
        txs: sim.trace(),
        collisions: sim.collisions(),
        events: sim.event_count(),
    }
}

fn flood_invariants(spec: ScaleSpec) -> Invariants {
    let mut sim = geometric_topology(spec.geom);
    sim.set_slotted(spec.slotted);
    sim.set_event_cap(spec.event_cap);
    let flood_id = sim
        .send_text(
            spec.source,
            Instant::ZERO,
            Destination::BROADCAST,
            spec.hop_limit,
            b"flood",
        )
        .unwrap_or(PacketId::ONE);
    sim.run_until(Instant::from_millis(spec.until_ms));
    let m = Metrics::collect(&sim, spec.geom, spec.source, spec.hop_limit, flood_id);
    Invariants {
        dups: m.duplicate_deliveries,
        tx_max: m.flood_tx_max(),
        beyond: m.beyond_hop_delivered,
    }
}

#[test]
fn flag_off_matches_stock() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        slotted: SlottedTxSpec,
    }
    let cases = [
        Case {
            name: "default_new",
            slotted: SlottedTxSpec::OFF,
        },
        Case {
            name: "explicit_off",
            slotted: SlottedTxSpec {
                enabled: false,
                unslotted_permille: 500,
                ntp_permille: 500,
                gps_error_us: 1,
                ntp_error_us: 10_000,
            },
        },
        Case {
            name: "all_unslotted_fraction",
            slotted: SlottedTxSpec::ALL_UNSLOTTED,
        },
    ];
    let mut stock = pair_sim(0x51_07).0;
    send_at(&mut stock, 0, 5);
    run(&mut stock);
    let want = trace_of(&stock);
    for case in cases {
        let (mut sim, _, _) = pair_sim(0x51_07);
        sim.set_slotted(case.slotted);
        send_at(&mut sim, 0, 5);
        run(&mut sim);
        assert_eq!(trace_of(&sim), want, "{}", case.name);
    }
}

#[test]
fn slotted_tx_aligns_to_slot_boundaries() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        send_ms: u64,
        clock: NodeClock,
    }
    let cases = [
        Case {
            name: "gps_1us_from_zero",
            send_ms: 0,
            clock: NodeClock::GPS,
        },
        Case {
            name: "gps_1us_from_five",
            send_ms: 5,
            clock: NodeClock::GPS,
        },
        Case {
            name: "gps_on_grid",
            send_ms: u64::from(slot_time_ms()),
            clock: NodeClock::GPS,
        },
    ];
    for case in cases {
        let seed = 0xA116;
        let stock = stock_start(seed, case.send_ms);
        let (mut sim, a, _) = pair_sim(seed);
        sim.set_slotted(SlottedTxSpec::ALL_GPS);
        sim.set_node_clock(a, case.clock);
        send_at(&mut sim, a, case.send_ms);
        run(&mut sim);
        assert_eq!(
            origin_tx(&sim, a),
            Align {
                start_ms: next_slot_ms(stock, case.clock.error_us(), slot_time_ms()),
                local_mod_ms: 0,
            },
            "{}",
            case.name
        );
    }
}

#[test]
fn clock_error_offsets_boundary_alignment() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        clock: NodeClock,
        send_ms: u64,
    }
    let slot = slot_time_ms();
    let seed = 0xC10C;
    let cases = [
        Case {
            name: "gps_pps_1us_sub_tick",
            clock: NodeClock::GPS,
            send_ms: 5,
        },
        Case {
            name: "ntp_10ms_fast",
            clock: NodeClock::NTP,
            send_ms: 5,
        },
        Case {
            name: "ntp_10ms_slow",
            clock: NodeClock::Slotted { error_us: -NTP_ERR },
            send_ms: 5,
        },
    ];
    for case in cases {
        let stock = stock_start(seed, case.send_ms);
        let want = Align {
            start_ms: next_slot_ms(stock, case.clock.error_us(), slot),
            local_mod_ms: 0,
        };
        let (mut sim, a, _) = pair_sim(seed);
        sim.set_slotted(SlottedTxSpec::ALL_GPS);
        sim.set_node_clock(a, case.clock);
        send_at(&mut sim, a, case.send_ms);
        run(&mut sim);
        assert_eq!(origin_tx(&sim, a), want, "{}", case.name);
    }
}

const GPS_ERR: i32 = mesh_sim::GPS_PPS_ERROR_US;
const NTP_ERR: i32 = mesh_sim::NTP_ERROR_US;

#[test]
fn clock_error_1us_vs_10ms_starts_differ() {
    #[derive(Debug, PartialEq, Eq)]
    struct Pair {
        gps: Align,
        ntp: Align,
    }
    let slot = slot_time_ms();
    let seed = 0xC10C;
    let stock = stock_start(seed, 5);
    let gps_start = next_slot_ms(stock, GPS_ERR, slot);
    let ntp_start = next_slot_ms(stock, NTP_ERR, slot);
    let (mut gps, a, _) = pair_sim(seed);
    gps.set_slotted(SlottedTxSpec::ALL_GPS);
    gps.set_node_clock(a, NodeClock::GPS);
    send_at(&mut gps, a, 5);
    run(&mut gps);
    let (mut ntp, b, _) = pair_sim(seed);
    ntp.set_slotted(SlottedTxSpec::ALL_NTP);
    ntp.set_node_clock(b, NodeClock::NTP);
    send_at(&mut ntp, b, 5);
    run(&mut ntp);
    assert_eq!(
        Pair {
            gps: origin_tx(&gps, a),
            ntp: origin_tx(&ntp, b),
        },
        Pair {
            gps: Align {
                start_ms: gps_start,
                local_mod_ms: 0,
            },
            ntp: Align {
                start_ms: ntp_start,
                local_mod_ms: 0,
            },
        }
    );
    assert_ne!(
        Align {
            start_ms: gps_start,
            local_mod_ms: 0
        },
        Align {
            start_ms: ntp_start,
            local_mod_ms: 0
        }
    );
}

#[test]
fn unslotted_fraction_stays_unslotted() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        clock: NodeClock,
        matches_stock: bool,
        local_mod_zero: bool,
    }
    let cases = [
        Case {
            name: "gps_slotted",
            clock: NodeClock::GPS,
            matches_stock: false,
            local_mod_zero: true,
        },
        Case {
            name: "ntp_slotted",
            clock: NodeClock::NTP,
            matches_stock: false,
            local_mod_zero: true,
        },
        Case {
            name: "no_gps_unslotted",
            clock: NodeClock::Unslotted,
            matches_stock: true,
            local_mod_zero: false,
        },
    ];
    let mut stock = pair_sim(0xF0).0;
    send_at(&mut stock, 0, 5);
    run(&mut stock);
    let stock_start = origin_tx(&stock, 0).start_ms;
    for case in cases {
        let (mut sim, a, _) = pair_sim(0xF0);
        sim.set_slotted(SlottedTxSpec::ALL_GPS);
        sim.set_node_clock(a, case.clock);
        send_at(&mut sim, a, 5);
        run(&mut sim);
        let actual = origin_tx(&sim, a);
        #[derive(Debug, PartialEq, Eq)]
        struct Row {
            matches_stock: bool,
            local_mod_zero: bool,
        }
        assert_eq!(
            Row {
                matches_stock: actual.start_ms == stock_start,
                local_mod_zero: actual.local_mod_ms == 0,
            },
            Row {
                matches_stock: case.matches_stock,
                local_mod_zero: case.local_mod_zero,
            },
            "{}",
            case.name
        );
    }
}

#[test]
fn mixed_unslotted_and_gps_same_sim() {
    fn hidden(seed: u32) -> Sim {
        let mut sim = Sim::new(seed);
        let a = sim.add_node(n(1), seed ^ 1, &[1]).unwrap_or(0);
        let hub = sim.add_node(n(2), seed ^ 2, &[1]).unwrap_or(0);
        let c = sim.add_node(n(3), seed ^ 3, &[1]).unwrap_or(0);
        sim.link(a, hub, Snr::from_db(8), 0, 0);
        sim.link(c, hub, Snr::from_db(8), 0, 0);
        let _ = (a, hub, c);
        sim
    }
    let seed = 0xF00D;
    let mut stock = hidden(seed);
    send_at(&mut stock, 0, 5);
    send_at(&mut stock, 2, 5);
    run(&mut stock);
    let stock_gps = origin_tx(&stock, 0).start_ms;
    let stock_unslotted = origin_tx(&stock, 2);

    let mut sim = hidden(seed);
    sim.set_slotted(SlottedTxSpec::ALL_GPS);
    sim.set_node_clock(0, NodeClock::GPS);
    sim.set_node_clock(2, NodeClock::Unslotted);
    send_at(&mut sim, 0, 5);
    send_at(&mut sim, 2, 5);
    run(&mut sim);

    #[derive(Debug, PartialEq, Eq)]
    struct Mix {
        gps: Align,
        unslotted: Align,
    }
    assert_eq!(
        Mix {
            gps: origin_tx(&sim, 0),
            unslotted: origin_tx(&sim, 2),
        },
        Mix {
            gps: Align {
                start_ms: next_slot_ms(stock_gps, GPS_ERR, slot_time_ms()),
                local_mod_ms: 0,
            },
            unslotted: stock_unslotted,
        }
    );
}

#[test]
fn slotted_preserves_flood_invariants() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        slotted: SlottedTxSpec,
    }
    let want = Invariants {
        dups: 0,
        tx_max: 1,
        beyond: 0,
    };
    let cases = [
        Case {
            name: "flag_off",
            slotted: SlottedTxSpec::OFF,
        },
        Case {
            name: "all_gps",
            slotted: SlottedTxSpec::ALL_GPS,
        },
        Case {
            name: "all_ntp",
            slotted: SlottedTxSpec::ALL_NTP,
        },
        Case {
            name: "all_unslotted",
            slotted: SlottedTxSpec::ALL_UNSLOTTED,
        },
        Case {
            name: "mixed_quarter_unslotted",
            slotted: SlottedTxSpec {
                enabled: true,
                unslotted_permille: 250,
                ntp_permille: 250,
                gps_error_us: GPS_ERR,
                ntp_error_us: NTP_ERR,
            },
        },
    ];
    for case in cases {
        let spec = ScaleSpec::mesh(8, 1).with_slotted(case.slotted);
        assert_eq!(flood_invariants(spec), want, "{}", case.name);
        let spec7 = ScaleSpec::mesh(8, 7).with_slotted(case.slotted);
        assert_eq!(flood_invariants(spec7), want, "{} seed7", case.name);
    }
}

#[test]
fn geom_flag_off_scale_matches_stock_metrics() {
    let off = ScaleSpec::mesh(8, 1);
    let explicit = ScaleSpec::mesh(8, 1).with_slotted(SlottedTxSpec::OFF);
    let a = mesh_sim::run_scale(off).expect("off");
    let b = mesh_sim::run_scale(explicit).expect("explicit");
    assert_eq!(a, b);
}

#[test]
fn send_at_five_gps_is_not_stock_five() {
    let seed = 1;
    let stock = stock_start(seed, 5);
    let (mut sim, a, _) = pair_sim(seed);
    sim.set_slotted(SlottedTxSpec::ALL_GPS);
    send_at(&mut sim, a, 5);
    run(&mut sim);
    let actual = origin_tx(&sim, a);
    assert_eq!(
        actual,
        Align {
            start_ms: next_slot_ms(stock, GPS_ERR, slot_time_ms()),
            local_mod_ms: 0,
        }
    );
    assert_ne!(
        actual,
        Align {
            start_ms: stock,
            local_mod_ms: local_mod_ms(stock, 0),
        }
    );
}

#[test]
fn ntp_fast_start_is_offset_from_gps() {
    let seed = 1;
    let stock = stock_start(seed, 0);
    let gps = next_slot_ms(stock, GPS_ERR, slot_time_ms());
    let ntp = next_slot_ms(stock, NTP_ERR, slot_time_ms());
    let (mut sim, a, _) = pair_sim(seed);
    sim.set_slotted(SlottedTxSpec::ALL_NTP);
    sim.set_node_clock(a, NodeClock::NTP);
    send_at(&mut sim, a, 0);
    run(&mut sim);
    assert_eq!(
        origin_tx(&sim, a),
        Align {
            start_ms: ntp,
            local_mod_ms: 0,
        }
    );
    assert_ne!(
        Align {
            start_ms: ntp,
            local_mod_ms: 0
        },
        Align {
            start_ms: gps,
            local_mod_ms: 0
        }
    );
}

#[test]
fn geom_spec_default_slotted_is_off() {
    assert_eq!(ScaleSpec::mesh(8, 1).slotted, SlottedTxSpec::OFF);
}
