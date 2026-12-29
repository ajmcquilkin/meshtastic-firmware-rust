// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_data::{
    Addressing, Data, FirehoseMode, FrameDecoder, FrameKind, OfflineFifo, PortNum, START2,
    START2_MESHR, encode_frame, encode_frame_kind, encode_meshrs_heard, encode_stock_packet,
};
use mesh_node::{
    Effect, Event, Header, Instant, Modem, Node, NodeNum, NoopCipher, RamNodeStore, Rng, Signal,
    Snr,
};
use mesh_wire::{ChannelHash, Destination, Frame, Hops, PacketId};

struct Seq(u32);
impl Rng for Seq {
    fn next_u32(&mut self) -> u32 {
        let v = self.0;
        self.0 = self.0.wrapping_add(1);
        v
    }
}

#[cfg(test)]
fn node() -> Node<NoopCipher, RamNodeStore<16>, Seq> {
    let num = NodeNum::new(10).unwrap();
    Node::new(
        num,
        Modem::LONG_FAST,
        NoopCipher,
        RamNodeStore::new(),
        Seq(1),
    )
}

#[cfg(test)]
fn text_frame(from: u32, to: Destination, id: u32) -> Frame {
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
        relay_node: None,
    };
    let data = Data {
        portnum: PortNum::TEXT_MESSAGE_APP,
        payload: b"host",
        bitfield: Some(0),
        ..Data::default()
    };
    let mut buf = [0u8; 64];
    let n = data.encode(&mut buf).unwrap();
    Frame::new(&header, buf.get(..n).unwrap()).unwrap()
}

#[test]
fn host_stock_c3_byte_identical_without_hello() {
    let mut n = node();
    let frame = text_frame(3, Destination::BROADCAST, 1);
    let slot = match n.step(
        Instant::ZERO,
        Event::Received {
            bytes: frame.as_bytes(),
            signal: Signal::from_snr(Snr::from_db(0)),
        },
    ) {
        Some(Effect::Received(rx)) => {
            assert_eq!(rx.addressing, Addressing::Broadcast);
            rx.to_slot().unwrap()
        }
        other => panic!("{other:?}"),
    };
    let mut payload = [0u8; 256];
    let n = encode_stock_packet(1, &slot, &mut payload).unwrap();
    let mut a = [0u8; 260];
    let mut b = [0u8; 260];
    let na = encode_frame(payload.get(..n).unwrap(), &mut a).unwrap();
    let nb = encode_frame(payload.get(..n).unwrap(), &mut b).unwrap();
    assert_eq!(a.get(..na).unwrap(), b.get(..nb).unwrap());
    assert_eq!(a.get(1).copied(), Some(START2));
    let mut c4 = [0u8; 260];
    let n4 = encode_frame_kind(FrameKind::Meshrs, payload.get(..n).unwrap(), &mut c4).unwrap();
    assert_eq!(c4.get(1).copied(), Some(START2_MESHR));
    assert_ne!(a.get(..na).unwrap(), c4.get(..n4).unwrap());
}

#[test]
fn host_offline_fifo_overflow_and_c4_only_after_hello() {
    let mut n = node();
    let mut fifo = OfflineFifo::new();
    for i in 0..40u32 {
        let frame = text_frame(3, Destination::BROADCAST, 20 + i);
        if let Some(Effect::Received(rx)) = n.step(
            Instant::from_millis(u64::from(i)),
            Event::Received {
                bytes: frame.as_bytes(),
                signal: Signal::from_snr(Snr::from_db(1)),
            },
        ) {
            fifo.push(rx.to_slot().unwrap());
        }
    }
    assert_eq!(fifo.drops(), 8);
    let mut opted = false;
    let mut c4 = 0usize;
    while let Some(slot) = fifo.pop() {
        if opted && slot.firehose(FirehoseMode::ADDRESSED) {
            let mut payload = [0u8; 256];
            let n = encode_meshrs_heard(&slot, &mut payload).unwrap();
            let mut framed = [0u8; 260];
            let _ = encode_frame_kind(FrameKind::Meshrs, payload.get(..n).unwrap(), &mut framed)
                .unwrap();
            c4 += 1;
        }
    }
    assert_eq!(c4, 0);
    opted = true;
    let mut fifo = OfflineFifo::new();
    let frame = text_frame(3, Destination::BROADCAST, 99);
    if let Some(Effect::Received(rx)) = n.step(
        Instant::from_millis(50),
        Event::Received {
            bytes: frame.as_bytes(),
            signal: Signal::from_snr(Snr::from_db(1)),
        },
    ) {
        fifo.push(rx.to_slot().unwrap());
    }
    let slot = fifo.pop().unwrap();
    let mut payload = [0u8; 256];
    let n = encode_meshrs_heard(&slot, &mut payload).unwrap();
    let mut framed = [0u8; 260];
    let flen =
        encode_frame_kind(FrameKind::Meshrs, payload.get(..n).unwrap(), &mut framed).unwrap();
    let mut dec = FrameDecoder::new();
    let mut got = None;
    for b in framed.get(..flen).unwrap() {
        got = dec.push(*b).unwrap();
    }
    assert_eq!(got.unwrap().kind, FrameKind::Meshrs);
    assert!(opted);
    assert!(c4 == 0);
}
