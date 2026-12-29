// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{Destination, Hops, Instant, PacketId, random_topology};

fn run_seed(seed: u32) -> mesh_sim::Sim {
    let mut sim = random_topology(seed, 8);
    let _ = sim.send_text(
        0,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"flood",
    );
    sim.run_until(Instant::from_millis(40_000));
    sim
}

#[test]
fn random_topologies_bound_storms_and_duplicates() {
    for seed in [1u32, 7, 99, 0x00C0_FFEE, 0x1234_5678] {
        let sim = run_seed(seed);
        assert!(
            sim.tx_count() <= 48,
            "seed {seed} stormed: {} txs",
            sim.tx_count()
        );
        for t in &sim.txs {
            assert!(t.header.hop_limit <= t.header.hop_start);
        }
        let mut seen: Vec<(u32, u32)> = Vec::new();
        for d in &sim.deliveries {
            let id = PacketId::to_wire(d.header.id);
            let key = (d.node.get(), id);
            assert!(
                !seen.contains(&key),
                "seed {seed} duplicate delivery {key:?}"
            );
            seen.push(key);
        }
    }
}

#[test]
fn random_topologies_respect_hop_limit() {
    for seed in [3u32, 11, 0xABCD] {
        let sim = run_seed(seed);
        for d in &sim.deliveries {
            let used = d
                .header
                .hop_start
                .as_u8()
                .saturating_sub(d.header.hop_limit.as_u8());
            assert!(
                used <= Hops::DEFAULT.as_u8(),
                "seed {seed} used {used} hops"
            );
        }
    }
}

#[test]
fn high_snr_relay_path_still_unique_at_far_node() {
    let sim = run_seed(0xD1A0_0001);
    let origin = sim.node(0).map(|n| n.num());
    let Some(origin) = origin else {
        return;
    };
    for d in &sim.deliveries {
        if d.header.from == origin {
            let copies = sim
                .deliveries
                .iter()
                .filter(|x| x.node == d.node && x.header.id == d.header.id)
                .count();
            assert_eq!(copies, 1);
        }
    }
}
