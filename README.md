# meshtastic-firmware-rust

Rust implementation of the Meshtastic firmware. A `#![no_std]` core holds the protocol, and shells connect it to radios, sockets, and clocks.

## License

Our code is licensed `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`).

`third_party/meshtastic-protobufs` is GPL-3.0 upstream material referenced solely as a git submodule. Removing the submodule removes all GPL material from this repository. `.proto` files are never vendored or copied outside that submodule.
