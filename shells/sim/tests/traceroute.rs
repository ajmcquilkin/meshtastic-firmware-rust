// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use mesh_sim::{
    Data, Destination, Hops, Instant, NodeNum, Outgoing, PortNum, RouteDiscovery, Sim, Snr,
};

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

#[test]
fn chain_relay_inserts_node_and_snr_into_traceroute() {
    let mut sim = Sim::new(0x7ACE_0001);
    let a = n(0x11);
    let b = n(0x22);
    let c = n(0x33);
    let ia = sim.add_node(a, 11, &[1]).expect("a");
    let ib = sim.add_node(b, 22, &[1]).expect("b");
    let ic = sim.add_node(c, 33, &[1]).expect("c");
    let ab = Snr::from_db(6);
    sim.link(ia, ib, ab, 0, 0);
    sim.link(ib, ic, Snr::from_db(5), 0, 0);
    let msg = Outgoing {
        dest: Destination::from(c),
        hop_limit: Hops::DEFAULT,
        want_ack: false,
        channel: 0,
        id: None,
        data: Data {
            portnum: PortNum::TRACEROUTE_APP,
            payload: &[],
            bitfield: Some(0),
            ..Data::default()
        },
    };
    sim.send(ia, Instant::ZERO, &msg).expect("send");
    sim.run_until(Instant::from_millis(20_000));

    let got: Vec<_> = sim
        .deliveries_for(c)
        .filter(|d| {
            Data::decode(&d.plaintext).is_ok_and(|data| data.portnum == PortNum::TRACEROUTE_APP)
        })
        .cloned()
        .collect();
    assert_eq!(got.len(), 1, "{got:?}");
    let data = Data::decode(&got[0].plaintext).expect("data");
    let rd = RouteDiscovery::decode(data.payload).expect("rd");
    let mut want = RouteDiscovery::default();
    want.apply_relay_hop(b.get(), ab.quarter_db(), Some(0), true);
    assert_eq!(rd, want);
    assert_eq!(got[0].header.from, a);
    assert_eq!(got[0].header.relay_node, Some(b.relay_byte()));
    assert_eq!(
        got[0].header.hop_limit.as_u8(),
        Hops::DEFAULT.as_u8().saturating_sub(1)
    );
}
