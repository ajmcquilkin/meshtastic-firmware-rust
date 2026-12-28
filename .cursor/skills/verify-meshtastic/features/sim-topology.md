# Simulated managed flood

`shells/sim` is an in-process discrete-event mesh. Same `Node::step` as the host and Embassy. No sockets, no async.

## Sub-features

- `sim-direct` two-node LongFast AES text.
- `sim-chain` A-B-C hop decrement and `relay_node`.
- `sim-diamond` duplicate suppression with a bounded TX count.
- `sim-psk` wrong PSK does not decrypt as text.
- `sim-det` one seed, one TX history.

## How to get to it (user POV)

- Run `cargo test -p mesh-sim --locked` from the repo root.

## Driving it with cargo

Preconditions:

- `./scripts/verify.sh` already green, or at least `cargo test -p mesh-sim --locked -- --list` shows seven tests.

- **Suite.** Run `cargo test -p mesh-sim --locked -- --nocapture`. All seven tests in `shells/sim/tests/e2e.rs` pass.
- **Chain.** Run `cargo test -p mesh-sim --locked three_node_chain -- --nocapture`. C decrypts `ping`; hop_limit is default minus one; `relay_node` is B.
- **Proof.** Transcript names `three_node_chain_decrements_hop_limit_and_sets_relay_node`, `four_node_diamond_suppresses_duplicates_and_bounds_tx`, `wrong_psk_is_rejected`, `one_seed_gives_one_history`.

## Gotchas

- This is not a live UDP proof. Relays here do not exercise `mesh-driver` or Tokio.
- Do not treat a unit test in `crates/router` as a topology proof; drive `mesh-sim` e2e.
