# Agent guide

This repo is a Rust implementation of the Meshtastic firmware. A `#![no_std]` core holds the protocol, and shells connect it to radios, sockets, and clocks.

## Architecture

The radio is a deliberately minimal node. It only handles mesh primitives: relay, dedup, hop limit, the channel crypto wrapper, ACKs, and NodeInfo. PhoneAPI is a firehose plus a control API. There are no standalone features on the radio. Every originated packet comes from the connected client except those mesh primitives (relay, ACKs, NodeInfo replay).

Stock Meshtastic PhoneAPI stays on `0x94 0xC3` (2-byte big-endian length) and must remain byte-identical for clients such as `meshtastic --host <ip> --info`. Project extensions live in `meshrs.v1` (MIT OR Apache-2.0 protobufs under `proto/meshrs/`, never in `third_party/meshtastic-protobufs`) and ride `0x94 0xC4` on the same USB CDC and TCP `:4403` streams. The radio sends `0xC4` only after the client sends `meshrs.v1.Hello{version}`. Settings that already exist on Meshtastic `Config` go only through stock `AdminMessage`. New settings live only in `meshrs.v1.ConfigExt`.

Do not keep backward-compat shims for this project's own earlier firmware or ports.

## Layout

- `core/*` is pure sync `#![no_std]` single-node logic. Every crate here must build for `thumbv7em-none-eabihf`. Core never depends on a shell, never uses `async`, and never does I/O. `scripts/verify.sh` discovers crates via `core/*/Cargo.toml` (no hardcoded package list).
- Crate DAG: `mesh-wire` <- `mesh-data` <- `mesh-pb`, `mesh-crypto`, `mesh-router` <- `mesh-node`. `mesh-router` never sees plaintext (`mesh-data` / `mesh-crypto`). `mesh-wire` has no workspace deps. `mesh-data` may depend only on `mesh-pb`. `mesh-pb` is isolated micropb-gen output (`OUT_DIR` include, never committed) and is `--exclude`d from production clippy `-F clippy::allow_attributes`.
- `shells/shared` (`mesh-shell-shared`) is the shared `#![no_std]` async shell: `Radio`, `Clock`, `ClientInterface`, the `run` select-pump (no protocol logic), `control` (transport-agnostic device commands/config), and `contract` trait invariants. Never name this `driver`. It still builds with `--no-default-features` on the host and on `thumbv7em-none-eabihf`.
- `shells/sim` and `shells/host` use matching per-interface modules: `radio.rs`, `clock.rs`, `rng.rs`, `node_store.rs`, `client.rs`. Sim is the discrete-event multi-node host. Host (`mesh-host`) is async UDP: unicast peers and multicast protobuf `MeshPacket` on `224.0.0.69:4403` and `239.0.0.69:4403` (firmware `30ff12ee` used 239; 2.6/2.7 and current `develop` use 224).
- Contract tests: invariants relied on by `core/node` or `shells/shared` live in `shells/shared/src/contract.rs`. Transport/chip-specific invariants stay in that shell's tests.
- Device control, config, and commands are a `#![no_std]` interface (`shells/shared` `control`, PhoneAPI codecs in `core/data`). USB CDC and TCP `:4403` are thin I/O adapters (`net.rs` / `usb.rs`) over one stream handler (`shells/rak4631/src/stream.rs`) that demuxes MOTA OTA from framed PhoneAPI (`0x94 0xC3`) and opt-in `meshrs.v1` (`0x94 0xC4`). BLE and mesh are thin adapters only. Do not put command/config logic in `net.rs` / `usb.rs`. UDP `MeshPacket` encode/decode lives in `shells/shared` `udp_mesh`.
- `main` is known-good: CI plus live hardware when the PR touches device behavior. Partial or untested work stays on a branch or draft PR until that verification is recorded.
- `shells/rak4631` is the nRF52840 Embassy firmware (W5100S Ethernet `Radio` on `224.0.0.69:4403`, dual-slot `embassy-boot-nrf` OTA). Excluded from the host workspace; own `Cargo.lock` / `[lints]`. `scripts/verify.sh` clippy-checks it for `thumbv7em-none-eabihf`.

## Verify

Run `./scripts/verify.sh` before you push. CI runs the same script on every PR, plus the PR-body `#[expect(` check and a soft commit-identity warning. The first cargo command on a new VM installs the toolchain that `rust-toolchain.toml` pins.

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
| Every `core/*` crate + `shells/shared` builds host and `thumbv7em-none-eabihf` with `--no-default-features` | `scripts/verify.sh` glob over `core/*/Cargo.toml` + `shells/shared` |
| Zero `async fn` / `async` blocks in `core/` | `scripts/source_gates.py` via `scripts/verify.sh` |
| `core/*` depends only on other `core/*` plus `aes` / `cipher` / `ctr` / `zeroize` / `heapless` / `micropb`; never `shells/*` | `scripts/source_gates.py` `cargo metadata` DAG |
| `mesh-router` never depends on `mesh-data` or `mesh-crypto`; `mesh-wire` has no workspace deps; `mesh-data` may depend only on `mesh-pb` | same DAG check |
| GPL Meshtastic `.proto` files exist only in `third_party/meshtastic-protobufs`; project-owned MIT `meshrs.v1` protos live only in `proto/meshrs/`; generated micropb is never committed | `scripts/source_gates.py` `check_proto_isolation` |
| No crate-level `#![expect(` in `core/` or `shells/` | `scripts/source_gates.py` |
| No `TODO` / `FIXME` / `HACK` / `XXX` comments in `core/` or `shells/` `.rs` | `scripts/source_gates.py` |
| No `unsafe`, `panic!`, `todo!`, `unimplemented!`, `unwrap`, `expect`, or slice indexing in production | `scripts/verify.sh` production clippy (`--lib --bins`) uses `-F` (`unsafe_code`, `clippy::allow_attributes`, `unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `todo`, `unimplemented`) plus `-D clippy::allow_attributes_without_reason -D warnings`. Tests use `--tests -D warnings`; `clippy.toml` exempts `#[test]` / `#[cfg(test)]` only |
| No `#[allow]`. `#[expect(..., reason = "...")]` only on the item or expression, never `#![expect]` | production `-F clippy::allow_attributes`. Generated crates that expand `#[allow]` (e.g. micropb) stay isolated; do not weaken core's `-F` gate |
| New production `#[expect(` named in the PR body | `.github/workflows/ci.yml` + `scripts/pr_expect.py` on `core/` `shells/` `src/` |
| Commit author/committer is Adam's GitHub noreply; no `Co-authored-by: Cursor` | `ci.yml` `::warning::` only, always exits 0 |
| Every workspace crate declares `[lints]` | cargo `missing_lints_inheritance`, `CARGO_BUILD_WARNINGS=deny` |
| Formatted, no warnings, lockfile matches | `cargo fmt --check`, the two clippy passes, `--locked` |
| No narration comments; comments only for C++/silicon/timing we cannot change | `REVIEW.md`; run `/no-comments` before a PR |
| Core stays sans-IO, bounded, golden vectors for wire/crypto/codec | `REVIEW.md` and `.cursor/rules/no-std-core.mdc` |
| Shared vs shell-specific contract tests | `REVIEW.md`; `shells/shared/src/contract.rs` |
| Device control/config/commands are transport-agnostic; USB CDC, TCP `:4403`, BLE, and mesh are thin adapters | `scripts/source_gates.py` `check_transport_agnostic_control` |
| Agent-facing docs describe only current surfaces | `scripts/source_gates.py` `check_removed_surfaces` |
| `main` is completely working (CI + live hardware for device PRs). Untested work stays on draft PRs. Ready PRs that touch `shells/rak4631/**`, `scripts/ota`, or `scripts/sign-ota*` need a real `## Live verification` section | `.github/workflows/ci.yml` + `scripts/pr_live_verify.py` (drafts skipped) |
