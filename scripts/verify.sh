#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export CARGO_BUILD_WARNINGS=deny

python3 scripts/source_gates.py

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

mapfile -t THUMB_PKGS < <(python3 scripts/source_gates.py --list-thumb-packages)
if ((${#THUMB_PKGS[@]} == 0)); then
  echo "verify.sh: no thumb packages discovered" >&2
  exit 1
fi

set -x
cargo fmt --all --check
cargo clippy --locked --workspace --lib --bins -- "${PROD_CLIPPY[@]}"
cargo clippy --locked --workspace --tests -- -D warnings
for crate in "${THUMB_PKGS[@]}"; do
  cargo check --locked -p "$crate" --no-default-features
  cargo check --locked -p "$crate" --no-default-features --target thumbv7em-none-eabihf
done
cargo test --locked --workspace
