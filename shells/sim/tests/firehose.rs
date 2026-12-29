// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_data::{
    Addressing, Data, FirehoseMode, FrameDecoder, FrameKind, OfflineFifo, PortNum, START1, START2,
    START2_MESHR, encode_frame, encode_frame_kind, encode_meshrs_from_radio, encode_meshrs_heard,
    encode_stock_packet,
};
use mesh_data::{
    MESHRS_VERSION, MeshrsFromRadio, MeshrsToRadio, decode_meshrs_to_radio, encode_meshrs_to_radio,
};
use mesh_node::{
    Effect, Event, Header, Instant, Modem, Node, NodeNum, NoopCipher, RamNodeStore, Signal, Snr,
};
use mesh_sim::XorShift32;
use mesh_wire::{ChannelHash, Destination, Frame, Hops, PacketId, RelayByte};

#[cfg(test)]
fn node(n: u32) -> Node<NoopCipher, RamNodeStore<16>, XorShift32> {
    let num = NodeNum::new(n).unwrap();
    Node::new(
        num,
        Modem::LONG_FAST,
        NoopCipher,
        RamNodeStore::new(),
        XorShift32::new(1),
    )
}

#[cfg(test)]
fn text_frame(from: u32, to: Destination, id: u32, relay: Option<RelayByte>) -> Frame {
    let header = Header {
        to,
        from: NodeNum::new(from).unwrap(),
        id: PacketId::new(id),
        hop_limit: Hops::DEFAULT,
        hop_start: Hops::DEFAULT,
        want_ack: false,
        via_mqtt: false,
        channel: ChannelHash::new(0),
        next_hop: None,
        relay_node: relay,
    };
    let data = Data {
        portnum: PortNum::TEXT_MESSAGE_APP,
        payload: b"hi",
        bitfield: Some(0),
        ..Data::default()
    };
    let mut buf = [0u8; 64];
    let n = data.encode(&mut buf).unwrap();
    Frame::new(&header, buf.get(..n).unwrap()).unwrap()
}

#[cfg(test)]
fn classify(
    n: &mut Node<NoopCipher, RamNodeStore<16>, XorShift32>,
    frame: &Frame,
) -> mesh_data::HeardSlot {
    match n.step(
        Instant::ZERO,
        Event::Received {
            bytes: frame.as_bytes(),
            signal: Signal {
                snr: Snr::from_quarter_db(16),
                rssi_dbm: -64,
            },
        },
    ) {
        Some(Effect::Received(rx)) => rx.to_slot().unwrap(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn sim_classifies_and_filters_stock_vs_firehose() {
    let mut n = node(2);
    let bcast = text_frame(9, Destination::BROADCAST, 1, None);
    let b = classify(&mut n, &bcast);
    assert_eq!(b.addressing, Addressing::Broadcast);
    assert!(b.stock());
    assert!(b.firehose(FirehoseMode::ADDRESSED));

    let tous = text_frame(9, Destination::from(n.num()), 2, Some(n.num().relay_byte()));
    let t = classify(&mut n, &tous);
    assert_eq!(t.addressing, Addressing::ToUs);
    assert!(t.meta.relayed_by_us);
    assert_eq!(t.meta.rssi_dbm, -64);
    assert_eq!(t.meta.snr_quarter_db, 16);

    let overheard = text_frame(9, Destination::from(NodeNum::new(8).unwrap()), 3, None);
    let o = classify(&mut n, &overheard);
    assert_eq!(o.addressing, Addressing::Overheard);
    assert!(!o.stock());
    assert!(!o.firehose(FirehoseMode::ADDRESSED));
    assert!(o.firehose(FirehoseMode::ALL));

    let opaque = Frame::new(
        &Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(9).unwrap(),
            id: PacketId::new(4),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        },
        b"\xffopaque",
    )
    .unwrap();
    let p = classify(&mut n, &opaque);
    assert_eq!(p.addressing, Addressing::Opaque);
    assert!(!p.decrypted);
    assert_eq!(p.payload(), b"\xffopaque");
}

#[test]
fn sim_c3_vs_c4_opt_in_and_fifo_drain() {
    let mut n = node(2);
    let mut fifo = OfflineFifo::new();
    for i in 0..33u32 {
        let f = text_frame(9, Destination::BROADCAST, 10 + i, None);
        fifo.push(classify(&mut n, &f));
    }
    assert_eq!(fifo.drops(), 1);

    let mut c3 = 0usize;
    let mut c4 = 0usize;
    let mut framed = [0u8; 512];
    let mut payload = [0u8; 256];

    let hello = MeshrsToRadio::Hello {
        version: MESHRS_VERSION,
    };
    let n = encode_meshrs_to_radio(hello, &mut payload).unwrap();
    match decode_meshrs_to_radio(payload.get(..n).unwrap()).unwrap() {
        MeshrsToRadio::Hello { version } => {
            assert_eq!(version, MESHRS_VERSION);
            let dn =
                encode_meshrs_from_radio(MeshrsFromRadio::DropCount(fifo.drops()), &mut payload)
                    .unwrap();
            let flen =
                encode_frame_kind(FrameKind::Meshrs, payload.get(..dn).unwrap(), &mut framed)
                    .unwrap();
            assert_eq!(framed.get(1).copied(), Some(START2_MESHR));
            assert!(flen > 0);
        }
        other => panic!("{other:?}"),
    }

    while let Some(slot) = fifo.pop() {
        if slot.stock() {
            let n = encode_stock_packet(1, &slot, &mut payload).unwrap();
            let flen = encode_frame(payload.get(..n).unwrap(), &mut framed).unwrap();
            assert_eq!(framed.first().copied(), Some(START1));
            assert_eq!(framed.get(1).copied(), Some(START2));
            let mut dec = FrameDecoder::new();
            let mut got = None;
            for b in framed.get(..flen).unwrap() {
                got = dec.push(*b).unwrap();
            }
            assert_eq!(got.unwrap().kind, FrameKind::PhoneApi);
            c3 += 1;
        }
        if slot.firehose(FirehoseMode::ADDRESSED) {
            let n = encode_meshrs_heard(&slot, &mut payload).unwrap();
            let flen = encode_frame_kind(FrameKind::Meshrs, payload.get(..n).unwrap(), &mut framed)
                .unwrap();
            assert_eq!(framed.get(1).copied(), Some(START2_MESHR));
            c4 += 1;
            let _ = flen;
        }
    }
    assert!(c3 > 0);
    assert_eq!(c3, c4);
    assert!(fifo.is_empty());
}
