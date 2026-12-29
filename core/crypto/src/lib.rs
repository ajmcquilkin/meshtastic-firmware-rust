// SPDX-License-Identifier: MIT OR Apache-2.0
//! Channel PSK expansion, hash, and AES-CTR matching Meshtastic firmware `30ff12ee`.
#![no_std]
#![forbid(unsafe_code)]

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod ctr;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod psk;

pub use ctr::{CryptError, InPlaceCrypt, MeshtasticAesCtr, NoopCipher, apply_ctr, init_nonce};
pub use psk::{
    DEFAULT_PSK, ExpandedPsk, PskError, SHORT_PSK_MAX, channel_hash, channel_hash_aead, expand_psk,
    expand_short_psk, xor_hash,
};
