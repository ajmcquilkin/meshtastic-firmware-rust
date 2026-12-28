# Agent guide

This repo is a Rust implementation of the Meshtastic firmware. A `#![no_std]` core holds the protocol, and shells connect it to radios, sockets, and clocks.

## Layout

- `crates/*` is the core. Every crate here must build for `thumbv7em-none-eabihf`. Core crates never depend on a shell.
- Crate DAG: `mesh-wire` <- `mesh-data`, `mesh-crypto`, `mesh-router` <- `mesh-node` <- `mesh-driver`. `mesh-router` never sees plaintext. `mesh-driver` is the only crate with `async fn`.
- `shells/sim` is the host discrete-event simulator (workspace member). `shells/host` is a future host program; add it to `members` in the root `Cargo.toml` in the PR that creates it, because cargo rejects a member path that does not exist.
- `shells/rak4631` is the future nRF52840 firmware. The root `Cargo.toml` excludes it because it cannot build for the host. It needs its own `Cargo.lock` and `[lints]` table.

## Verify

Run `./scripts/verify.sh` before you push. CI runs the same script on every PR. The first cargo command on a new VM installs the toolchain that `rust-toolchain.toml` pins.

## Cloud VM notes

pstack assumes a local IDE. On a Cloud VM, make these substitutions:

- **Models.** pstack's default model slugs do not exist in `CreateAgent`. Use the roles in `.cursor/rules/pstack-models.mdc`, and pass the effort through `model_options`.
- **`poteto-agent`.** `CreateAgent` rejects it because it sets `is_background: true`. Omit `subagent_type`. Start the prompt with `Read <path>/worker.md before anything else.` and include the path of `poteto-mode/SKILL.md`. `comment-sicko` works as a `subagent_type`.
- **`/deslop`.** `cursor-team-kit` is not installed. Run `/no-comments`, `/unslop`, and `./scripts/verify.sh` instead.
- **`watch-pr`.** It needs `bun`, which is not installed. Use the `cursor-subscriptions` tools and the `get_ci_status` action of `ManagePullRequest`.
- **Docker and `protoc`.** Neither is installed. Run Docker jobs in GitHub Actions.

## Rules and what enforces them

When Adam corrects a mistake, fix it and add its rule here. Prefer a type, a lint, or a check in `scripts/verify.sh` over text.

| Rule | Enforced by |
|---|---|
| Core crates do not use `std` | The `thumbv7em-none-eabihf` check in `scripts/verify.sh` |
| No `unsafe`, `panic!`, `todo!`, or `unimplemented!` in production | `scripts/verify.sh` production clippy (`--lib --bins`) uses `-F`, so these cannot be `#[expect]`ed |
| No `unwrap`, `expect`, or slice indexing outside tests | Production clippy `-F`. `clippy.toml` exempts `#[test]` / `#[cfg(test)]` on the `--tests` pass, but not plain helpers in `tests/` |
| No `#[allow]`. `#[expect(..., reason = "...")]` only on the item or expression, never `#![expect]` | Production `-F clippy::allow_attributes` and `-D clippy::allow_attributes_without_reason`. Name each new `#[expect]` in the PR body |
| No expect or allow on `unsafe_code`, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, or `indexing_slicing` in core production code | Production `-F` in `scripts/verify.sh`. Refactor to `.get()`, a match, or `Result`. Test exemptions stay in `clippy.toml` only. If generated code needs `#[allow]`, isolate it in its own crate; do not weaken the core `-F` gate |
| Every workspace crate declares `[lints]` | cargo's `missing_lints_inheritance` warning, which `CARGO_BUILD_WARNINGS=deny` makes an error |
| Code is formatted and has no warnings | `cargo fmt --check` and the two clippy passes in `scripts/verify.sh` |
| `Cargo.lock` matches the manifests | `--locked` in `scripts/verify.sh` |
| Core crates do no I/O, use bounded memory, and prove wire changes with golden vectors | Review only, guided by `.cursor/rules/no-std-core.mdc` |
