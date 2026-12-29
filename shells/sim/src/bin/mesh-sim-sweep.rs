// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sweep CLI for `mesh-sim` scale/break/compare runs.
use std::env;
use std::io::{self, Write};
use std::process::{Command, ExitCode};

use mesh_sim::{
    AggMetrics, COMPARE_IMPAIRMENTS, COMPARE_SEEDS, COMPARE_SIZES, CompareFp, CurvePoint, LoadSpec,
    ScaleSpec, SweepConfig, aggregate_curve_points, break_seeds, break_summary,
    collect_guard_fails, concurrent_steps, degree_steps, hop_deltas, rate_steps, run_compare,
    run_loaded, seed_stats, size_steps, sweep_banner,
};

struct SeededStep {
    point: CurvePoint,
    hops: Vec<u32>,
}

fn main() -> ExitCode {
    let mut mode: Option<String> = None;
    let mut full = false;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--full" => full = true,
            "all" | "compare" | "break" if mode.is_none() => mode = Some(arg),
            other => {
                let mut out = io::stdout();
                let _ = writeln!(
                    out,
                    "usage: mesh-sim-sweep [all|compare|break] [--full] (got {other})"
                );
                return ExitCode::from(2);
            }
        }
    }
    let seeds = break_seeds(full);
    let mut out = io::stdout();
    let _ = writeln!(out, "{}", sweep_banner(&git_commit(), seeds));
    let mut compare_rows = Vec::new();
    let mut curve_rows = Vec::new();
    match mode.as_deref() {
        None | Some("all") => {
            compare(&mut out, &mut compare_rows);
            breaking(&mut out, &mut curve_rows, seeds);
        }
        Some("compare") => compare(&mut out, &mut compare_rows),
        Some("break") => breaking(&mut out, &mut curve_rows, seeds),
        Some(_) => return ExitCode::from(2),
    }
    let fails = collect_guard_fails(&compare_rows, &curve_rows);
    if fails.is_empty() {
        ExitCode::SUCCESS
    } else {
        let mut err = io::stderr();
        for fail in fails {
            let _ = writeln!(err, "error: {}", fail.message());
        }
        ExitCode::from(1)
    }
}

fn git_commit() -> String {
    let Ok(out) = Command::new("git").args(["rev-parse", "HEAD"]).output() else {
        return "unknown".to_string();
    };
    if !out.status.success() {
        return "unknown".to_string();
    }
    let Ok(text) = String::from_utf8(out.stdout) else {
        return "unknown".to_string();
    };
    let sha = text.trim();
    if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        sha.to_string()
    } else {
        "unknown".to_string()
    }
}

fn compare(out: &mut impl Write, rows: &mut Vec<(SweepConfig, CompareFp)>) {
    let _ = writeln!(out, "## MES-21 seed comparison");
    let _ = writeln!(out, "{}", AggMetrics::markdown_header());
    for config in SweepConfig::ALL {
        for n in COMPARE_SIZES {
            for seed in COMPARE_SEEDS {
                for (loss, delay) in COMPARE_IMPAIRMENTS {
                    let spec = ScaleSpec::mesh(n, seed).with_loss_delay(loss, delay);
                    match run_compare(config, spec) {
                        Ok(agg) => {
                            rows.push((config, agg.fingerprint()));
                            let _ =
                                writeln!(out, "{}", agg.markdown_row(config.name(), n, seed, loss));
                        }
                        Err(err) => {
                            let _ = writeln!(
                                out,
                                "error config={} n={n} seed={seed} loss={loss}: {err:?}",
                                config.name()
                            );
                        }
                    }
                }
            }
        }
    }
}

fn breaking(out: &mut impl Write, rows: &mut Vec<(SweepConfig, CurvePoint)>, seeds: &[u32]) {
    let _ = writeln!(out, "## Breaking-point sweep");
    let _ = writeln!(out, "{}", AggMetrics::curve_header());
    let mut summaries: Vec<(SweepConfig, &'static str, Vec<CurvePoint>)> = Vec::new();
    let mut baseline_hops: Vec<(&'static str, u32, Vec<u32>)> = Vec::new();
    for config in SweepConfig::ALL {
        let rate = collect_rate(config, seeds);
        let concurrent = collect_concurrent(config, seeds);
        let degree = collect_degree(config, seeds);
        let size = collect_size(config, seeds);
        write_axis(
            out,
            rows,
            &mut summaries,
            &mut baseline_hops,
            config,
            "rate",
            &rate,
        );
        write_axis(
            out,
            rows,
            &mut summaries,
            &mut baseline_hops,
            config,
            "concurrent",
            &concurrent,
        );
        write_axis(
            out,
            rows,
            &mut summaries,
            &mut baseline_hops,
            config,
            "degree",
            &degree,
        );
        write_axis(
            out,
            rows,
            &mut summaries,
            &mut baseline_hops,
            config,
            "n",
            &size,
        );
    }
    let _ = writeln!(out, "## Break summary");
    let _ = writeln!(
        out,
        "| config | axis | lt90 | hop‰@90 | util‰@90 | air@90 | p95@90 | inv@90 | polite@90 | duty@90 | blocked@90 | lt50 | hop‰@50 | util‰@50 | air@50 | p95@50 | inv@50 | polite@50 | duty@50 | blocked@50 |"
    );
    for (config, axis, curve) in summaries {
        summarize_axis(out, config, axis, curve);
    }
}

fn write_axis(
    out: &mut impl Write,
    rows: &mut Vec<(SweepConfig, CurvePoint)>,
    summaries: &mut Vec<(SweepConfig, &'static str, Vec<CurvePoint>)>,
    baseline_hops: &mut Vec<(&'static str, u32, Vec<u32>)>,
    config: SweepConfig,
    axis: &'static str,
    steps: &[SeededStep],
) {
    let mut curve = Vec::new();
    for step in steps {
        let base = if config == SweepConfig::Baseline {
            baseline_hops.push((axis, step.point.load, step.hops.clone()));
            None
        } else {
            baseline_hops
                .iter()
                .find(|(a, load, _)| *a == axis && *load == step.point.load)
                .map(|(_, _, hops)| hops.as_slice())
        };
        write_curve(out, config, axis, &step.point, &step.hops, base);
        rows.push((config, step.point));
        curve.push(step.point);
    }
    summaries.push((config, axis, curve));
}

fn collect_rate(config: SweepConfig, seeds: &[u32]) -> Vec<SeededStep> {
    let mut out = Vec::new();
    for &rate in rate_steps() {
        out.push(collect_seeds(config, seeds, rate, |seed| {
            (config.scale(50, seed), LoadSpec::rate(rate))
        }));
    }
    out
}

fn collect_concurrent(config: SweepConfig, seeds: &[u32]) -> Vec<SeededStep> {
    let mut out = Vec::new();
    for &conc in concurrent_steps() {
        out.push(collect_seeds(config, seeds, conc, |seed| {
            (config.scale(50, seed), LoadSpec::burst(conc))
        }));
    }
    out
}

fn collect_degree(config: SweepConfig, seeds: &[u32]) -> Vec<SeededStep> {
    let mut out = Vec::new();
    for &degree in degree_steps() {
        out.push(collect_seeds(config, seeds, degree, |seed| {
            (
                config.scale(50, seed).with_degree(degree),
                LoadSpec::rate(12),
            )
        }));
    }
    out
}

fn collect_size(config: SweepConfig, seeds: &[u32]) -> Vec<SeededStep> {
    let mut out = Vec::new();
    for &n in size_steps() {
        let load_n = u32::try_from(n).unwrap_or(u32::MAX);
        out.push(collect_seeds(config, seeds, load_n, |seed| {
            (config.scale(n, seed), LoadSpec::rate(60))
        }));
    }
    out
}

fn collect_seeds(
    config: SweepConfig,
    seeds: &[u32],
    load: u32,
    spec_for: impl Fn(u32) -> (ScaleSpec, LoadSpec),
) -> SeededStep {
    let mut points = Vec::new();
    let mut hops = Vec::new();
    for &seed in seeds {
        let (spec, load_spec) = spec_for(seed);
        let point = match run_loaded(spec, load_spec) {
            Ok(agg) => CurvePoint::from_agg(load, config.tx_bound(), &agg),
            Err(_) => CurvePoint::failed(load, config.tx_bound()),
        };
        hops.push(point.hop_permille);
        points.push(point);
    }
    let point =
        aggregate_curve_points(&points).unwrap_or(CurvePoint::failed(load, config.tx_bound()));
    SeededStep { point, hops }
}

fn write_curve(
    out: &mut impl Write,
    config: SweepConfig,
    axis: &str,
    point: &CurvePoint,
    hops: &[u32],
    base_hops: Option<&[u32]>,
) {
    let hop = seed_stats(hops);
    let (hop_min, hop_max) = match hop {
        Some(s) => (s.min.to_string(), s.max.to_string()),
        None => ("-".to_string(), "-".to_string()),
    };
    let (dmean, dmin, dmax) = match base_hops {
        None => ("0".to_string(), "0".to_string(), "0".to_string()),
        Some(base) => match hop_deltas(hops, base) {
            Some(d) => (d.mean.to_string(), d.min.to_string(), d.max.to_string()),
            None => ("-".to_string(), "-".to_string(), "-".to_string()),
        },
    };
    let p95 = match point.p95_ms {
        Some(v) => v.to_string(),
        None => "-".to_string(),
    };
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        config.name(),
        axis,
        point.load,
        point.hop_permille,
        hop_min,
        hop_max,
        dmean,
        dmin,
        dmax,
        point.util_permille,
        point.airtime_ms,
        p95,
        point.beyond,
        point.storms() as u8,
        point.tx_max,
        point.tx_ok() as u8,
        point.polite as u8,
        point.duty as u8,
        point.origin_blocked,
    );
}

fn summarize_axis(out: &mut impl Write, config: SweepConfig, axis: &str, curve: Vec<CurvePoint>) {
    let summary = break_summary(&curve);
    let _ = writeln!(
        out,
        "| {} | {} | {} |",
        config.name(),
        axis,
        break_cells(summary)
    );
}

fn break_cells(summary: mesh_sim::BreakSummary) -> String {
    format!(
        "{} | {}",
        break_side(summary.below_90),
        break_side(summary.below_50)
    )
}

fn break_side(point: Option<CurvePoint>) -> String {
    match point {
        None => "- | - | - | - | - | - | - | - | -".to_string(),
        Some(p) => {
            let p95 = match p.p95_ms {
                Some(v) => v.to_string(),
                None => "-".to_string(),
            };
            format!(
                "{} | {} | {} | {} | {} | {} | {} | {} | {}",
                p.load,
                p.hop_permille,
                p.util_permille,
                p.airtime_ms,
                p95,
                p.invariants_ok() as u8,
                p.polite as u8,
                p.duty as u8,
                p.origin_blocked,
            )
        }
    }
}
