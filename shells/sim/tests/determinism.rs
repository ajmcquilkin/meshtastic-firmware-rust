// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{Destination, Hops, Instant, NodeNum, Sim, Snr, random_topology};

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
