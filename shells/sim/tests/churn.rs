// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{Churn, Destination, EventLogHash, Hops, Instant, NodeNum, Sim, Snr, decode_text};

const SNR: Snr = Snr::from_db(8);
const A: u32 = 0x0A;
const B: u32 = 0x0B;

fn n(v: u32) -> NodeNum {
    NodeNum::new(v).unwrap_or(NodeNum::ONE)
}

#[derive(Clone, Copy)]
enum Topo {
    DirectedAb,
    Symmetric,
}

#[derive(Clone, Copy)]
enum Step {
    Until(u64),
    SendA(&'static [u8]),
    SendB(&'static [u8]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snap {
    texts: Vec<(u32, Vec<u8>)>,
    tx_senders: Vec<(u64, u32)>,
    online: (bool, bool),
    links: Vec<(usize, usize)>,
    hash: EventLogHash,
}

fn pair(topo: Topo) -> (Sim, usize, usize) {
    let mut sim = Sim::new(0xC4_0001);
    let ia = sim.add_node(n(A), 1, &[1]).unwrap_or(0);
    let ib = sim.add_node(n(B), 2, &[1]).unwrap_or(1);
    match topo {
        Topo::DirectedAb => sim.link_directed(ia, ib, SNR, 0, 0),
        Topo::Symmetric => sim.link(ia, ib, SNR, 0, 0),
    }
    (sim, ia, ib)
}

fn send(sim: &mut Sim, i: usize, at: Instant, text: &[u8]) {
    let _ = sim.send_text(i, at, Destination::BROADCAST, Hops::ZERO, text);
}

fn snap(sim: &Sim) -> Snap {
    let texts: Vec<(u32, Vec<u8>)> = sim
        .deliveries
        .iter()
        .filter_map(|d| decode_text(&d.plaintext).map(|t| (d.node.get(), t.to_vec())))
        .collect();
    let tx_senders: Vec<(u64, u32)> = sim
        .txs
        .iter()
        .map(|t| (t.at.as_millis(), t.sender.get()))
        .collect();
    let mut links: Vec<(usize, usize)> = (0..sim.node_count())
        .flat_map(|src| {
            sim.neighbors(src)
                .iter()
                .map(move |l| (src, l.peer))
                .collect::<Vec<_>>()
        })
        .collect();
    links.sort_unstable();
    Snap {
        texts,
        tx_senders,
        online: (sim.is_online(0), sim.is_online(1)),
        links,
        hash: sim.event_log_hash(),
    }
}

fn run(topo: Topo, churn: &[(u64, Churn)], steps: &[Step]) -> Snap {
    let (mut sim, ia, ib) = pair(topo);
    for &(at, op) in churn {
        sim.schedule(Instant::from_millis(at), op);
    }
    let mut now = Instant::ZERO;
    for step in steps {
        match *step {
            Step::Until(ms) => {
                now = Instant::from_millis(ms);
                sim.run_until(now);
            }
            Step::SendA(text) => send(&mut sim, ia, now, text),
            Step::SendB(text) => send(&mut sim, ib, now, text),
        }
    }
    snap(&sim)
}

#[test]
fn directed_offline_unlink_table() {
    #[derive(Clone, Copy)]
    struct Case {
        name: &'static str,
        topo: Topo,
        churn: &'static [(u64, Churn)],
        steps: &'static [Step],
        want_texts: &'static [(u32, &'static [u8])],
        want_tx_senders: &'static [(u64, u32)],
        want_online: (bool, bool),
        want_links: &'static [(usize, usize)],
    }
    const CASES: &[Case] = &[
        Case {
            name: "asymmetric_a_hears_b_does_not",
            topo: Topo::DirectedAb,
            churn: &[],
            steps: &[Step::SendA(b"ab"), Step::SendB(b"ba"), Step::Until(10_000)],
            want_texts: &[(B, b"ab")],
            want_tx_senders: &[(44, A), (192, B), (324, B)],
            want_online: (true, true),
            want_links: &[(0, 1)],
        },
        Case {
            name: "offline_misses_rx_and_tx_then_online",
            topo: Topo::Symmetric,
            churn: &[(0, Churn::Offline(1)), (5_000, Churn::Online(1))],
            steps: &[
                Step::SendA(b"ping"),
                Step::SendB(b"pong"),
                Step::Until(15_000),
            ],
            want_texts: &[(A, b"pong")],
            want_tx_senders: &[(44, A), (5_000, B), (5_440, A), (5_704, B)],
            want_online: (true, true),
            want_links: &[(0, 1), (1, 0)],
        },
        Case {
            name: "unlink_then_relink_mid_run",
            topo: Topo::Symmetric,
            churn: &[
                (1_000, Churn::Unlink { a: 0, b: 1 }),
                (
                    3_000,
                    Churn::Link {
                        a: 0,
                        b: 1,
                        snr: SNR,
                        loss_percent: 0,
                        delay_ms: 0,
                    },
                ),
            ],
            steps: &[
                Step::SendA(b"one"),
                Step::Until(500),
                Step::Until(1_000),
                Step::SendA(b"two"),
                Step::Until(2_500),
                Step::Until(3_000),
                Step::SendA(b"three"),
                Step::Until(5_000),
            ],
            want_texts: &[(B, b"one"), (B, b"three")],
            want_tx_senders: &[(44, A), (308, B), (836, A), (1_056, A), (3_088, A)],
            want_online: (true, true),
            want_links: &[(0, 1), (1, 0)],
        },
    ];
    let got: Vec<(&str, Snap)> = CASES
        .iter()
        .map(|case| {
            let mut s = run(case.topo, case.churn, case.steps);
            s.hash = EventLogHash::EMPTY;
            (case.name, s)
        })
        .collect();
    let want: Vec<(&str, Snap)> = CASES
        .iter()
        .map(|case| {
            (
                case.name,
                Snap {
                    texts: case
                        .want_texts
                        .iter()
                        .map(|(n, t)| (*n, t.to_vec()))
                        .collect(),
                    tx_senders: case.want_tx_senders.to_vec(),
                    online: case.want_online,
                    links: case.want_links.to_vec(),
                    hash: EventLogHash::EMPTY,
                },
            )
        })
        .collect();
    assert_eq!(got, want);
}

fn churny_asymmetric() -> Snap {
    run(
        Topo::DirectedAb,
        &[
            (0, Churn::Offline(1)),
            (2_000, Churn::Online(1)),
            (4_000, Churn::UnlinkDirected { src: 0, dst: 1 }),
            (
                6_000,
                Churn::LinkDirected {
                    src: 0,
                    dst: 1,
                    snr: SNR,
                    loss_percent: 0,
                    delay_ms: 0,
                },
            ),
        ],
        &[
            Step::SendA(b"miss"),
            Step::SendB(b"queued"),
            Step::Until(1_000),
            Step::Until(3_000),
            Step::SendA(b"after-on"),
            Step::Until(5_000),
            Step::Until(7_000),
            Step::SendA(b"after-link"),
            Step::Until(10_000),
        ],
    )
}

#[test]
fn churny_asymmetric_event_log_hash_is_bit_identical() {
    let a = churny_asymmetric();
    let b = churny_asymmetric();
    assert_eq!(a, b);
    assert_eq!(
        (a.hash, a.texts, a.tx_senders, a.online, a.links),
        (
            EventLogHash::from_u64(0xfa7d_158a_d47f_2d35),
            vec![(B, b"after-on".to_vec()), (B, b"after-link".to_vec()),],
            vec![(44, A), (2_000, B), (3_308, A), (3_484, B), (7_000, A)],
            (true, true),
            vec![(0, 1)],
        )
    );
}
