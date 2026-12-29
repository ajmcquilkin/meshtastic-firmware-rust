# Static no_std gate

The CI script proves format, production Clippy forbids, host+thumb builds of every core crate plus `mesh-shell-shared`, and the workspace test suite.

## Sub-features

- `fmt-clippy` fails on unformatted code or any warning.
- `prod-forbid` forbids unwrap/panic/`#[allow]` in `--lib --bins`.
- `thumb-core` builds `mesh-wire mesh-data mesh-crypto mesh-router mesh-modules mesh-node mesh-shell-shared` for `thumbv7em-none-eabihf --no-default-features`.
- `workspace-tests` runs sim e2e and the host chain.

## How to get to it (user POV)

- Run `./scripts/verify.sh` from the repo root (same command CI uses).

## Driving it with cargo

Preconditions:

- Repo root, network enough for the first toolchain install, no extra env required.

- **Full gate.** Run `./scripts/verify.sh`. Exit code `0`. Output includes `cargo fmt`, two clippy passes, every `core/*` crate plus `mesh-shell-shared` checked twice (host + thumb), then `cargo test --locked --workspace`.
- **Thumb-only recheck.** Run `cargo check -p mesh-shell-shared --locked --no-default-features --target thumbv7em-none-eabihf`. Exit `0`.
- **Proof.** Save the script transcript. Confirm `mesh-wire mesh-data mesh-crypto mesh-router mesh-modules mesh-node mesh-shell-shared` each appear with `--target thumbv7em-none-eabihf`. `shells/host` must not be in that loop.

## Gotchas

- First run on a cold VM compiles the pin in `rust-toolchain.toml`; that is expected.
- `--locked` fails if you edited `Cargo.toml` without updating `Cargo.lock`.
- Production Clippy is `-F` (forbid). A new `#[expect]` on unwrap/panic will not save you.
