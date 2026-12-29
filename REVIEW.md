# Review rules CI cannot lint

For the independent PR verifier now and a review bot later. `scripts/verify.sh` and `.github/workflows/ci.yml` own the mechanical gates. This file owns judgment.

## Comments

No `///` or `//` narration of what the code does or what the signature already says.

Cut this on sight:

```rust
/// Decrements bits 0..2 of the flags byte. Other flag bits and the payload are left alone.
/// Returns the new hop_limit, or `None` when it is already 0 (frame unchanged).
pub fn decrement_hop_limit(&mut self) -> Option<Hops> {
```

The name, the `Option<Hops>` return, and the body already say that. Same for restating field ranges, "returns None when", or "left unchanged".

Comments stay only for external constraints we cannot change: upstream Meshtastic C++ wire quirks, silicon errata, hardware timing. A keep needs that proof, not a recap.

Run `/no-comments` (Comment Sicko) before opening a PR.

## Core purity

`core/` is pure sync `#![no_std]`. Zero I/O, zero `async fn` / `async` blocks (also a `verify.sh` gate), bounded memory, no unbounded allocations, no `extern crate alloc`. Shells do the I/O. `shells/shared` is the shared `#![no_std]` async pump and traits; it still must not hide protocol logic.

A change to wire framing, crypto, or a data format needs a golden vector from upstream Meshtastic C++ firmware, with the upstream commit recorded beside the fixture. A round-trip test alone passes when the encoder and decoder share a bug.

## Clippy suppressions

Every new production `#[expect(..., reason = "...")]` must be expression- or item-scoped, with a reason that states the proven invariant, and named in the PR body (`ci.yml` checks the name). Never crate-level `#![expect(` (`verify.sh` rejects it). Never `#[allow]`.

Do not `#[expect]` `unsafe_code`, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, or `indexing_slicing` in production: `verify.sh` `-F`s those on `--lib --bins`. Test exemptions live only in `clippy.toml`.

Generated-code crates (`core/pb` / `mesh-pb`) that expand `#[allow(...)]` must stay their own crate. Do not weaken core's `-F` gate to make codegen compile.

## Shell contract tests

Invariants relied on by `core/node` or `shells/shared` go in `shells/shared/src/contract.rs`. Transport- or chip-specific invariants stay in that shell's tests.

## Transport-agnostic control

Device control, config, and commands live behind a `#![no_std]` interface (`shells/shared` `control`, with PhoneAPI `ToRadio`/`FromRadio`/`AdminMessage` codecs in `core/data`). USB CDC and TCP `:4403` are thin I/O adapters over `shells/rak4631/src/stream.rs`, which demuxes MOTA OTA (`ImageSource`) from framed Meshtastic PhoneAPI (`0x94 0xC3`) and opt-in `meshrs.v1` (`0x94 0xC4`). BLE and mesh are thin adapters that decode into that interface and apply `Outcome`s. Do not invent per-transport command endpoints. UDP protobuf `MeshPacket` encode/decode is `shells/shared` `udp_mesh`.

RAK4631 DeviceConfig persist is one 4 KiB NVMC page at `0xF2000..0xF3000` (`MCFG` + version + length + CRC-32 + packed `LoRaConfig` including `hop_limit`, `ConfigExt`, and `Owner`). It sits after DFU (`0x8F000..0xF2000`) and before Adafruit settings (`0xF4000..0x100000`) with a 4 KiB unused gap at `0xF3000..0xF4000`, so it does not overlap SoftDevice, embassy-boot, `BOOTLOADER_STATE`, ACTIVE, or DFU. Blank, corrupt, or version-mismatched flash loads factory default (`tx_enabled = false`).

The radio is a minimal mesh node (relay/dedup/hop limit, channel crypto, ACKs, NodeInfo). PhoneAPI is a firehose plus control. Every originated packet comes from the connected client except mesh primitives (relay, ACKs, NodeInfo replay). Stock `0xC3` stays byte-identical; `0xC4` is sent only after `meshrs.v1.Hello`. The radio never holds a private key; `AdminMessage.set_owner` stores the client-supplied public key.

## `main` is completely working

`main` is known-good: `./scripts/verify.sh` plus live hardware when the change can affect a device. Partial, untested, or follow-up-needed work stays on a branch or a draft PR.

### Merge checklist (device PRs)

A PR that touches `shells/rak4631/**`, `scripts/ota`, or `scripts/sign-ota*` is not ready to mark ready or merge until:

- `./scripts/verify.sh` is green
- Live TCP PhoneAPI (`meshtastic --host 192.168.2.5 --info`) and USB serial verification on `192.168.2.5` is done (and T-LoRa when LoRa is touched)
- Results are recorded in a `## Live verification` section of the PR body (not TBD / pending / placeholder)

Draft PRs may omit that section. `scripts/pr_live_verify.py` fails a non-draft PR that still lacks it. Non-PR `push` runs never run that check.
