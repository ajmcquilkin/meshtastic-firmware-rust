# Agent guide

This repo is a Rust implementation of the Meshtastic firmware. A `#![no_std]` core holds the protocol, and shells connect it to radios, sockets, and clocks.

## Architecture

The radio is a deliberately minimal node. It handles mesh primitives: relay, dedup, hop limit, the channel crypto wrapper, ACKs, NodeInfo, Position, NeighborInfo, and DeviceTelemetry. PhoneAPI is a firehose plus a control API. Originated packets come from the connected client except those mesh primitives (relay, ACKs, NodeInfo replay, and the `PortModule` broadcasts). The radio never holds a private key; `AdminMessage.set_owner` stores the client-supplied public key. A client-set fixed position (`PositionSource` / `FixedPosition`) is stored in `DeviceConfig` like the NodeInfo owner blob (`SetFixedPosition`). Client-set wall clock (`AdminMessage.set_time_only`) is RAM `ClientTime` tagged `TimeQuality::ClientSet` through the transport-agnostic control API, not `DeviceConfig`; `require_precise` refuses it.

Stock Meshtastic PhoneAPI stays on `0x94 0xC3` (2-byte big-endian length) and must remain byte-identical for clients such as `meshtastic --host <ip> --info`. Project extensions live in `meshrs.v1` (MIT OR Apache-2.0 protobufs under `proto/meshrs/`, never in `third_party/meshtastic-protobufs`) and ride `0x94 0xC4` on the same USB CDC and TCP `:4403` streams. The radio sends `0xC4` only after the client sends `meshrs.v1.Hello{version}`. Settings that already exist on Meshtastic `Config` go only through stock `AdminMessage`. New settings live only in `meshrs.v1.ConfigExt`.

## Layout

- `core/*` is pure sync `#![no_std]` single-node logic. Every crate here must build for `thumbv7em-none-eabihf`. `scripts/verify.sh` discovers crates via `core/*/Cargo.toml` (no hardcoded package list).
- `api-snapshots/` is the committed rustdoc public surface of every workspace crate. `python3 scripts/public_api.py --check` fails if it drifts; regenerate with `python3 scripts/public_api.py --write`. `.github/CODEOWNERS` assigns those files to `@ajmcquilkin`.
- Crate DAG (workspace deps from `cargo metadata`):
<!-- BEGIN GENERATED: crate-dag -->
`wire->[]`, `pb->[]`, `data->[pb]`, `crypto->[wire]`, `router->[wire]`, `modules->[data,router,wire]`, `node->[crypto,data,modules,router,wire]`.
<!-- END GENERATED: crate-dag -->
- `mesh-pb` is isolated micropb-gen output (`OUT_DIR` include, never committed) and is `--exclude`d from production clippy `-F clippy::allow_attributes`.
- `core/modules` (`mesh-modules`) is the port-module crate. Shared primitives: `Broadcast` / `BroadcastPolicy`, `NodeTable`, `PortModule`, `TimeSource` (`TimeQuality`, `require_precise`), `PositionSource`, `Neighbors`. Ports: `NEIGHBORINFO_APP` (71), `POSITION_APP` (fixed/client-set via `PositionSource`), `TELEMETRY_APP` (`DeviceMetrics`).
- `shells/shared` (`mesh-shell-shared`) is the shared `#![no_std]` async shell: `Radio`, `Clock`, `ClientInterface`, the `run` select-pump (no protocol logic), `control` (transport-agnostic device commands/config), and `contract` trait invariants. It still builds with `--no-default-features` on the host and on `thumbv7em-none-eabihf`.
- `shells/sim` and `shells/host` use matching per-interface modules: `radio.rs`, `clock.rs`, `rng.rs`, `node_store.rs`, `client.rs`, `time.rs`, `battery.rs`. Sim (`SimTime`) is the discrete-event multi-node host. Host (`mesh-host`, `HostTime`) is async UDP: unicast peers and multicast protobuf `MeshPacket` on `224.0.0.69:4403` and `239.0.0.69:4403` (firmware `30ff12ee` used 239; 2.6/2.7 and current `develop` use 224).
- Device control, config, and commands are a `#![no_std]` interface (`shells/shared` `control`, PhoneAPI codecs in `core/data`). USB CDC and TCP `:4403` are thin I/O adapters (`net.rs` / `usb.rs`) over one stream handler (`shells/rak4631/src/stream.rs`) that demuxes MOTA OTA from framed PhoneAPI (`0x94 0xC3`) and opt-in `meshrs.v1` (`0x94 0xC4`). UDP `MeshPacket` encode/decode lives in `shells/shared` `udp_mesh`.
- `shells/rak4631` is the nRF52840 Embassy firmware (W5100S Ethernet `Radio` on `224.0.0.69:4403`, dual-slot `embassy-boot-nrf` OTA, SNTP over `embassy-net` from `DeviceConfig` `NtpServer`, `want_config` `LogRecord` drain, `AdminMessage.set_time_only` as `TimeQuality::ClientSet`, `SaadcBattery` on SAADC). Excluded from the host workspace; own `Cargo.lock` / `[lints]`. `scripts/verify.sh` clippy-checks it for `thumbv7em-none-eabihf`.

## Verify

Run `./scripts/verify.sh` before you push. CI runs the same script on every PR, plus the PR-body `#[expect(` check and a soft commit-identity warning. The first cargo command on a new VM installs the toolchain that `rust-toolchain.toml` pins.

Cloud VM substitutions (pstack / CreateAgent / `/deslop` / `watch-pr` / Docker / `protoc`): [`.cursor/skills/verify-meshtastic/SKILL.md`](.cursor/skills/verify-meshtastic/SKILL.md).

## Rules and what enforces them

When Adam corrects a mistake, fix it and add its rule here. Prefer a type, a lint, or a check in `scripts/verify.sh` over text. When hitting an error, first ask whether it can be structurally eliminated (type, API, script, or gate) and do that instead of working around it or adding prose.

Each rule lives in exactly one of this table, `REVIEW.md`, or `.cursor/rules/*.mdc`. Rows marked `review-only` are not CI gates; follow the linked heading. The crate DAG and this table are generated from the check registry (`python3 scripts/sync_docs.py`).

<!-- BEGIN GENERATED: rule-table -->
| Id | Rule | Enforced by |
|---|---|---|
| `core-dag` | `core/*` depends only on other `core/*` plus `aes` / `cipher` / `ctr` / `zeroize` / `heapless` / `micropb`; never `shells/*`. Allowed DAG is exact: `wire`/`pb` have no workspace deps; `crypto`/`router` -> `wire`; `data` -> `pb`; `modules` -> `data`/`router`/`wire`; `node` -> `crypto`/`data`/`modules`/`router`/`wire`; then `shells/` | `scripts/source_gates.py` `check_dag` |
| `core-async` | Zero `async fn` / `async` blocks in `core/` | `scripts/source_gates.py` `check_async` |
| `core-alloc` | No `extern crate alloc` in `core/` | `scripts/source_gates.py` `check_extern_alloc` |
| `crate-expect` | No crate-level `#![expect(` in `core/` or `shells/` | `scripts/source_gates.py` `check_crate_expect` |
| `todo-comments` | No `TODO` / `FIXME` / `HACK` / `XXX` comments in `core/` or `shells/` `.rs` | `scripts/source_gates.py` `check_todo_comments` |
| `spdx-first-line` | Every `core/` / `shells/` `.rs` starts with `// SPDX-License-Identifier: MIT OR Apache-2.0` | `scripts/source_gates.py` `check_spdx` |
| `proto-isolation` | GPL Meshtastic `.proto` files exist only in `third_party/meshtastic-protobufs`; project-owned MIT `meshrs.v1` protos live only in `proto/meshrs/`; generated micropb is never committed | `scripts/source_gates.py` `check_proto_isolation` |
| `transport-control` | Device control/config/commands are transport-agnostic; USB CDC and TCP `:4403` are thin adapters. Do not put command/config logic in `net.rs` / `usb.rs` | `scripts/source_gates.py` `check_transport_agnostic_control` |
| `removed-surfaces` | Removed-surface tokens must not return in `shells/rak4631` Rust or agent-facing docs (`AGENTS.md`, `REVIEW.md`, `README.md`, `.cursor/rules/*.mdc`, `.cursor/skills/**/SKILL.md`) | `scripts/source_gates.py` `check_removed_surfaces` |
| `micropb-has` | Raw micropb `_has.set_*` is forbidden outside `core/pb/src/has.rs` | `scripts/source_gates.py` `check_micropb_has` |
| `stock-parity` | Stock timing/relay parity is pinned to Meshtastic 2.7.26 in `stock-parity.toml`; develop/2.8 only as named divergences | `scripts/source_gates.py` `check_stock_parity` |
| `rak-policy-allowlist` | Remaining protocol policy in `shells/rak4631` is a shrink-only allowlist | `scripts/source_gates.py` `check_rak_policy_allowlist` |
| `referenced-names` | Backticked paths, crates, and Rust identifiers in `AGENTS.md`, `REVIEW.md`, `README.md`, `.cursor/rules/*.mdc`, and `.cursor/skills/**/SKILL.md` must exist | `scripts/source_gates.py` `check_referenced_names` |
| `lints-inheritance` | Every workspace crate declares `[lints]` | `scripts/verify.sh` |
| `docs-sync` | AGENTS.md crate DAG and rule table match the check registry | `scripts/verify.sh` |
| `public-api` | Committed rustdoc public-API snapshots match `cargo doc`; regenerate with `python3 scripts/public_api.py --write` | `scripts/verify.sh` |
| `unreachable-pub` | `pub` items are crate-private unless they are part of the exported surface | `scripts/verify.sh` |
| `missing-docs` | public items have docs or `#[expect(missing_docs, reason = "...")]` | `scripts/verify.sh` |
| `deny-licenses` | License policy via cargo deny | `scripts/verify.sh`; `.github/workflows/ci.yml` |
| `fmt` | Formatted; `cargo fmt --all --check` | `scripts/verify.sh` |
| `clippy-prod` | No `unsafe`, `panic!`, `todo!`, `unimplemented!`, `unwrap`, `expect`, slice indexing, or `#[allow]` in production | `scripts/verify.sh` |
| `clippy-tests` | Tests use `--tests -D warnings`; `clippy.toml` exempts `#[test]` / `#[cfg(test)]` only | `scripts/verify.sh` |
| `thumb-no-std` | Every `core/*` crate + `shells/shared` builds host and `thumbv7em-none-eabihf` with `--no-default-features` | `scripts/verify.sh` |
| `cargo-test` | Workspace tests (`cargo test --locked --workspace`) | `scripts/verify.sh` |
| `sim-sweep-guards` | mesh-sim-sweep all records SHA/seeds, multi-seed break (CI 1,7,99; --full for more), and hard-fails identical configs and invariant violations | `scripts/verify.sh` |
| `rak4631` | `shells/rak4631` thumb clippy, build, link, UF2, and ota tests | `scripts/verify.sh` |
| `commit-identity` | Commit author/committer is Adam's GitHub noreply; no `Co-authored-by: Cursor` (`::warning::` only, always exits 0) | `.github/workflows/ci.yml` |
| `pr-expect` | New production `#[expect(` named in the PR body (`scripts/pr_expect.py`) | `.github/workflows/ci.yml` |
| `live-verify` | Ready PRs that touch `shells/rak4631/**` (except lockfile-only), `scripts/ota`, or `scripts/sign-ota*` need a real `## Live verification` section (`scripts/pr_live_verify.py`, drafts skipped) | `.github/workflows/ci.yml` |
| `interop` | meshtasticd UDP MeshPacket interop | `.github/workflows/ci.yml` |
| `review-comments` | No narration comments; comments only for C++/silicon/timing we cannot change | review-only (REVIEW.md#comments) |
| `review-core-purity` | Core stays sans-IO and bounded; events in, effects out | review-only (REVIEW.md#core-purity) |
| `review-golden-vectors` | Golden vectors for wire/crypto/codec | review-only (REVIEW.md#golden-vectors) |
| `review-contract-tests` | Shared vs shell-specific contract tests | review-only (REVIEW.md#shell-contract-tests) |
| `review-table-driven` | Table-driven tests with whole-object `assert_eq!` | review-only (REVIEW.md#tests) |
| `review-never-driver` | Never name `shells/shared` `driver` | review-only (REVIEW.md#never-name-driver) |
| `review-current-surfaces` | Agent-facing docs describe only current surfaces | review-only (REVIEW.md#current-surfaces) |
| `review-primitive-reuse` | Reuse shared `core/modules` primitives (`Broadcast`/`BroadcastPolicy`, `NodeTable`, `PortModule`, `TimeSource`, `PositionSource`, `Neighbors`) rather than hand-rolling per-module timers, tables, or clocks | review-only (REVIEW.md#primitive-reuse) |
| `review-thin-core` | Push protocol logic into `#![no_std]` `core/`; shells stay thin | review-only (REVIEW.md#thin-core) |
| `review-fix-forward` | Fix forward on `main`. No backward-compat shims for this project's own earlier firmware | review-only (REVIEW.md#fix-forward) |
| `review-one-thing` | One thing per PR | review-only (REVIEW.md#one-thing-per-pr) |
| `review-main-known-good` | `main` is known-good (CI + live hardware for device PRs); untested work stays on a branch or draft PR | review-only (REVIEW.md#main-is-completely-working) |
<!-- END GENERATED: rule-table -->
