# UDP virtual mesh

`mesh-host` binds UDP, runs `mesh_shell_shared::run` on a Tokio `LocalSet`, and floods AES-CTR LongFast text as protobuf `meshtastic.MeshPacket` (encrypted payload). Unicast `--peer` is the isolated 3-process chain. `--multicast` joins `224.0.0.69:4403` and `239.0.0.69:4403` (meshtasticd) with self-echo filtering by `from`.

## Sub-features

- `host-bind` `--bind 127.0.0.1:0` writes the ephemeral port.
- `host-send` `--send` / stdin JSON `{"send":"…"}` originates broadcast text.
- `host-rx` stdout JSON `{"event":"rx","from":…,"text":"…"}` after decrypt.
- `host-relay` B forwards ciphertext so C hears a packet C is not UDP-peered to A for.
- `host-mcast` two processes on one `--group` deliver; the sender does not `event=rx` its own frame.
- `host-meshtasticd` Docker `meshtastic/meshtasticd:beta` `--sim` + `EnableUDP` exchanges LongFast/`AQ==` text both ways (`./scripts/interop.sh`).

## How to get to it (user POV)

- Automated: `cargo test -p mesh-host --test chain --locked`.
- Manual: three `mesh-host` processes, `--write-bind` / `--peer-file`, `--channel LongFast --psk AQ==`.

## Driving it with cargo

Preconditions:

- Disposable dir `/tmp/mesh-verify-$RUN_ID`.
- Binary `cargo build -p mesh-host --locked`.
- Topology A↔B↔C only (C has no `--peer` to A).

- **Automated chain.** Run `cargo test -p mesh-host --test chain --locked -- --nocapture --exact three_process_chain_relays_encrypted_longfast_text`. Passes in ≤12s. C stdout contains `"text":"hello-chain"` and `"from":10`.
- **Manual bind.** Start C, B, A with `--bind 127.0.0.1:0 --write-bind $DIR/{c,b,a}.bind` and `--peer-file` the neighbor bind files. Each stderr line `bound 127.0.0.1:<port>` matches the bind file.
- **Manual send.** A `--send hello --listen --channel LongFast --psk AQ==`. C prints `{"event":"rx",…,"text":"hello"}`.
- **Proof.** Save C stdout and the three bind files. The message text matches bytes originated by A. A timeout with no rx line is a failure, not a skip.

## Gotchas

- Peer files must exist before a node originates; the binary waits up to 8s then exits.
- UDP datagrams are nanopb `MeshPacket` with `encrypted` (firmware `30ff12ee` `UdpMulticastHandler.h`). `decoded` is ignored on RX. Groups: `224.0.0.69:4403` (2.6/2.7, current `develop`) and `239.0.0.69:4403` (`30ff12ee`).
- meshtasticd needs `Config.EnableUDP: true` (or `network.enabled_protocols` UDP_BROADCAST) and a LoRa region before it will TX.
- `--psk AQ==` is short-index 1 (default LongFast). A different PSK on C yields no `event=rx` text.
- Kill by spawned pid. Relays keep running until SIGTERM even after stdin EOF.
