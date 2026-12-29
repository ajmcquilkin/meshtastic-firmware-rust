// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_data::{
    ClientPacket, Data, Owner, PortNum, RoutingError, decode_routing, decode_user_public_key,
    encode_to_radio_packet,
};
use mesh_node::{
    ACK_RETRIES, Effect, Event, Instant, Leg, Modem, NODEINFO_INTERVAL_MS, Node, NodeNum,
    NodeStore, NoopCipher, Outgoing, PacketId, RamNodeStore, SendError, Signal, Snr, TX_QUEUE,
    TxReport,
};
use mesh_shell_shared::control::{Command, from_to_radio};
use mesh_wire::{ChannelHash, Destination, Frame, Header, Hops};

struct Seq(u32);
impl mesh_node::Rng for Seq {
    fn next_u32(&mut self) -> u32 {
        let v = self.0;
        self.0 = self.0.wrapping_add(1);
        v
    }
}

fn node(n: u32) -> Node<NoopCipher, RamNodeStore<16>, Seq> {
    let num = NodeNum::new(n).unwrap_or(NodeNum::ONE);
    Node::new(
        num,
        Modem::LONG_FAST,
        NoopCipher,
        RamNodeStore::new(),
        Seq(0xB0B0_0000),
    )
}

fn take_tx(n: &mut Node<NoopCipher, RamNodeStore<16>, Seq>, now: Instant) -> Option<Frame> {
    let effect = match n.step(now, Event::Tick) {
        Some(Effect::Cad) => n.step(now, Event::CadDone { busy: false }),
        other => other,
    };
    match effect {
        Some(Effect::Transmit(frame)) => {
            let frame = *frame;
            let _ = n.step(now, Event::TxReport(TxReport::lora_only(Leg::Sent)));
            Some(frame)
        }
        _ => None,
    }
}

#[test]
fn host_toradio_packet_send_stamps_from_id_hop_airtime() {
    let pkt = ClientPacket {
        to: 0x0B,
        channel: 0,
        id: 0,
        hop_limit: 9,
        want_ack: true,
        data: Data {
            portnum: PortNum::TEXT_MESSAGE_APP,
            payload: b"raw",
            bitfield: Some(2),
            ..Data::default()
        },
    };
    let mut buf = [0u8; 256];
    let n = encode_to_radio_packet(pkt, &mut buf).unwrap();
    match from_to_radio(mesh_data::decode_to_radio(buf.get(..n).unwrap()).unwrap()).unwrap() {
        Command::SendPacket(got) => {
            assert_eq!(got.to, 0x0B);
            assert_eq!(got.id, 0);
            assert_eq!(got.hop_limit, 9);
            assert!(got.want_ack);
            assert_eq!(got.data.payload, b"raw");
        }
        other => panic!("{other:?}"),
    }

    let mut n = node(10);
    n.set_max_hop_limit(Hops::new(2).unwrap());
    let given = PacketId::new(0x2222_0001).unwrap();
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
    assert_eq!(n.send(Instant::ZERO, &msg).unwrap(), given);
    let wake = n.next_wake().unwrap();
    let frame = take_tx(&mut n, wake).unwrap();
    let h = frame.header().unwrap();
    assert_eq!(h.from, n.num());
    assert_eq!(h.id, Some(given));
    assert_eq!(h.hop_limit.as_u8(), 2);

    n.note_airtime(Instant::from_millis(10), 10_000);
    assert_eq!(
        n.send(
            Instant::from_millis(10),
            &Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"x")
        ),
        Err(SendError::Airtime)
    );

    let mut q = node(11);
    let fill = Outgoing::text(Destination::BROADCAST, Hops::DEFAULT, b"q");
    for _ in 0..TX_QUEUE {
        q.send(Instant::ZERO, &fill).unwrap();
    }
    assert_eq!(q.send(Instant::ZERO, &fill), Err(SendError::QueueFull));
}

#[test]
fn host_routing_ack_retries_implicit_and_max_retransmit() {
    let mut n = node(10);
    let peer = NodeNum::new(3).unwrap();
    n.store_mut().record_mut(peer);
    let header = Header {
        to: Destination::from(n.num()),
        from: peer,
        id: PacketId::new(0x55),
        hop_limit: Hops::DEFAULT,
        hop_start: Hops::DEFAULT,
        want_ack: true,
        via_mqtt: false,
        channel: ChannelHash::new(0),
        next_hop: None,
        relay_node: None,
    };
    let data = Data {
        portnum: PortNum::TEXT_MESSAGE_APP,
        payload: b"hi",
        bitfield: Some(2),
        ..Data::default()
    };
    let mut buf = [0u8; 64];
    let dn = data.encode(&mut buf).unwrap();
    let frame = Frame::new(&header, buf.get(..dn).unwrap()).unwrap();
    match n.step(
        Instant::ZERO,
        Event::Received {
            bytes: frame.as_bytes(),
            signal: Signal::from_snr(Snr::from_db(0)),
        },
    ) {
        Some(Effect::Received(rx)) => assert_eq!(rx.header.to, Destination::from(n.num())),
        other => panic!("{other:?}"),
    }
    let wake = n.next_wake().unwrap();
    let ack = take_tx(&mut n, wake).unwrap();
    let data = Data::decode(ack.payload()).unwrap();
    assert_eq!(data.portnum, PortNum::ROUTING_APP);
    assert_eq!(data.request_id, 0x55);
    assert_eq!(decode_routing(data.payload).unwrap(), RoutingError::None);

    let mut n = node(10);
    let dest = Destination::from(peer);
    let id = n
        .send(
            Instant::ZERO,
            &Outgoing {
                dest,
                hop_limit: Hops::DEFAULT,
                want_ack: true,
                channel: 0,
                id: None,
                data: Data {
                    portnum: PortNum::TEXT_MESSAGE_APP,
                    payload: b"ack-me",
                    bitfield: Some(2),
                    ..Data::default()
                },
            },
        )
        .unwrap();
    let mut txs = 0u8;
    let mut nak = false;
    for _ in 0..16 {
        let Some(wake) = n.next_wake() else {
            break;
        };
        let effect = match n.step(wake, Event::Tick) {
            Some(Effect::Cad) => n.step(wake, Event::CadDone { busy: false }),
            other => other,
        };
        match effect {
            Some(Effect::Transmit(frame)) => {
                assert_eq!(frame.header().unwrap().id, Some(id));
                txs = txs.saturating_add(1);
                let _ = n.step(wake, Event::TxReport(TxReport::lora_only(Leg::Sent)));
            }
            Some(Effect::Received(rx)) => {
                let data = Data::decode(rx.payload).unwrap();
                assert_eq!(
                    decode_routing(data.payload).unwrap(),
                    RoutingError::MaxRetransmit
                );
                nak = true;
                break;
            }
            Some(Effect::Cad) | None => {}
        }
    }
    assert_eq!(txs, ACK_RETRIES.saturating_add(1));
    assert!(nak);

    let mut n = node(10);
    let id = n
        .send(
            Instant::ZERO,
            &Outgoing {
                dest: Destination::BROADCAST,
                hop_limit: Hops::DEFAULT,
                want_ack: true,
                channel: 0,
                id: None,
                data: Data {
                    portnum: PortNum::TEXT_MESSAGE_APP,
                    payload: b"bc",
                    bitfield: Some(2),
                    ..Data::default()
                },
            },
        )
        .unwrap();
    let wake = n.next_wake().unwrap();
    let orig = take_tx(&mut n, wake).unwrap();
    let mut header = orig.header().unwrap();
    header.hop_limit = Hops::new(header.hop_limit.as_u8().saturating_sub(1)).unwrap();
    header.relay_node = NodeNum::new(3).map(|p| p.relay_byte());
    let relayed = Frame::new(&header, orig.payload()).unwrap();
    match n.step(
        Instant::from_millis(50),
        Event::Received {
            bytes: relayed.as_bytes(),
            signal: Signal::from_snr(Snr::from_db(0)),
        },
    ) {
        Some(Effect::Received(rx)) => {
            let data = Data::decode(rx.payload).unwrap();
            assert_eq!(data.request_id, id.get());
            assert_eq!(decode_routing(data.payload).unwrap(), RoutingError::None);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn host_nodeinfo_boot_periodic_unknown_without_client() {
    let mut n = node(10);
    let owner = Owner::from_bytes(b"ab", b"Ada", &[0x42; 32]).unwrap();
    n.set_owner(owner);
    n.boot(Instant::ZERO);
    let wake = n.next_wake().unwrap();
    let tx = take_tx(&mut n, wake).unwrap();
    let data = Data::decode(tx.payload()).unwrap();
    assert_eq!(data.portnum, PortNum::NODEINFO_APP);
    assert_eq!(decode_user_public_key(data.payload).unwrap(), [0x42; 32]);

    let _ = n.step(Instant::from_millis(NODEINFO_INTERVAL_MS), Event::Tick);
    let wake = n.next_wake().unwrap();
    let tx = take_tx(&mut n, wake).unwrap();
    assert_eq!(
        Data::decode(tx.payload()).unwrap().portnum,
        PortNum::NODEINFO_APP
    );

    let mut n = node(10);
    let header = Header {
        to: Destination::BROADCAST,
        from: NodeNum::new(3).unwrap(),
        id: PacketId::new(9),
        hop_limit: Hops::DEFAULT,
        hop_start: Hops::DEFAULT,
        want_ack: false,
        via_mqtt: false,
        channel: ChannelHash::new(0),
        next_hop: None,
        relay_node: None,
    };
    let data = Data {
        portnum: PortNum::TEXT_MESSAGE_APP,
        payload: b"hi",
        bitfield: Some(0),
        ..Data::default()
    };
    let mut buf = [0u8; 64];
    let dn = data.encode(&mut buf).unwrap();
    let frame = Frame::new(&header, buf.get(..dn).unwrap()).unwrap();
    let _ = n.step(
        Instant::ZERO,
        Event::Received {
            bytes: frame.as_bytes(),
            signal: Signal::from_snr(Snr::from_db(0)),
        },
    );
    let mut found = false;
    for _ in 0..8 {
        let Some(wake) = n.next_wake() else {
            break;
        };
        let Some(tx) = take_tx(&mut n, wake) else {
            break;
        };
        if Data::decode(tx.payload())
            .ok()
            .is_some_and(|d| d.portnum == PortNum::NODEINFO_APP)
        {
            found = true;
            break;
        }
    }
    assert!(found);
}
