// SPDX-License-Identifier: MIT OR Apache-2.0

pub const VERIFY_PUBKEY: [u8; 32] = *include_bytes!(concat!(env!("OUT_DIR"), "/ota.pub"));
