// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scale-harness CLI for `mesh-sim`.
use std::io::{self, Write};

use mesh_sim::{Metrics, ScaleSpec, run_scale};

const SIZES: [usize; 4] = [25, 50, 100, 200];
const SEEDS: [u32; 3] = [1, 7, 99];
const IMPAIRMENTS: [(u8, u64); 2] = [(0, 0), (10, 25)];

fn main() {
    let mut out = io::stdout();
    let _ = writeln!(out, "{}", Metrics::markdown_header());
    for n in SIZES {
        for seed in SEEDS {
            for (loss, delay) in IMPAIRMENTS {
                let spec = ScaleSpec::mesh(n, seed).with_loss_delay(loss, delay);
                match run_scale(spec) {
                    Ok(run) => {
                        let _ = writeln!(out, "{}", run.metrics.markdown_row());
                    }
                    Err(err) => {
                        let _ = writeln!(
                            out,
                            "error n={n} seed={seed} loss={loss} delay={delay}: {err:?}"
                        );
                    }
                }
            }
        }
    }
}
