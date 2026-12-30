// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{GeomSpec, Hops, Metrics, PacketId, ScaleOutcome, ScaleSpec, run_scale};

fn pair_spec() -> ScaleSpec {
    ScaleSpec {
        geom: GeomSpec {
            n: 2,
            seed: 1,
            field: 100,
            radius: 200,
            loss_percent: 0,
            delay_ms: 0,
        },
        runtime_seed: 1,
        source: 0,
        hop_limit: Hops::DEFAULT,
        until_ms: 5_000,
        event_cap: 50_000,
    }
}

#[test]
fn harness_mesh8_is_deterministic() {
    let spec = ScaleSpec::mesh(8, 1);
    let a = run_scale(spec).expect("a");
    let b = run_scale(spec).expect("b");
    assert_eq!(a, b);
    assert_eq!(
        a,
        ScaleOutcome {
            flood_id: PacketId::new(270336).expect("id"),
            metrics: Metrics {
                n: 8,
                seed: 1,
                radius: 93,
                loss_percent: 0,
                delay_ms: 0,
                hop_limit: 3,
                links: 24,
                mean_degree_milli: 6000,
                component: 8,
                delivered: 7,
                delivery_numer: 7,
                delivery_denom: 7,
                hop_ball: 7,
                hop_ball_delivered: 7,
                hop_delivery_numer: 7,
                hop_delivery_denom: 7,
                miss_out_of_range: 0,
                miss_collision: 0,
                miss_loss: 0,
                miss_no_offer: 0,
                miss_silent: 0,
                beyond_hop_delivered: 0,
                flood_tx_total: 5,
                flood_tx_per_node: vec![1, 0, 1, 1, 1, 1, 0, 0],
                duplicate_deliveries: 0,
                collisions: 0,
                latency_p50_ms: Some(480),
                latency_p95_ms: Some(480),
                latency_max_ms: Some(480),
                airtime_ms: 2180,
                horizon_ms: 2504,
                channel_util_permille: 108,
                events: 25,
                truncated: false,
            },
        }
    );
}

#[test]
fn harness_mesh8_loss_delay_is_deterministic() {
    let spec = ScaleSpec::mesh(8, 7).with_loss_delay(10, 25);
    assert_eq!(run_scale(spec).expect("a"), run_scale(spec).expect("b"));
}

#[test]
fn always_connected_pair_metrics() {
    let spec = pair_spec();
    let a = run_scale(spec).expect("a");
    let b = run_scale(spec).expect("b");
    assert_eq!(a, b);
    assert_eq!(
        a,
        ScaleOutcome {
            flood_id: PacketId::new(270336).expect("id"),
            metrics: Metrics {
                n: 2,
                seed: 1,
                radius: 200,
                loss_percent: 0,
                delay_ms: 0,
                hop_limit: 3,
                links: 1,
                mean_degree_milli: 1000,
                component: 2,
                delivered: 1,
                delivery_numer: 1,
                delivery_denom: 1,
                hop_ball: 1,
                hop_ball_delivered: 1,
                hop_delivery_numer: 1,
                hop_delivery_denom: 1,
                miss_out_of_range: 0,
                miss_collision: 0,
                miss_loss: 0,
                miss_no_offer: 0,
                miss_silent: 0,
                beyond_hop_delivered: 0,
                flood_tx_total: 2,
                flood_tx_per_node: vec![1, 1],
                duplicate_deliveries: 0,
                collisions: 0,
                latency_p50_ms: Some(480),
                latency_p95_ms: Some(480),
                latency_max_ms: Some(480),
                airtime_ms: 872,
                horizon_ms: 2284,
                channel_util_permille: 190,
                events: 4,
                truncated: false,
            },
        }
    );
}

#[test]
#[ignore = "large-N scale matrix; run mesh-sim-scale or cargo test -p mesh-sim -- --ignored"]
fn scale_matrix_is_deterministic() {
    for n in [25usize, 50, 100, 200] {
        for seed in [1u32, 7, 99] {
            for (loss, delay) in [(0u8, 0u64), (10, 25)] {
                let spec = ScaleSpec::mesh(n, seed).with_loss_delay(loss, delay);
                let a = run_scale(spec).unwrap_or_else(|_| panic!("a n={n} seed={seed}"));
                let b = run_scale(spec).unwrap_or_else(|_| panic!("b n={n} seed={seed}"));
                assert_eq!(a, b, "n={n} seed={seed} loss={loss} delay={delay}");
            }
        }
    }
}
