use mesh_sim::{Data, Destination, Hops, Instant, NodeNum, PortNum, Sim, Snr, decode_text};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

#[test]
fn two_node_direct_encrypted_longfast_text() {
    let mut sim = Sim::new(0x4D45_5348);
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
        b"hello",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(5_000));
    let got: Vec<_> = sim.deliveries_for(b).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(decode_text(&got[0].plaintext), Some(b"hello".as_slice()));
    let data = Data::decode(&got[0].plaintext).expect("data");
    assert_eq!(data.portnum, PortNum::TEXT_MESSAGE_APP);
    assert_eq!(data.bitfield, Some(0));
    assert_eq!(got[0].header.from, a);
    assert_eq!(got[0].header.channel.as_u8(), 8);
}

#[test]
fn three_node_chain_decrements_hop_limit_and_sets_relay_node() {
    let mut sim = Sim::new(0xC0FF_EE00);
    let a = n(0x11);
    let b = n(0x22);
    let c = n(0x33);
    let ia = sim.add_node(a, 11, &[1]).expect("a");
    let ib = sim.add_node(b, 22, &[1]).expect("b");
    let ic = sim.add_node(c, 33, &[1]).expect("c");
    sim.link(ia, ib, Snr::from_db(-8), 0, 0);
    sim.link(ib, ic, Snr::from_db(-8), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"ping",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(20_000));

    let got: Vec<_> = sim.deliveries_for(c).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(decode_text(&got[0].plaintext), Some(b"ping".as_slice()));
    assert_eq!(got[0].header.from, a);
    assert_eq!(got[0].header.hop_start, Hops::DEFAULT);
    assert_eq!(got[0].header.hop_limit.as_u8(), Hops::DEFAULT.as_u8() - 1);
    assert_eq!(got[0].header.relay_node, Some(b.relay_byte()));

    let b_tx = sim.txs.iter().find(|t| t.sender == b).expect("b relayed");
    assert_eq!(b_tx.header.from, a);
    assert_eq!(b_tx.header.hop_limit.as_u8(), Hops::DEFAULT.as_u8() - 1);
    assert_eq!(b_tx.header.relay_node, Some(b.relay_byte()));
}

#[test]
fn four_node_diamond_suppresses_duplicates_and_bounds_tx() {
    let mut sim = Sim::new(0xD1A0_0001);
    let a = n(0xA1);
    let b = n(0xB1);
    let c = n(0xC1);
    let d = n(0xD1);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    let ic = sim.add_node(c, 3, &[1]).expect("c");
    let id = sim.add_node(d, 4, &[1]).expect("d");
    sim.link(ia, ib, Snr::from_db(-12), 0, 0);
    sim.link(ia, ic, Snr::from_db(4), 0, 0);
    sim.link(ib, id, Snr::from_db(-6), 0, 0);
    sim.link(ic, id, Snr::from_db(-6), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"storm",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(30_000));

    let got: Vec<_> = sim.deliveries_for(d).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(decode_text(&got[0].plaintext), Some(b"storm".as_slice()));
    assert!(
        sim.tx_count() <= 8,
        "broadcast storm: {} txs",
        sim.tx_count()
    );
    assert!(sim.tx_count() >= 2, "expected origin plus relays");
}

#[test]
fn hop_limit_zero_does_not_relay() {
    let mut sim = Sim::new(7);
    let a = n(0x01);
    let b = n(0x02);
    let c = n(0x03);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    let ic = sim.add_node(c, 33, &[1]).expect("c");
    sim.link(ia, ib, Snr::from_db(0), 0, 0);
    sim.link(ib, ic, Snr::from_db(0), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"local",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(5_000));
    assert_eq!(sim.deliveries_for(b).count(), 1);
    assert_eq!(sim.deliveries_for(c).count(), 0);
    assert_eq!(sim.txs.iter().filter(|t| t.sender == b).count(), 0);
}

#[test]
fn wrong_psk_is_rejected() {
    let mut sim = Sim::new(9);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[2]).expect("b");
    sim.link(ia, ib, Snr::from_db(8), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::DEFAULT,
        b"secret",
    )
    .expect("send");
    sim.run_until(Instant::from_millis(5_000));
    for d in sim.deliveries_for(b) {
        assert_ne!(decode_text(&d.plaintext), Some(b"secret".as_slice()));
    }
    assert_eq!(sim.deliveries_for(b).count(), 0);
}

#[test]
fn corrupted_and_truncated_frames_are_dropped() {
    let mut sim = Sim::new(11);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(0), 0, 0);
    sim.inject_rx(ib, Instant::ZERO, &[], Snr::from_db(0));
    sim.inject_rx(ib, Instant::ZERO, &[0u8; 7], Snr::from_db(0));
    sim.inject_rx(ib, Instant::ZERO, &[0xFFu8; 16], Snr::from_db(0));
    let mut truncated = [0u8; 20];
    truncated[4] = 1;
    sim.inject_rx(ib, Instant::ZERO, &truncated, Snr::from_db(0));
    sim.run_until(Instant::from_millis(1_000));
    assert!(sim.deliveries_for(b).next().is_none());
    let _ = ia;
}

#[test]
fn one_seed_gives_one_history() {
    fn run(seed: u32) -> Vec<(u32, u32, u32, u8)> {
        let mut sim = Sim::new(seed);
        let a = n(0x0A);
        let b = n(0x0B);
        let c = n(0x0C);
        let ia = sim.add_node(a, seed ^ 1, &[1]).expect("a");
        let ib = sim.add_node(b, seed ^ 2, &[1]).expect("b");
        let ic = sim.add_node(c, seed ^ 3, &[1]).expect("c");
        sim.link(ia, ib, Snr::from_db(-4), 0, 0);
        sim.link(ib, ic, Snr::from_db(-4), 0, 0);
        sim.send_text(
            ia,
            Instant::ZERO,
            Destination::BROADCAST,
            Hops::DEFAULT,
            b"det",
        )
        .expect("send");
        sim.run_until(Instant::from_millis(20_000));
        sim.txs
            .iter()
            .map(|t| {
                (
                    t.sender.get(),
                    t.header.from.get(),
                    mesh_sim::PacketId::to_wire(t.header.id),
                    t.header.hop_limit.as_u8(),
                )
            })
            .collect()
    }
    assert_eq!(run(0x1111_2222), run(0x1111_2222));
    assert_ne!(run(0x1111_2222), run(0x3333_4444));
}
