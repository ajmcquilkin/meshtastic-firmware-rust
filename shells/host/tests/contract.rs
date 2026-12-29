// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_host::clock::TokioClock;
use mesh_node::{Delivery, Header, NodeNum, PacketId};
use mesh_shell_shared::contract::{
    assert_client_accepts_delivery, assert_client_records_result, assert_clock_contract,
    assert_radio_cancel_safety,
};
use mesh_wire::{ChannelHash, Destination, Frame, Hops};

struct ProbeClient {
    last: Option<Result<PacketId, mesh_node::SendError>>,
    got: bool,
}

impl mesh_shell_shared::ClientInterface for ProbeClient {
    async fn next_request(&mut self) -> mesh_node::Outgoing<'_> {
        core::future::pending().await
    }

    fn on_request_result(&mut self, result: Result<PacketId, mesh_node::SendError>) {
        self.last = Some(result);
    }

    fn deliver(&mut self, _delivery: Delivery<'_>) {
        self.got = true;
    }
}

fn sample_frame() -> Option<Frame> {
    let header = Header {
        to: Destination::BROADCAST,
        from: NodeNum::new(2)?,
        id: PacketId::new(1),
        hop_limit: Hops::DEFAULT,
        hop_start: Hops::DEFAULT,
        want_ack: false,
        via_mqtt: false,
        channel: ChannelHash::new(8),
        next_hop: None,
        relay_node: None,
    };
    Frame::new(&header, b"x").ok()
}

#[test]
fn host_clock_matches_shared_contract() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("rt");
    rt.block_on(async {
        let clock = TokioClock::new();
        assert_clock_contract(&clock).await.expect("clock");
    });
}

#[test]
fn host_client_matches_shared_contract() {
    let mut client = ProbeClient {
        last: None,
        got: false,
    };
    assert_client_records_result(&mut client, Ok(PacketId::ONE)).expect("result");
    let frame = sample_frame().expect("frame");
    assert_client_accepts_delivery(
        &mut client,
        Delivery {
            header: frame.header().expect("header"),
            plaintext: b"x",
        },
    )
    .expect("deliver");
    assert!(client.got);
    assert_eq!(client.last, Some(Ok(PacketId::ONE)));
}

#[test]
fn host_radio_cancel_safety_contract() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("rt");
    rt.block_on(async {
        let mut radio = mesh_host::radio::UdpVirtualRadio::bind(
            "127.0.0.1:0".parse().expect("bind"),
            Vec::new(),
            Vec::new(),
            NodeNum::new(10).expect("n"),
            mesh_router::Snr::from_db(0),
        )
        .await
        .expect("radio");
        assert_radio_cancel_safety(&mut radio)
            .await
            .expect("cancel");
    });
}
