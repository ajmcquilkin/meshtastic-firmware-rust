#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export CARGO_BUILD_WARNINGS=deny

PROD_CLIPPY=(
  -F unsafe_code
  -F clippy::allow_attributes
  -F clippy::unwrap_used
  -F clippy::expect_used
  -F clippy::panic
  -F clippy::indexing_slicing
  -F clippy::todo
  -F clippy::unimplemented
  -D clippy::allow_attributes_without_reason
  -D warnings
)

set -x
cargo fmt --all --check
cargo clippy --locked --workspace --lib --bins -- "${PROD_CLIPPY[@]}"
cargo clippy --locked --workspace --tests -- -D warnings
for crate in mesh-wire mesh-data mesh-crypto mesh-router mesh-node mesh-shell-shared; do
  cargo check --locked -p "$crate" --no-default-features
  cargo check --locked -p "$crate" --no-default-features --target thumbv7em-none-eabihf
done
cargo test --locked --workspace
