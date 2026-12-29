// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_data::{ClientPacket, Data, Owner, PortNum, decode_routing, decode_user_public_key};
use mesh_shell_shared::control::{Command, from_to_radio};
use mesh_sim::{
    ACK_RETRIES, Data as SimData, Destination, Hops, Instant, NODEINFO_INTERVAL_MS, NodeNum,
    Outgoing, PacketId, PortNum as SimPort, RoutingError, SendError, Sim, Snr, TX_QUEUE,
};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

fn want_ack(dest: Destination, hop: Hops, id: Option<PacketId>) -> Outgoing<'static> {
    Outgoing {
        dest,
        hop_limit: hop,
        want_ack: true,
        channel: 0,
        id,
        data: Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"ack-me",
            bitfield: Some(2),
            ..Data::default()
        },
    }
}

#[test]
fn sim_raw_send_stamps_from_id_hop_airtime_queue() {
    let mut sim = Sim::new(0x5050);
    let a = n(0x0A);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    sim.set_max_hop_limit(ia, Hops::new(2).expect("max"));
    let given = PacketId::new(0xAABB_0001).expect("id");
    let msg = Outgoing {
        dest: Destination::BROADCAST,
        hop_limit: Hops::MAX,
        want_ack: false,
        channel: 0,
        id: Some(given),
        data: Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"raw",
            bitfield: Some(0),
            ..Data::default()
        },
    };
    assert_eq!(sim.send(ia, Instant::ZERO, &msg).expect("id"), given);
    sim.run_until(Instant::from_millis(5_000));
    let tx = sim
        .txs
        .iter()
        .find(|t| t.header.id == Some(given))
        .expect("tx");
    assert_eq!(tx.header.from, a);
    assert_eq!(tx.header.hop_limit.as_u8(), 2);

    let assigned = sim
        .send_text(
            ia,
            Instant::from_millis(5_000),
            Destination::BROADCAST,
            Hops::DEFAULT,
            b"x",
        )
        .expect("assigned");
    assert_ne!(assigned, given);

    let pkt = ClientPacket {
        to: u32::MAX,
        channel: 0,
        id: 0,
        hop_limit: 9,
        want_ack: false,
        data: Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"via-phone",
            ..Data::default()
        },
    };
    match from_to_radio(mesh_data::ToRadio::Packet(pkt)).expect("cmd") {
        Command::SendPacket(p) => {
            assert_eq!(p.id, 0);
            assert_eq!(p.hop_limit, 9);
        }
        other => panic!("{other:?}"),
    }

    sim.note_airtime(ia, Instant::from_millis(6_000), 10_000);
    assert_eq!(
        sim.send_text(
            ia,
            Instant::from_millis(6_000),
            Destination::BROADCAST,
            Hops::DEFAULT,
            b"nope"
        ),
        Err(SendError::Airtime)
    );

    let mut full = Sim::new(2);
    let ib = full.add_node(n(0x0B), 2, &[1]).expect("b");
    let fill = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"q");
    for _ in 0..TX_QUEUE {
        full.send(ib, Instant::ZERO, &fill).expect("q");
    }
    assert_eq!(
        full.send(ib, Instant::ZERO, &fill),
        Err(SendError::QueueFull)
    );
}

#[test]
fn sim_routing_ack_on_want_ack_to_us() {
    let mut sim = Sim::new(0xAC00);
    let a = n(0x0A);
    let b = n(0x0B);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(8), 0, 0);
    let dest = Destination::from(b);
    sim.send(ia, Instant::ZERO, &want_ack(dest, Hops::DEFAULT, None))
        .expect("send");
    sim.run_until(Instant::from_millis(20_000));
    let ack = sim
        .txs
        .iter()
        .find(|t| t.sender == b && t.header.to == Destination::from(a))
        .expect("ack tx");
    assert!(!ack.header.want_ack);
    let delivered = sim
        .deliveries
        .iter()
        .find(|d| d.node == a && d.header.from == b && d.header.to == Destination::from(a))
        .expect("ack rx");
    let data = SimData::decode(&delivered.plaintext).expect("data");
    assert_eq!(data.portnum, SimPort::ROUTING_APP);
    assert_eq!(
        decode_routing(data.payload).expect("err"),
        RoutingError::None
    );
}

#[test]
fn sim_retries_implicit_ack_and_max_retransmit() {
    let mut isolated = Sim::new(0x1A11);
    let a = n(0x0A);
    let ia = isolated.add_node(a, 1, &[1]).expect("a");
    let dest = Destination::from(n(0x0B));
    let id = isolated
        .send(ia, Instant::ZERO, &want_ack(dest, Hops::DEFAULT, None))
        .expect("send");
    isolated.run_until(Instant::from_millis(60_000));
    let tries = isolated
        .txs
        .iter()
        .filter(|t| t.header.id == Some(id))
        .count();
    assert_eq!(tries, usize::from(ACK_RETRIES.saturating_add(1)));
    let nak = isolated
        .deliveries
        .iter()
        .find(|d| d.node == a)
        .expect("nak");
    let data = SimData::decode(&nak.plaintext).expect("data");
    assert_eq!(data.portnum, SimPort::ROUTING_APP);
    assert_eq!(data.request_id, id.get());
    assert_eq!(
        decode_routing(data.payload).expect("err"),
        RoutingError::MaxRetransmit
    );

    let mut sim = Sim::new(0x1B11);
    let a = n(0x11);
    let b = n(0x22);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let ib = sim.add_node(b, 2, &[1]).expect("b");
    sim.link(ia, ib, Snr::from_db(8), 0, 0);
    let id = sim
        .send(
            ia,
            Instant::ZERO,
            &want_ack(Destination::BROADCAST, Hops::DEFAULT, None),
        )
        .expect("bc");
    sim.run_until(Instant::from_millis(20_000));
    let relay = sim
        .txs
        .iter()
        .find(|t| t.sender == b && t.header.id == Some(id) && t.header.from == a)
        .expect("relay of broadcast");
    assert!(relay.header.hop_start.as_u8() > relay.header.hop_limit.as_u8());
}

#[test]
fn sim_nodeinfo_boot_periodic_unknown_without_client() {
    let mut sim = Sim::new(0x4E49);
    let a = n(0x0A);
    let ia = sim.add_node(a, 1, &[1]).expect("a");
    let owner = Owner::from_bytes(b"ab", b"Ada", &[0x42; 32]).expect("owner");
    sim.set_owner(ia, owner);
    sim.boot(ia, Instant::ZERO);
    sim.run_until(Instant::from_millis(5_000));
    let boot = sim
        .txs
        .iter()
        .find(|t| t.sender == a)
        .expect("boot nodeinfo");
    assert!(boot.header.to.is_broadcast());

    let mut unknown = Sim::new(0x4E4A);
    let ua = n(0x0A);
    let ub = n(0x0B);
    let iua = unknown.add_node(ua, 1, &[1]).expect("a");
    let iub = unknown.add_node(ub, 2, &[1]).expect("b");
    unknown.set_owner(iua, owner);
    unknown.link(iua, iub, Snr::from_db(6), 0, 0);
    unknown
        .send_text(
            iub,
            Instant::ZERO,
            Destination::BROADCAST,
            Hops::ZERO,
            b"hi",
        )
        .expect("unknown");
    unknown.run_until(Instant::from_millis(15_000));
    let info_tx = unknown
        .txs
        .iter()
        .find(|t| t.sender == ua)
        .expect("unknown nodeinfo");
    assert_eq!(info_tx.header.to, Destination::from(ub));
    assert!(!info_tx.header.to.is_broadcast());
    let heard_info = unknown.deliveries.iter().any(|d| {
        d.node == ub
            && SimData::decode(&d.plaintext).ok().is_some_and(|data| {
                data.portnum == SimPort::NODEINFO_APP
                    && decode_user_public_key(data.payload) == Ok([0x42; 32])
                    && data.want_response
            })
    });
    assert!(heard_info);

    let mut periodic = Sim::new(0x4E50);
    let ic = periodic.add_node(n(0x0C), 3, &[1]).expect("c");
    periodic.boot(ic, Instant::ZERO);
    periodic.run_until(Instant::from_millis(1_000));
    let first = periodic.tx_count();
    periodic.run_until(Instant::from_millis(
        NODEINFO_INTERVAL_MS.saturating_add(5_000),
    ));
    assert!(periodic.tx_count() > first);
}
