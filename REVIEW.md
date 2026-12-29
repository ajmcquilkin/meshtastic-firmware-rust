# Review rules CI cannot lint

For the independent PR verifier now and a review bot later. Mechanical gates live in the `AGENTS.md` table (`scripts/verify.sh`, `.github/workflows/ci.yml`). Core purity the compiler cannot check lives in `.cursor/rules/no-std-core.mdc`. This file owns the rest of the judgment.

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

## Golden vectors

A change to wire framing, crypto, or a codec needs a golden vector from the upstream Meshtastic C++ firmware. Record the upstream commit beside the fixture. A round-trip test alone passes when the encoder and decoder share a bug.

## Tests

Prefer a slice of named cases with the case name in failure messages. Assert the whole value: `assert_eq!(actual, expected)` on the full struct or enum, not field-by-field.

## Shell contract tests

Invariants relied on by `core/node` or `shells/shared` go in `shells/shared/src/contract.rs`. Transport- or chip-specific invariants stay in that shell's tests.

## Transport-agnostic control

Thin-adapter rule and current surfaces: `AGENTS.md`. Do not invent per-transport command endpoints.

RAK4631 DeviceConfig persist is one 4 KiB NVMC page at `0xF2000..0xF3000` (`MCFG` + version + length + CRC-32 + packed `LoRaConfig` including `hop_limit`, `ConfigExt`, `Owner`, `TelemetryConfig`, `NeighborInfoConfig`, optional `SavedPosition`, and `NtpServer`). It sits after DFU (`0x8F000..0xF2000`) and before Adafruit settings (`0xF4000..0x100000`) with a 4 KiB unused gap at `0xF3000..0xF4000`, so it does not overlap SoftDevice, embassy-boot, `BOOTLOADER_STATE`, ACTIVE, or DFU. Blank, corrupt, or version-mismatched flash loads factory default (`tx_enabled = false`).

## `main` is completely working

`main` is known-good: `./scripts/verify.sh` plus live hardware when the change can affect a device. Partial, untested, or follow-up-needed work stays on a branch or a draft PR.

### Merge checklist (device PRs)

A PR that touches `shells/rak4631/**`, `scripts/ota`, or `scripts/sign-ota*` is not ready to mark ready or merge until:

- `./scripts/verify.sh` is green
- Live TCP PhoneAPI (`meshtastic --host 192.168.2.5 --info`) and USB serial verification on `192.168.2.5` is done (and T-LoRa when LoRa is touched)
- Results are recorded in a `## Live verification` section of the PR body (not TBD / pending / placeholder)

Draft PRs may omit that section. `scripts/pr_live_verify.py` fails a non-draft PR that still lacks it. Non-PR `push` runs never run that check.

## Core purity

Sans-IO, bounded memory, events in and effects out: `.cursor/rules/no-std-core.mdc`.

## Thin core

Push protocol logic into `#![no_std]` `core/`. Shells stay thin. Canonical wording: `.cursor/rules/no-std-core.mdc`.

## Never name driver

Never name `shells/shared` `driver`. The package is `mesh-shell-shared`.

## Current surfaces

Agent-facing docs describe only what exists. Removed-token regression guards live in `scripts/source_gates.py` `check_removed_surfaces`.

## Primitive reuse

Reuse shared `core/modules` primitives (`Broadcast` / `BroadcastPolicy`, `NodeTable`, `PortModule`, `TimeSource`, `PositionSource`, `Neighbors`) rather than hand-rolling per-module timers, tables, or clocks.

## Fix forward

Fix forward on `main`. No backward-compat shims for this project's own earlier firmware.

## One thing per PR

Each PR does one semantic thing.

## Sim sample meshes

Curated JSON scenarios live in `shells/sim/tests/scenarios/` and run through `run_with_invariants` on PRs: seeds 1, 7, 99 for n≤25; ni50 is seed 1 only. `.github/workflows/sim-nightly.yml` (cron schedule plus workflow_dispatch) runs the ignored large-budget sample and generator sweeps plus the sim sweep binary with --full. Hop delivery and airtime stay metrics. Protocol invariant failures still fail the job. The sweep binary remains a bench; do not golden hop‰ or airtime.
