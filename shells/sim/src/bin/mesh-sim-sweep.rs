// SPDX-License-Identifier: MIT OR Apache-2.0
use std::env;
use std::io::{self, Write};
use std::process::{Command, ExitCode};

use mesh_sim::{
    AggMetrics, COMPARE_IMPAIRMENTS, COMPARE_SEEDS, COMPARE_SIZES, CompareFp, CurvePoint, LoadSpec,
    ScaleSpec, SweepConfig, break_summary, collect_guard_fails, concurrent_steps, degree_steps,
    rate_steps, run_compare, run_loaded, size_steps, sweep_banner,
};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mode = args.next();
    let mut out = io::stdout();
    let _ = writeln!(out, "{}", sweep_banner(&git_commit()));
    let mut compare_rows = Vec::new();
    let mut curve_rows = Vec::new();
    match mode.as_deref() {
        None | Some("all") => {
            compare(&mut out, &mut compare_rows);
            breaking(&mut out, &mut curve_rows);
        }
        Some("compare") => compare(&mut out, &mut compare_rows),
        Some("break") => breaking(&mut out, &mut curve_rows),
        Some(other) => {
            let _ = writeln!(
                out,
                "usage: mesh-sim-sweep [all|compare|break] (got {other})"
            );
            return ExitCode::from(2);
        }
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

fn breaking(out: &mut impl Write, rows: &mut Vec<(SweepConfig, CurvePoint)>) {
    let _ = writeln!(out, "## Breaking-point sweep");
    let _ = writeln!(out, "{}", AggMetrics::curve_header());
    let mut summaries: Vec<(SweepConfig, &'static str, Vec<CurvePoint>)> = Vec::new();
    for config in SweepConfig::ALL {
        let rate = collect_rate(config);
        let concurrent = collect_concurrent(config);
        let degree = collect_degree(config);
        let size = collect_size(config);
        for point in &rate {
            write_curve(out, config, "rate", *point);
            rows.push((config, *point));
        }
        for point in &concurrent {
            write_curve(out, config, "concurrent", *point);
            rows.push((config, *point));
        }
        for point in &degree {
            write_curve(out, config, "degree", *point);
            rows.push((config, *point));
        }
        for point in &size {
            write_curve(out, config, "n", *point);
            rows.push((config, *point));
        }
        summaries.push((config, "rate", rate));
        summaries.push((config, "concurrent", concurrent));
        summaries.push((config, "degree", degree));
        summaries.push((config, "n", size));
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

fn collect_rate(config: SweepConfig) -> Vec<CurvePoint> {
    let mut out = Vec::new();
    for &rate in rate_steps() {
        let spec = config.scale(50, 7);
        let load = LoadSpec::rate(rate);
        push_loaded(&mut out, config, rate, spec, load);
    }
    out
}

fn collect_concurrent(config: SweepConfig) -> Vec<CurvePoint> {
    let mut out = Vec::new();
    for &conc in concurrent_steps() {
        let spec = config.scale(50, 7);
        let load = LoadSpec::burst(conc);
        push_loaded(&mut out, config, conc, spec, load);
    }
    out
}

fn collect_degree(config: SweepConfig) -> Vec<CurvePoint> {
    let mut out = Vec::new();
    for &degree in degree_steps() {
        let spec = config.scale(50, 7).with_degree(degree);
        let load = LoadSpec::rate(12);
        push_loaded(&mut out, config, degree, spec, load);
    }
    out
}

fn collect_size(config: SweepConfig) -> Vec<CurvePoint> {
    let mut out = Vec::new();
    for &n in size_steps() {
        let spec = config.scale(n, 7);
        let load = LoadSpec::rate(60);
        let load_n = u32::try_from(n).unwrap_or(u32::MAX);
        push_loaded(&mut out, config, load_n, spec, load);
    }
    out
}

fn push_loaded(
    out: &mut Vec<CurvePoint>,
    config: SweepConfig,
    load: u32,
    spec: ScaleSpec,
    load_spec: LoadSpec,
) {
    match run_loaded(spec, load_spec) {
        Ok(agg) => out.push(CurvePoint::from_agg(load, config.tx_bound(), &agg)),
        Err(_) => out.push(CurvePoint {
            load,
            hop_permille: 0,
            util_permille: 0,
            airtime_ms: 0,
            p95_ms: None,
            beyond: 0,
            dups: 0,
            tx_max: 0,
            tx_bound: config.tx_bound(),
            truncated: true,
            polite: false,
            duty: false,
            origin_blocked: 0,
        }),
    }
}

fn write_curve(out: &mut impl Write, config: SweepConfig, axis: &str, point: CurvePoint) {
    let p95 = match point.p95_ms {
        Some(v) => v.to_string(),
        None => "-".to_string(),
    };
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        config.name(),
        axis,
        point.load,
        point.hop_permille,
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
