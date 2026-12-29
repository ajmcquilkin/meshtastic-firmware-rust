// SPDX-License-Identifier: MIT OR Apache-2.0
use std::fs;
use std::path::PathBuf;

use mesh_sim::{CorpusCase, protocol_kinds, run_with_invariants};

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

fn load_cases() -> Option<Vec<(String, CorpusCase)>> {
    let mut files: Vec<PathBuf> = fs::read_dir(corpus_dir())
        .ok()?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()?.to_str()? == "json").then_some(path)
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("case")
            .to_string();
        let json = fs::read_to_string(path).ok()?;
        let case = CorpusCase::from_json(&json).ok()?;
        out.push((name, case));
    }
    Some(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReplaySnap {
    name: String,
    digest_a: u64,
    digest_b: u64,
    want_digest: u64,
    kinds_a: Vec<mesh_sim::TickInvariant>,
    kinds_b: Vec<mesh_sim::TickInvariant>,
    want_kinds: Vec<mesh_sim::TickInvariant>,
    truncated: bool,
    want_truncated: bool,
}

#[test]
fn corpus_replays_deterministically() {
    let cases = load_cases().unwrap();
    assert!(!cases.is_empty());
    let got: Vec<ReplaySnap> = cases
        .iter()
        .map(|(name, case)| {
            let (a, va) =
                run_with_invariants(&case.scenario, case.runtime_seed).expect(name.as_str());
            let (b, vb) =
                run_with_invariants(&case.scenario, case.runtime_seed).expect(name.as_str());
            ReplaySnap {
                name: name.clone(),
                digest_a: a.event_log_hash().as_u64(),
                digest_b: b.event_log_hash().as_u64(),
                want_digest: case.digest,
                kinds_a: protocol_kinds(&va),
                kinds_b: protocol_kinds(&vb),
                want_kinds: case.expect.clone(),
                truncated: a.truncated(),
                want_truncated: case.truncated,
            }
        })
        .collect();
    let want: Vec<ReplaySnap> = got
        .iter()
        .map(|row| ReplaySnap {
            name: row.name.clone(),
            digest_a: row.want_digest,
            digest_b: row.want_digest,
            want_digest: row.want_digest,
            kinds_a: row.want_kinds.clone(),
            kinds_b: row.want_kinds.clone(),
            want_kinds: row.want_kinds.clone(),
            truncated: row.want_truncated,
            want_truncated: row.want_truncated,
        })
        .collect();
    assert_eq!(got, want);
}

#[test]
fn corpus_json_round_trips() {
    let cases = load_cases().unwrap();
    let got: Vec<(String, CorpusCase, CorpusCase)> = cases
        .iter()
        .map(|(name, case)| {
            let json = case.to_json_pretty().expect(name.as_str());
            let round = CorpusCase::from_json(&json).expect(name.as_str());
            (name.clone(), round, case.clone())
        })
        .collect();
    let want: Vec<(String, CorpusCase, CorpusCase)> = cases
        .iter()
        .map(|(name, case)| (name.clone(), case.clone(), case.clone()))
        .collect();
    assert_eq!(got, want);
}
