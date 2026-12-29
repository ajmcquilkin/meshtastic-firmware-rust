// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_sim::{
    Destination, EventLogHash, GeomSpec, Hops, Instant, NodeNum, Sim, Snr, geometric_topology,
    random_topology,
};

type Trace = Vec<(u64, u32, u32, u8)>;

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn chain_trace(seed: u32) -> Result<Trace, String> {
    let mut sim = Sim::new(seed);
    let a = n(0x0A);
    let b = n(0x0B);
    let c = n(0x0C);
    let ia = sim
        .add_node(a, seed ^ 1, &[1])
        .map_err(|e| format!("{e:?}"))?;
    let ib = sim
        .add_node(b, seed ^ 2, &[1])
        .map_err(|e| format!("{e:?}"))?;
    let ic = sim
        .add_node(c, seed ^ 3, &[1])
        .map_err(|e| format!("{e:?}"))?;
    sim.link(ia, ib, Snr::from_db(-4), 0, 0);
    sim.link(ib, ic, Snr::from_db(-4), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"det",
    )
    .map_err(|e| format!("{e:?}"))?;
    sim.run_until(Instant::from_millis(20_000));
    Ok(sim.trace())
}

#[test]
fn one_seed_gives_one_history() {
    let a = chain_trace(0x1111_2222).expect("a");
    let b = chain_trace(0x1111_2222).expect("b");
    let c = chain_trace(0x3333_4444).expect("c");
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn random_topology_is_deterministic() {
    fn run(seed: u32) -> (Trace, usize, usize) {
        let mut sim = random_topology(seed, 8);
        let _ = sim.send_text(
            0,
            Instant::ZERO,
            Destination::BROADCAST,
            Hops::DEFAULT,
            b"rnd",
        );
        sim.run_until(Instant::from_millis(30_000));
        (sim.trace(), sim.tx_count(), sim.deliveries.len())
    }
    assert_eq!(run(0xDEAD_BEEF), run(0xDEAD_BEEF));
    assert_eq!(run(42), run(42));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Topo {
    Chain,
    LegacyRgg,
    Degree6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pin {
    name: &'static str,
    topo: Topo,
    seed: u32,
    n: usize,
    loss_percent: u8,
    delay_ms: u64,
    until_ms: u64,
    digest: EventLogHash,
}

const PINS: &[Pin] = &[
    Pin {
        name: "chain_s11112222",
        topo: Topo::Chain,
        seed: 0x1111_2222,
        n: 3,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 20_000,
        digest: EventLogHash::from_u64(0xa102_3483_09d7_e772),
    },
    Pin {
        name: "chain_s33334444",
        topo: Topo::Chain,
        seed: 0x3333_4444,
        n: 3,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 20_000,
        digest: EventLogHash::from_u64(0x51ec_4af5_69ba_5eef),
    },
    Pin {
        name: "legacy_n8_deadbeef",
        topo: Topo::LegacyRgg,
        seed: 0xDEAD_BEEF,
        n: 8,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 30_000,
        digest: EventLogHash::from_u64(0x2e46_4bdd_c68c_34a2),
    },
    Pin {
        name: "legacy_n8_s42",
        topo: Topo::LegacyRgg,
        seed: 42,
        n: 8,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 30_000,
        digest: EventLogHash::from_u64(0x1ef3_be2d_a719_c1ad),
    },
    Pin {
        name: "legacy_n4_s42",
        topo: Topo::LegacyRgg,
        seed: 42,
        n: 4,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 30_000,
        digest: EventLogHash::from_u64(0x90c2_c0f1_5f00_08b1),
    },
    Pin {
        name: "mesh6_n8_s1",
        topo: Topo::Degree6,
        seed: 1,
        n: 8,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 60_000,
        digest: EventLogHash::from_u64(0x12a3_834c_46bc_59f9),
    },
    Pin {
        name: "mesh6_n8_s7",
        topo: Topo::Degree6,
        seed: 7,
        n: 8,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 60_000,
        digest: EventLogHash::from_u64(0x687b_143f_c459_dcf8),
    },
    Pin {
        name: "mesh6_n8_s99",
        topo: Topo::Degree6,
        seed: 99,
        n: 8,
        loss_percent: 0,
        delay_ms: 0,
        until_ms: 60_000,
        digest: EventLogHash::from_u64(0x2a51_2d84_4389_dc42),
    },
    Pin {
        name: "mesh6_n8_s1_loss10",
        topo: Topo::Degree6,
        seed: 1,
        n: 8,
        loss_percent: 10,
        delay_ms: 25,
        until_ms: 60_000,
        digest: EventLogHash::from_u64(0x964b_76ec_f3b2_2bf9),
    },
];

fn run_pin(pin: Pin) -> Result<EventLogHash, String> {
    let mut sim = match pin.topo {
        Topo::Chain => {
            let mut sim = Sim::new(pin.seed);
            let a = n(0x0A);
            let b = n(0x0B);
            let c = n(0x0C);
            let ia = sim
                .add_node(a, pin.seed ^ 1, &[1])
                .map_err(|e| format!("{e:?}"))?;
            let ib = sim
                .add_node(b, pin.seed ^ 2, &[1])
                .map_err(|e| format!("{e:?}"))?;
            let ic = sim
                .add_node(c, pin.seed ^ 3, &[1])
                .map_err(|e| format!("{e:?}"))?;
            sim.link(ia, ib, Snr::from_db(-4), 0, 0);
            sim.link(ib, ic, Snr::from_db(-4), 0, 0);
            sim.send_text(
                ia,
                Instant::ZERO,
                Destination::BROADCAST,
                Hops::DEFAULT,
                b"det",
            )
            .map_err(|e| format!("{e:?}"))?;
            sim
        }
        Topo::LegacyRgg => {
            let mut sim = random_topology(pin.seed, pin.n);
            sim.send_text(
                0,
                Instant::ZERO,
                Destination::BROADCAST,
                Hops::DEFAULT,
                b"rnd",
            )
            .map_err(|e| format!("{e:?}"))?;
            sim
        }
        Topo::Degree6 => {
            let spec =
                GeomSpec::mesh(pin.n, pin.seed, 6).with_loss_delay(pin.loss_percent, pin.delay_ms);
            let mut sim = geometric_topology(spec);
            sim.send_text(
                0,
                Instant::ZERO,
                Destination::BROADCAST,
                Hops::DEFAULT,
                b"flood",
            )
            .map_err(|e| format!("{e:?}"))?;
            sim
        }
    };
    sim.run_until(Instant::from_millis(pin.until_ms));
    Ok(sim.event_log_hash())
}

#[test]
fn unused_sim_event_log_is_fnv_offset() {
    assert_eq!(Sim::new(1).event_log_hash(), EventLogHash::EMPTY);
    assert_eq!(Sim::new(99).event_log_hash(), EventLogHash::EMPTY);
}

#[test]
fn event_log_hash_is_stable_and_pinned() {
    let got: Vec<(&str, EventLogHash, EventLogHash)> = PINS
        .iter()
        .map(|pin| {
            let once = run_pin(*pin).expect(pin.name);
            let twice = run_pin(*pin).expect(pin.name);
            (pin.name, once, twice)
        })
        .collect();
    let want: Vec<(&str, EventLogHash, EventLogHash)> = PINS
        .iter()
        .map(|pin| (pin.name, pin.digest, pin.digest))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn event_log_hash_changes_with_seed_or_topology() {
    let hashes: Vec<(&str, EventLogHash)> = PINS
        .iter()
        .map(|pin| (pin.name, run_pin(*pin).expect(pin.name)))
        .collect();
    for (i, a) in hashes.iter().enumerate() {
        for b in hashes.iter().skip(i.saturating_add(1)) {
            assert_ne!((a.0, b.0, a.1), (a.0, b.0, b.1));
        }
    }
}
