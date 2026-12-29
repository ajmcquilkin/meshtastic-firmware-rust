// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::ChannelHash;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Default LongFast PSK (`AQ==` index 1). Firmware `30ff12ee` `Channels.h` `defaultpsk`.
pub const DEFAULT_PSK: [u8; 16] = [
    0xd4, 0xf1, 0xbb, 0x3a, 0x20, 0x29, 0x07, 0x59, 0xf0, 0xbc, 0xff, 0xab, 0xcf, 0x4e, 0x69, 0x01,
];

/// Largest 1-byte PSK index this crate expands. Firmware accepts `1..=255`.
pub const SHORT_PSK_MAX: u8 = 0x0A;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PskError {
    InvalidLength(usize),
    InvalidShortIndex(u8),
}

#[derive(Clone, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub enum ExpandedPsk {
    None,
    Aes128([u8; 16]),
    Aes256([u8; 32]),
}

impl ExpandedPsk {
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::None => &[],
            Self::Aes128(key) => key.as_slice(),
            Self::Aes256(key) => key.as_slice(),
        }
    }
}

impl core::fmt::Debug for ExpandedPsk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Aes128(_) => f.write_str("Aes128"),
            Self::Aes256(_) => f.write_str("Aes256"),
        }
    }
}

/// Expand a 1-byte PSK index. `0` is no encryption. `1..=SHORT_PSK_MAX` bump `DEFAULT_PSK`'s last byte.
pub const fn expand_short_psk(index: u8) -> Option<[u8; 16]> {
    if index == 0 || index > SHORT_PSK_MAX {
        return None;
    }
    Some(bump_default_psk(index.wrapping_sub(1)))
}

const fn bump_default_psk(delta: u8) -> [u8; 16] {
    let [
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8,
        a9,
        a10,
        a11,
        a12,
        a13,
        a14,
        last,
    ] = DEFAULT_PSK;
    [
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8,
        a9,
        a10,
        a11,
        a12,
        a13,
        a14,
        last.wrapping_add(delta),
    ]
}

/// Expand a raw channel PSK. Accepts empty, 1-byte `0x00..=0x0A`, 16-byte AES-128, or 32-byte AES-256.
pub fn expand_psk(psk: &[u8]) -> Result<ExpandedPsk, PskError> {
    match psk.len() {
        0 => Ok(ExpandedPsk::None),
        1 => {
            let Some(&index) = psk.first() else {
                return Err(PskError::InvalidLength(1));
            };
            if index == 0 {
                return Ok(ExpandedPsk::None);
            }
            match expand_short_psk(index) {
                Some(key) => Ok(ExpandedPsk::Aes128(key)),
                None => Err(PskError::InvalidShortIndex(index)),
            }
        }
        16 => match <[u8; 16]>::try_from(psk) {
            Ok(key) => Ok(ExpandedPsk::Aes128(key)),
            Err(_) => Err(PskError::InvalidLength(16)),
        },
        32 => match <[u8; 32]>::try_from(psk) {
            Ok(key) => Ok(ExpandedPsk::Aes256(key)),
            Err(_) => Err(PskError::InvalidLength(32)),
        },
        n => Err(PskError::InvalidLength(n)),
    }
}

pub fn xor_hash(bytes: &[u8]) -> u8 {
    let mut h = 0u8;
    for b in bytes {
        h ^= *b;
    }
    h
}

/// `xorHash(name) ^ xorHash(expanded_psk)`. Firmware `Channels.cpp` `hashFor`.
pub fn channel_hash(name: &str, psk: &[u8]) -> ChannelHash {
    ChannelHash::new(xor_hash(name.as_bytes()) ^ xor_hash(psk))
}

/// Channel hash with the AEAD discriminator (`^ 0xAE`).
pub fn channel_hash_aead(name: &str, psk: &[u8]) -> ChannelHash {
    ChannelHash::new(channel_hash(name, psk).as_u8() ^ 0xAE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_psk_matches_firmware() {
        assert_eq!(
            DEFAULT_PSK,
            [
                0xd4, 0xf1, 0xbb, 0x3a, 0x20, 0x29, 0x07, 0x59, 0xf0, 0xbc, 0xff, 0xab, 0xcf, 0x4e,
                0x69, 0x01
            ]
        );
    }

    #[test]
    fn expand_psk_table() {
        const K16: [u8; 16] = [0x11; 16];
        const K32: [u8; 32] = [0x22; 32];
        struct Case {
            name: &'static str,
            psk: &'static [u8],
            want: Result<ExpandedPsk, PskError>,
        }
        let cases = [
            Case {
                name: "empty",
                psk: &[],
                want: Ok(ExpandedPsk::None),
            },
            Case {
                name: "index_zero",
                psk: &[0x00],
                want: Ok(ExpandedPsk::None),
            },
            Case {
                name: "index_one",
                psk: &[0x01],
                want: Ok(ExpandedPsk::Aes128(DEFAULT_PSK)),
            },
            Case {
                name: "index_out_of_range",
                psk: &[0x0B],
                want: Err(PskError::InvalidShortIndex(0x0B)),
            },
            Case {
                name: "index_ff",
                psk: &[0xFF],
                want: Err(PskError::InvalidShortIndex(0xFF)),
            },
            Case {
                name: "aes128",
                psk: &K16,
                want: Ok(ExpandedPsk::Aes128(K16)),
            },
            Case {
                name: "aes256",
                psk: &K32,
                want: Ok(ExpandedPsk::Aes256(K32)),
            },
            Case {
                name: "len_2",
                psk: &[0xAB, 0xAB],
                want: Err(PskError::InvalidLength(2)),
            },
            Case {
                name: "len_15",
                psk: &[0xAB; 15],
                want: Err(PskError::InvalidLength(15)),
            },
        ];
        for case in cases {
            assert_eq!(expand_psk(case.psk), case.want, "case: {}", case.name);
        }
        assert_eq!(expand_short_psk(0), None);
        assert_eq!(expand_short_psk(1), Some(DEFAULT_PSK));
        assert_eq!(expand_short_psk(0x0B), None);
    }

    #[test]
    fn short_indices_bump_last_byte() {
        for index in 1..=SHORT_PSK_MAX {
            let key = expand_short_psk(index).expect("index");
            let [.., last] = key;
            let [.., base] = DEFAULT_PSK;
            assert_eq!(last, base.wrapping_add(index - 1));
            assert_eq!(expand_psk(&[index]), Ok(ExpandedPsk::Aes128(key)));
        }
        let key2 = expand_short_psk(2).expect("2");
        let [.., last] = key2;
        assert_eq!(last, 0x02);
    }

    #[test]
    fn short_index_out_of_range_is_error() {
        assert_eq!(expand_short_psk(0x0B), None);
        assert_eq!(expand_short_psk(0xFF), None);
        assert_eq!(expand_psk(&[0x0B]), Err(PskError::InvalidShortIndex(0x0B)));
        assert_eq!(expand_psk(&[0xFF]), Err(PskError::InvalidShortIndex(0xFF)));
    }

    #[test]
    fn aes_key_lengths_pass_through() {
        let k16 = [0x11u8; 16];
        let k32 = [0x22u8; 32];
        assert_eq!(expand_psk(&k16), Ok(ExpandedPsk::Aes128(k16)));
        assert_eq!(expand_psk(&k32), Ok(ExpandedPsk::Aes256(k32)));
    }

    #[test]
    fn invalid_lengths_are_rejected() {
        let storage = [0xABu8; 64];
        for n in [2usize, 5, 15, 17, 24, 31, 33, 64] {
            let buf = storage.get(..n).expect("len");
            assert_eq!(expand_psk(buf), Err(PskError::InvalidLength(n)));
        }
    }

    #[test]
    fn long_fast_default_hash_is_eight() {
        assert_eq!(xor_hash(b"LongFast"), 0x0A);
        assert_eq!(xor_hash(&DEFAULT_PSK), 0x02);
        assert_eq!(channel_hash("LongFast", &DEFAULT_PSK).as_u8(), 8);
        let expanded = expand_psk(&[0x01]).expect("psk");
        assert_eq!(channel_hash("LongFast", expanded.as_bytes()).as_u8(), 8);
        assert_eq!(channel_hash("LongFast", &[]).as_u8(), 0x0A);
        assert_eq!(
            channel_hash_aead("LongFast", &DEFAULT_PSK).as_u8(),
            8 ^ 0xAE
        );
    }
}
