---
name: verify-meshtastic
description: Zero-hardware verification for meshtastic-firmware-rust, plus Cloud VM substitutions for pstack, CreateAgent, /deslop, watch-pr, Docker, and protoc. Use after protocol, sim, or host-shell changes, and on Cloud VMs.
---

# verify-meshtastic

Drive this repo without radios. Proof is command output plus exit codes, never a compile-only pass.

## Cloud VM

pstack assumes a local IDE. On a Cloud VM, make these substitutions:

- **Models.** pstack's default model slugs do not exist in `CreateAgent`. Use the roles in `.cursor/rules/pstack-models.mdc`, and pass the effort through `model_options`.
- **`poteto-agent`.** `CreateAgent` rejects it because it sets `is_background: true`. Omit `subagent_type`. Start the prompt with `Read <path>/worker.md before anything else.` and include the path of `poteto-mode/SKILL.md`. `comment-sicko` works as a `subagent_type`.
- **`/deslop`.** `cursor-team-kit` is not installed. Run `/no-comments`, `/unslop`, and `./scripts/verify.sh` instead.
- **`watch-pr`.** It needs `bun`, which is not installed. Use the `cursor-subscriptions` tools and the `get_ci_status` action of `ManagePullRequest`.
- **Docker and `protoc`.** Neither is installed. Run Docker jobs in GitHub Actions.

## Launch

From the repo root. First cargo invocation on a new VM installs `rust-toolchain.toml` (`1.101.0` + `thumbv7em-none-eabihf`).

```bash
./scripts/verify.sh
```

That is the whole static CI gate. It formats, forbids production panics/unwraps/`#[allow]`, cross-checks the six `#![no_std]` crates (`core/*` plus `shells/shared`) for `thumbv7em-none-eabihf --no-default-features`, and runs workspace tests (sim e2e + `mesh-host` 3-process chain).

Real `meshtasticd` UDP interop is a separate GitHub Actions job (`interop`). It needs Docker and is not part of `verify.sh`:

```bash
cargo build -p mesh-host --locked
./scripts/interop.sh
```

That pulls `meshtastic/meshtasticd:beta`, runs portduino `--sim` with `Config.EnableUDP` plus `network.enabled_protocols=1`, and proves both directions on default LongFast/`AQ==` over protobuf `MeshPacket` multicast. `--multicast` joins `224.0.0.69:4403` (2.6/2.7 and current `develop`) and `239.0.0.69:4403` (firmware `30ff12ee`).

Ready: the script exits 0. Teardown: none; it does not leave processes.

For a live CLI drive (not covered by a single `verify.sh` invocation once you want a long-running node):

```bash
cargo build -p mesh-host --locked
# unicast: each node binds 127.0.0.1:0 and prints `bound 127.0.0.1:<port>` on stderr
# multicast: `--multicast` (both 224.0.0.69 and 239.0.0.69) or `--group 224.0.0.69:4403`
```

Ready: stderr contains `bound ` and `--write-bind` file is non-empty. Isolate concurrent runs with distinct `--write-bind` / `--peer-file` paths under a fresh temp dir, or a unique `--group` port.

## Doctor

```bash
cargo metadata --locked --format-version 1 >/dev/null
cargo check -p mesh-shell-shared --no-default-features --target thumbv7em-none-eabihf
cargo test -p mesh-sim --locked -- --list
cargo test -p mesh-host --locked -- --list
```

Expect `mesh-shell-shared` to check for thumb, `mesh-sim` to list e2e + determinism + random tests, `mesh-host` to list `three_process_chain_relays_encrypted_longfast_text`. If `mesh-host` is missing from workspace members, stop; the host shell is not on this revision.

## Drive

Harness is cargo + `mesh-host` stdio (JSON lines on stdout, `bound …` on stderr). No browser.

1. Static gate: `./scripts/verify.sh`
2. Sim topologies only: `cargo test -p mesh-sim --locked -- --nocapture`
3. Live UDP chain only: `cargo test -p mesh-host --test chain --locked -- --nocapture --exact three_process_chain_relays_encrypted_longfast_text`
4. Real meshtasticd (Docker): `./scripts/interop.sh` — host `--send` text appears on `meshtasticd`'s TCP API, and `meshtasticd --sendtext` appears as `mesh-host` stdout `event=rx`.

Interactive three-node chain (same topology as the test): bind three processes on `127.0.0.1:0`, write bind files, pass `--peer-file` so A↔B↔C. A uses `--send hello --channel LongFast --psk AQ==`. C stdout must contain `{"event":"rx",…,"text":"hello"}` with `"from"` equal to A's `--node-num`.

Do not drive a `mesh-host` you did not start. Kill by pid of the children you spawned, never by process name.

## Evidence

- `./scripts/verify.sh` transcript, exit 0.
- Sim: named tests in `shells/sim/tests/` (chain hop decrement, diamond bound TX, hidden node, random topologies, `determinism.rs`).
- Live: `mesh-host` stdout JSON `event=rx` with the exact text, plus each node's `--write-bind` file showing `127.0.0.1:<ephemeral>`.
- meshtasticd: `./scripts/interop.sh` exit 0, `target/interop-udp-capture.hex` of real `MeshPacket` datagrams, checker log `from=10` for the host-originated text.
- Capture action (the `--send` / test spawn) and the resulting C line, not only “process still running”.
- Keep proof under `/tmp/mesh-verify-$RUN_ID/` (bind files, stdout logs). Cleanup must not delete that directory.

## Cleanup

Kill only the `mesh-host` pids this run spawned (`kill $PID`, then `wait`). Remove this run’s temp bind dir if it is not the evidence dir. Never `pkill mesh-host`.

## Helpers

None. Use `./scripts/verify.sh` and `cargo test -p mesh-host --test chain`.

## Feature map

See [features/README.md](features/README.md). Upkeep: `/maintain-verification-skill` after CLI, sim, or routing changes.
