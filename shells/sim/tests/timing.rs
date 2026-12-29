// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{Destination, Hops, Instant, NodeNum, Sim, Snr, decode_text};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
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
