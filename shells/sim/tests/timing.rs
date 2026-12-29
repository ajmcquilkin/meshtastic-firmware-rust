// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_sim::{Destination, Hops, Instant, NodeNum, Sim, Snr, decode_text};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

#[test]
fn busy_channel_requeues_then_sends() {
    let mut sim = Sim::new(0xCAD0_0001);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(6), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"hold",
    )
    .expect("a");
    sim.send_text(
        ib,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"wait",
    )
    .expect("b");
    sim.run_until(Instant::from_millis(20_000));
    assert!(
        sim.txs.iter().any(|t| t.sender == b),
        "busy CAD must requeue, not drop"
    );
    assert_eq!(
        sim.deliveries_for(a)
            .filter(|d| decode_text(&d.plaintext).is_some())
            .count(),
        1
    );
}

#[test]
fn lost_packet_is_not_delivered() {
    let mut sim = Sim::new(0x1055_0001);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(8), 100, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"gone",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(10_000));
    assert!(sim.tx_count() >= 1, "origin still transmits");
    for d in sim.deliveries_for(b) {
        assert_ne!(decode_text(&d.plaintext), Some(b"gone".as_slice()));
    }
}

#[test]
fn airtime_records_are_pruned_after_tx_ends() {
    let mut sim = Sim::new(0xA18_0001);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(6), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"air",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(30_000));
    assert_eq!(sim.air_records(), 0);
}

#[test]
fn stale_wake_does_not_prevent_due_tx() {
    let mut sim = Sim::new(0x51A1_0001);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(6), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"due",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(15_000));
    assert_eq!(
        sim.deliveries_for(b)
            .filter(|d| decode_text(&d.plaintext).is_some())
            .count(),
        1
    );
}
