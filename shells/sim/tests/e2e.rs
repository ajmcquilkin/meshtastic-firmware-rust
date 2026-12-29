// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_sim::{
    ChannelHash, Data, Destination, Frame, Header, Hops, Instant, NodeNum, PacketId, PortNum,
    RelayByte, Sim, Snr, decode_text,
};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn text_for(sim: &mesh_sim::Sim, num: NodeNum) -> impl Iterator<Item = &mesh_sim::LoggedDelivery> {
    sim.deliveries_for(num)
        .filter(|d| decode_text(&d.plaintext).is_some())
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
    let got: Vec<_> = text_for(&sim, b).collect();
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

    let got: Vec<_> = text_for(&sim, c).collect();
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
    let pkt = sim
        .send_text(
            ia,
            Instant::ZERO,
            Destination::BROADCAST,
            Hops::DEFAULT,
            b"storm",
        )
        .expect("send");
    sim.run_until(Instant::from_millis(30_000));

    let got: Vec<_> = text_for(&sim, d).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(decode_text(&got[0].plaintext), Some(b"storm".as_slice()));
    let text_tx = sim.txs.iter().filter(|t| t.header.id == Some(pkt)).count();
    assert!(text_tx <= 8, "broadcast storm: {text_tx} text txs");
    assert!(text_tx >= 2, "expected origin plus relays");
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
    let id = sim
        .send_text(
            ia,
            Instant::ZERO,
            Destination::BROADCAST,
            Hops::ZERO,
            b"local",
        )
        .expect("send");
    sim.run_until(Instant::from_millis(5_000));
    assert_eq!(text_for(&sim, b).count(), 1);
    assert_eq!(text_for(&sim, c).count(), 0);
    assert_eq!(
        sim.txs
            .iter()
            .filter(|t| t.sender == b && t.header.id == Some(id))
            .count(),
        0
    );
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
fn hidden_node_cannot_hear_across_the_gap() {
    let mut sim = Sim::new(0x0ADD_0001);
    let a = n(0xA0);
    let b = n(0xB0);
    let c = n(0xC0);
    let ia = sim.add_node(a, 10, &[1]).expect("a");
    let ib = sim.add_node(b, 20, &[1]).expect("b");
    let ic = sim.add_node(c, 30, &[1]).expect("c");
    sim.link(ia, ib, Snr::from_db(0), 0, 0);
    sim.link(ib, ic, Snr::from_db(0), 0, 0);
    sim.send_text(
        ia,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"from-a",
    )
    .expect("a");
    sim.send_text(
        ic,
        Instant::ZERO,
        Destination::BROADCAST,
        Hops::ZERO,
        b"from-c",
    )
    .expect("c");
    sim.run_until(Instant::from_millis(10_000));
    assert_eq!(text_for(&sim, c).count(), 0);
    assert_eq!(text_for(&sim, a).count(), 0);
    assert!(text_for(&sim, b).count() <= 2);
}

fn inject_next_hop(from: NodeNum, next_hop: Option<RelayByte>, id: u32) -> Option<Frame> {
    Frame::new(
        &Header {
            to: Destination::BROADCAST,
            from,
            id: PacketId::new(id),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop,
            relay_node: None,
        },
        b"\xffopaque",
    )
    .ok()
}

#[test]
fn next_hop_named_other_is_not_forwarded() {
    #[derive(Debug, PartialEq, Eq)]
    struct Want {
        b_tx: usize,
        tx_next_hop: Option<Option<RelayByte>>,
    }
    struct Case {
        name: &'static str,
        next_hop: Option<RelayByte>,
        want: Want,
    }
    let b = n(0xB2);
    let c = n(0xC3);
    let cases = [
        Case {
            name: "flood",
            next_hop: None,
            want: Want {
                b_tx: 1,
                tx_next_hop: Some(None),
            },
        },
        Case {
            name: "named_b",
            next_hop: Some(b.relay_byte()),
            want: Want {
                b_tx: 1,
                tx_next_hop: Some(None),
            },
        },
        Case {
            name: "named_c",
            next_hop: Some(c.relay_byte()),
            want: Want {
                b_tx: 0,
                tx_next_hop: None,
            },
        },
    ];
    for case in cases {
        let mut sim = Sim::new(0x4E48_0001);
        let a = n(0xA1);
        let ia = sim.add_node(a, 1, &[1]).expect("a");
        let ib = sim.add_node(b, 2, &[1]).expect("b");
        let ic = sim.add_node(c, 3, &[1]).expect("c");
        sim.link(ia, ib, Snr::from_db(0), 0, 0);
        sim.link(ib, ic, Snr::from_db(0), 0, 0);
        let frame = inject_next_hop(a, case.next_hop, 7).expect("frame");
        sim.inject_rx(ib, Instant::ZERO, frame.as_bytes(), Snr::from_db(-8));
        sim.run_until(Instant::from_millis(10_000));
        let b_relays: Vec<_> = sim
            .txs
            .iter()
            .filter(|t| t.sender == b && t.header.id == PacketId::new(7))
            .map(|t| t.header.next_hop)
            .collect();
        let actual = Want {
            b_tx: b_relays.len(),
            tx_next_hop: b_relays.first().copied(),
        };
        assert_eq!(actual, case.want, "case: {}", case.name);
        let _ = (ia, ic);
    }
}

#[test]
fn opaque_history_is_not_a_32_entry_table() {
    let mut sim = Sim::new(0x4849_5354);
    let a = n(0xA1);
    let b = n(0xB2);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(0), 0, 0);
    let first = Frame::new(
        &Header {
            to: Destination::BROADCAST,
            from: a,
            id: PacketId::new(1),
            hop_limit: Hops::new(2).expect("hop"),
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        },
        b"\xffopaque",
    )
    .expect("first");
    sim.inject_rx(ib, Instant::ZERO, first.as_bytes(), Snr::from_db(-8));
    sim.run_until(Instant::from_millis(5_000));
    let tx_after_first = sim
        .txs
        .iter()
        .filter(|t| t.sender == b && t.header.id == PacketId::new(1))
        .count();
    assert_eq!(tx_after_first, 1);
    let later = Instant::from_millis(5_000);
    for i in 2..=40 {
        let id = u32::try_from(i).expect("id");
        let f = Frame::new(
            &Header {
                to: Destination::BROADCAST,
                from: a,
                id: PacketId::new(id),
                hop_limit: Hops::ZERO,
                hop_start: Hops::ZERO,
                want_ack: false,
                via_mqtt: false,
                channel: ChannelHash::new(8),
                next_hop: None,
                relay_node: None,
            },
            b"\xffopaque",
        )
        .expect("later");
        sim.inject_rx(ib, later, f.as_bytes(), Snr::from_db(-8));
    }
    sim.inject_rx(ib, later, first.as_bytes(), Snr::from_db(-8));
    sim.run_until(Instant::from_millis(15_000));
    let first_tx = sim
        .txs
        .iter()
        .filter(|t| t.sender == b && t.header.id == PacketId::new(1))
        .count();
    assert_eq!(first_tx, 1);
}

#[test]
fn relay_cancel_and_named_next_hop() {
    #[derive(Debug, PartialEq, Eq)]
    struct Want {
        b_tx: usize,
    }
    struct Case {
        name: &'static str,
        next_hop: Option<RelayByte>,
        inject_dupe: bool,
        want: Want,
    }
    let b = n(0xB2);
    let other = RelayByte::from_wire(0xAA).expect("other");
    let cases = [
        Case {
            name: "flood_dupe_cancels_opaque",
            next_hop: None,
            inject_dupe: true,
            want: Want { b_tx: 0 },
        },
        Case {
            name: "named_b_survives_dupe",
            next_hop: Some(b.relay_byte()),
            inject_dupe: true,
            want: Want { b_tx: 1 },
        },
        Case {
            name: "flood_no_dupe_relays",
            next_hop: None,
            inject_dupe: false,
            want: Want { b_tx: 1 },
        },
    ];
    for case in cases {
        let mut sim = Sim::new(0x4341_4E43);
        let a = n(0xA1);
        let ia = sim.add_node(a, 1, &[1]).expect("a");
        let ib = sim.add_node(b, 2, &[1]).expect("b");
        sim.link(ia, ib, Snr::from_db(0), 0, 0);
        let first = inject_next_hop(a, case.next_hop, 9).expect("frame");
        sim.inject_rx(ib, Instant::ZERO, first.as_bytes(), Snr::from_db(-8));
        if case.inject_dupe {
            let mut dupe = first;
            let _ = dupe.relay_mutate(other, None);
            sim.inject_rx(
                ib,
                Instant::from_millis(10),
                dupe.as_bytes(),
                Snr::from_db(0),
            );
        }
        sim.run_until(Instant::from_millis(10_000));
        let b_tx = sim
            .txs
            .iter()
            .filter(|t| t.sender == b && t.header.id == PacketId::new(9))
            .count();
        assert_eq!(Want { b_tx }, case.want, "case: {}", case.name);
        let _ = ia;
    }
}
