// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![allow(dead_code, reason = "micropb-gen emits unused variants and accessors")]
#![allow(
    unused_imports,
    reason = "micropb-gen imports PbMap/PbString for every message"
)]
#![allow(
    nonstandard_style,
    reason = "micropb-gen suffixes package modules with _"
)]
#![allow(
    irrefutable_let_patterns,
    reason = "micropb-gen oneof match is irrefutable when only Encrypted is generated"
)]
#![allow(
    unused_variables,
    reason = "micropb-gen compute_size binds unused val_ref on some oneof arms"
)]
#![allow(clippy::all, reason = "micropb-gen output is not hand-written")]

include!(concat!(env!("OUT_DIR"), "/meshtastic.rs"));

pub mod meshrs {
    include!(concat!(env!("OUT_DIR"), "/meshrs.rs"));
}
