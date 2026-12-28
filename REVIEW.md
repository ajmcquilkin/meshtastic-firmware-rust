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

Generated-code crates (for example future `micropb` output) that expand `#[allow(...)]` must be their own crate. Do not weaken core's `-F` gate to make codegen compile.

## Shell contract tests

Invariants relied on by `core/node` or `shells/shared` go in `shells/shared/src/contract.rs`. Transport- or chip-specific invariants stay in that shell's tests.
