# shells/rak4631

Future nRF52840 / Embassy firmware. Excluded from the workspace `Cargo.toml` because it cannot build for the host. It will need its own `Cargo.lock` and `[lints]` table.

Match the per-interface modules used by `shells/sim` and `shells/host` (`radio.rs`, `clock.rs`, `rng.rs`, `node_store.rs`, `client.rs`) and drive `mesh-shell-shared::run`.
