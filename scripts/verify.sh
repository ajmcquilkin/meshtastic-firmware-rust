#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

PROTO_SUBMODULE="third_party/meshtastic-protobufs"
PROTO_SENTINEL="$PROTO_SUBMODULE/meshtastic/mesh.proto"

ensure_protobuf_submodule() {
  if [[ -f "$PROTO_SENTINEL" ]]; then
    return 0
  fi
  echo "verify.sh: $PROTO_SENTINEL missing; initializing git submodule" >&2
  if ! git submodule update --init -- "$PROTO_SUBMODULE"; then
    echo "verify.sh: git submodule update --init failed for $PROTO_SUBMODULE" >&2
    echo "verify.sh: clone with --recurse-submodules, or run: git submodule update --init -- $PROTO_SUBMODULE" >&2
    exit 1
  fi
  if [[ ! -f "$PROTO_SENTINEL" ]]; then
    echo "verify.sh: $PROTO_SENTINEL still missing after git submodule update --init" >&2
    echo "verify.sh: clone with --recurse-submodules, or run: git submodule update --init -- $PROTO_SUBMODULE" >&2
    exit 1
  fi
}

ensure_protoc() {
  if command -v protoc >/dev/null 2>&1; then
    return 0
  fi
  echo "verify.sh: protoc not found on PATH (needed by mesh-pb build.rs)" >&2
  echo "verify.sh: install the protobuf compiler, then re-run" >&2
  echo "verify.sh: Debian/Ubuntu: sudo apt-get install -y protobuf-compiler" >&2
  echo "verify.sh: macOS: brew install protobuf" >&2
  return 1
}

preflight() {
  ensure_protobuf_submodule
  ensure_protoc
}

selftest() {
  ensure_protobuf_submodule
  local err rc
  set +e
  err="$(
    command() {
      if [[ "${1:-}" == -v && "${2:-}" == protoc ]]; then
        return 1
      fi
      builtin command "$@"
    }
    ensure_protoc 2>&1
  )"
  rc=$?
  set -e
  if [[ "$rc" -eq 0 ]]; then
    echo "verify.sh --selftest: missing protoc should fail" >&2
    echo "$err" >&2
    exit 1
  fi
  if [[ "$err" != *"protoc not found"* || "$err" != *"protobuf-compiler"* ]]; then
    echo "verify.sh --selftest: missing-protoc stderr is not actionable:" >&2
    echo "$err" >&2
    exit 1
  fi
  if command -v protoc >/dev/null 2>&1; then
    preflight
  fi
}

case "${1:-}" in
  --preflight)
    preflight
    exit 0
    ;;
  --selftest)
    selftest
    exit 0
    ;;
esac

preflight
selftest

# check: lints-inheritance: Every workspace crate declares `[lints]`
export CARGO_BUILD_WARNINGS=deny

python3 scripts/source_gates.py
# check: docs-sync: AGENTS.md crate DAG and rule table match the check registry
python3 scripts/sync_docs.py --check
# check: public-api: Committed rustdoc public-API snapshots match `cargo doc`; regenerate with `python3 scripts/public_api.py --write`
python3 scripts/public_api.py --check
# check: unreachable-pub: `pub` items are crate-private unless they are part of the exported surface
# check: missing-docs: public items have docs or `#[expect(missing_docs, reason = "...")]`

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

# check: deny-licenses: License policy via cargo deny
if command -v cargo-deny >/dev/null 2>&1; then
  cargo deny check licenses
  cargo deny --manifest-path shells/rak4631/Cargo.toml check licenses
else
  echo "verify.sh: cargo-deny not installed; CI runs cargo deny check licenses" >&2
fi

set -x
# check: fmt: Formatted; `cargo fmt --all --check`
cargo fmt --all --check
# mesh-pb is micropb-gen output plus #![allow] wrappers. Isolated from core's -F gate.
# check: clippy-prod: No `unsafe`, `panic!`, `todo!`, `unimplemented!`, `unwrap`, `expect`, slice indexing, or `#[allow]` in production
cargo clippy --locked --workspace --exclude mesh-pb --lib --bins -- "${PROD_CLIPPY[@]}"
# check: clippy-tests: Tests use `--tests -D warnings`; `clippy.toml` exempts `#[test]` / `#[cfg(test)]` only
cargo clippy --locked --workspace --exclude mesh-pb --tests -- -D warnings
# check: thumb-no-std: Every `core/*` crate + `shells/shared` builds host and `thumbv7em-none-eabihf` with `--no-default-features`
for crate in "${THUMB_PKGS[@]}"; do
  cargo check --locked -p "$crate" --no-default-features
  cargo check --locked -p "$crate" --no-default-features --target thumbv7em-none-eabihf
done
# check: cargo-test: Workspace tests (`cargo test --locked --workspace`)
cargo test --locked --workspace
# check: sim-sweep-guards: mesh-sim-sweep all records SHA/seeds, multi-seed break (CI 1,7,99; --full for more), and hard-fails identical configs and invariant violations
cargo run --locked --release -p mesh-sim --bin mesh-sim-sweep -- all

# shells/rak4631 is excluded from the host workspace. It is thumb-only.
# -F unsafe_code is omitted: embassy-boot BootLoader::load remaps VTOR (item-scoped #[expect]).
# check: rak4631: `shells/rak4631` thumb clippy, build, link, UF2, and ota tests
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
  cargo clippy --locked --workspace --lib --bins --target thumbv7em-none-eabihf -- "${RAK_CLIPPY[@]}"
  cargo build --locked --workspace --bins --target thumbv7em-none-eabihf
  python3 ../../scripts/rak4631_link_check.py
  python3 ../../scripts/rak4631_uf2.py \
    target/thumbv7em-none-eabihf/debug/mesh-rak4631-boot \
    target/thumbv7em-none-eabihf/debug/mesh-rak4631 \
    -o /tmp/mesh-rak4631-verify.uf2
  HOST="$(rustc -vV | sed -n 's/^host: //p')"
  cargo clippy --locked -p mesh-rak4631-ota --tests --target "$HOST" -- -D warnings
  cargo test --locked -p mesh-rak4631-ota --target "$HOST"
)
