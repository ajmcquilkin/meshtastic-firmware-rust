#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export CARGO_BUILD_WARNINGS=deny

set -x
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
for manifest in crates/*/Cargo.toml; do
  cargo check --locked --manifest-path "$manifest" --no-default-features
  cargo check --locked --manifest-path "$manifest" --no-default-features --target thumbv7em-none-eabihf
done
cargo test --locked --workspace
