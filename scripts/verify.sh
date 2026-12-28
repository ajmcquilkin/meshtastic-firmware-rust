#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export CARGO_BUILD_WARNINGS=deny

set -x
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
for crate in mesh-wire mesh-data mesh-crypto mesh-router mesh-node mesh-driver; do
  cargo check --locked -p "$crate" --no-default-features
  cargo check --locked -p "$crate" --no-default-features --target thumbv7em-none-eabihf
done
cargo test --locked --workspace
