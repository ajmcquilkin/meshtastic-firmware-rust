# Meshtastic Rust verification map

Zero-hardware proofs for the `#![no_std]` core, the discrete-event simulator, and the localhost UDP host shell.

## Baseline preconditions

- Work from the repository root with `rust-toolchain.toml` honored.
- Run `./scripts/verify.sh` as the default gate; it includes sim e2e and the `mesh-host` chain.
- For a live CLI drive, create a disposable directory (`/tmp/mesh-verify-$RUN_ID`) for `--write-bind` / `--peer-file`.
- Never attach to a `mesh-host` this run did not spawn.

## Driving conventions

- Static/sim proof is cargo output and exit codes.
- Host proof is stderr `bound <addr>` plus stdout JSON lines (`event=sent` / `event=rx`).
- Treat flag names as literal: `--channel LongFast`, `--psk AQ==`, `--bind 127.0.0.1:0`.

## Features

- [Static no_std gate](./static-gate.md) — `./scripts/verify.sh` and thumb cross-check.
- [Simulated managed flood](./sim-topology.md) — `shells/sim` topology suite.
- [UDP virtual mesh](./udp-virtual-mesh.md) — live 3-process `mesh-host` chain over localhost UDP, plus Docker `meshtasticd` MeshPacket interop.
