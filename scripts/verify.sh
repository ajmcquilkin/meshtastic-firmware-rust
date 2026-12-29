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

THUMB_PKGS=()
while IFS= read -r line; do
  THUMB_PKGS+=("$line")
done < <(python3 scripts/source_gates.py --list-thumb-packages)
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

# shells/rak4631 is excluded from the host workspace. It is thumb-only.
# -F unsafe_code is omitted: embassy-boot BootLoader::load remaps VTOR (item-scoped #[expect]).
RAK_CLIPPY=(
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
(
  cd shells/rak4631
  cargo fmt --all --check
  cargo clippy --locked --workspace --bins --target thumbv7em-none-eabihf -- "${RAK_CLIPPY[@]}"
  cargo build --locked --workspace --bins --target thumbv7em-none-eabihf
  python3 ../../scripts/rak4631_link_check.py
  python3 ../../scripts/rak4631_uf2.py \
    target/thumbv7em-none-eabihf/debug/mesh-rak4631-boot \
    target/thumbv7em-none-eabihf/debug/mesh-rak4631 \
    -o /tmp/mesh-rak4631-verify.uf2
)
