// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_sim::{
    AggMetrics, LoadSpec, ScaleSpec, SweepConfig, floods_in_window, run_compare, run_loaded,
    run_scale,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mini {
    hop_ball: u64,
    hop_deliv: u64,
    beyond: u64,
    dups: u64,
    storms: bool,
}

fn mini(agg: &AggMetrics) -> Mini {
    Mini {
        hop_ball: agg.hop_ball,
        hop_deliv: agg.hop_deliv,
        beyond: agg.beyond,
        dups: agg.dups,
        storms: agg.storms(),
    }
}

#[test]
fn baseline_compare_matches_run_scale_mesh8() {
    let spec = ScaleSpec::mesh(8, 1);
    let scale = run_scale(spec).expect("scale");
    let cmp = run_compare(SweepConfig::Baseline, spec).expect("compare");
    assert_eq!(
        (
            cmp.hop_ball,
            cmp.hop_deliv,
            cmp.beyond,
            cmp.dups,
            cmp.tx_max,
            cmp.storms()
        ),
        (
            u64::from(scale.metrics.hop_delivery_denom),
            u64::from(scale.metrics.hop_delivery_numer),
            u64::try_from(scale.metrics.beyond_hop_delivered).unwrap_or(0),
            scale.metrics.duplicate_deliveries,
            scale.metrics.flood_tx_max(),
            false
        )
    );
}

#[test]
fn opt3_unslotted_matches_baseline_mesh8() {
    let spec = ScaleSpec::mesh(8, 1);
    let base = run_compare(SweepConfig::Baseline, spec).expect("base");
    let unslotted = run_compare(SweepConfig::Opt3Unslotted, spec).expect("unslotted");
    assert_eq!(mini(&unslotted), mini(&base));
}

#[test]
fn loaded_single_flood_matches_compare() {
    let spec = SweepConfig::Baseline.scale(8, 1);
    let load = LoadSpec {
        floods_per_node_per_hour: 1,
        concurrent: 1,
        window_ms: LoadSpec::WINDOW_MS,
    };
    assert_eq!(floods_in_window(8, 1, LoadSpec::WINDOW_MS), 1);
    let loaded = run_loaded(spec, load).expect("loaded");
    let cmp = run_compare(SweepConfig::Baseline, spec).expect("compare");
    assert_eq!((loaded.floods, mini(&loaded)), (1, mini(&cmp)));
}

#[test]
fn configs_preserve_invariants_on_pair() {
    #[derive(Debug, PartialEq, Eq)]
    struct Case {
        name: &'static str,
        config: SweepConfig,
        want: Mini,
    }
    let want = Mini {
        hop_ball: 1,
        hop_deliv: 1,
        beyond: 0,
        dups: 0,
        storms: false,
    };
    let cases = [
        Case {
            name: "baseline",
            config: SweepConfig::Baseline,
            want,
        },
        Case {
            name: "opt1",
            config: SweepConfig::Opt1,
            want,
        },
        Case {
            name: "opt3_gps",
            config: SweepConfig::Opt3Gps,
            want,
        },
        Case {
            name: "opt3_ntp",
            config: SweepConfig::Opt3Ntp,
            want,
        },
        Case {
            name: "mix50_opt1",
            config: SweepConfig::Opt1Mix50,
            want,
        },
    ];
    let geom = ScaleSpec {
        geom: mesh_sim::GeomSpec {
            n: 2,
            seed: 1,
            field: 100,
            radius: 200,
            loss_percent: 0,
            delay_ms: 0,
        },
        source: 0,
        hop_limit: mesh_sim::Hops::DEFAULT,
        until_ms: 5_000,
        event_cap: 50_000,
        slotted: mesh_sim::SlottedTxSpec::OFF,
        retry: mesh_sim::RetrySpec::OFF,
    };
    for case in cases {
        let got = run_compare(case.config, geom).expect(case.name);
        assert_eq!(mini(&got), case.want, "{}", case.name);
        assert!(got.tx_max <= case.config.tx_bound(), "{}", case.name);
    }
}

#[test]
fn loaded_pair_is_deterministic() {
    let spec = SweepConfig::Opt1Opt3Gps.scale(8, 7);
    let load = LoadSpec::rate(12);
    let a = run_loaded(spec, load).expect("a");
    let b = run_loaded(spec, load).expect("b");
    assert_eq!(a, b);
}
