// SPDX-License-Identifier: MIT OR Apache-2.0
use aes::{Aes128, Aes256};
use ctr::Ctr32BE;
use ctr::cipher::{KeyIvInit, StreamCipher, generic_array::GenericArray};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::psk::{ExpandedPsk, PskError, expand_psk};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptError {
    InvalidKey,
    Keystream,
}

/// 16-byte AES-CTR IV: `packetId LE | extraNonce LE | fromNode LE | counter=0`.
/// Firmware `30ff12ee` `CryptoEngine.cpp` `initNonce`. `Ctr32BE` owns the last four bytes.
pub const fn init_nonce(packet_id: u32, from: u32, extra_nonce: u32) -> [u8; 16] {
    let [p0, p1, p2, p3] = packet_id.to_le_bytes();
    let [e0, e1, e2, e3] = extra_nonce.to_le_bytes();
    let [f0, f1, f2, f3] = from.to_le_bytes();
    [p0, p1, p2, p3, e0, e1, e2, e3, f0, f1, f2, f3, 0, 0, 0, 0]
}

/// In-place AES-CTR. Empty key is identity. Key length must be 0, 16, or 32.
pub fn apply_ctr(key: &[u8], nonce: &[u8; 16], buf: &mut [u8]) -> Result<(), CryptError> {
    match key.len() {
        0 => Ok(()),
        16 => {
            let mut key = <[u8; 16]>::try_from(key).map_err(|_| CryptError::InvalidKey)?;
            let mut cipher =
                Ctr32BE::<Aes128>::new(&GenericArray::from(key), &GenericArray::from(*nonce));
            key.zeroize();
            cipher
                .try_apply_keystream(buf)
                .map_err(|_| CryptError::Keystream)
        }
        32 => {
            let mut key = <[u8; 32]>::try_from(key).map_err(|_| CryptError::InvalidKey)?;
            let mut cipher =
                Ctr32BE::<Aes256>::new(&GenericArray::from(key), &GenericArray::from(*nonce));
            key.zeroize();
            cipher
                .try_apply_keystream(buf)
                .map_err(|_| CryptError::Keystream)
        }
        _ => Err(CryptError::InvalidKey),
    }
}

pub trait InPlaceCrypt {
    fn crypt_in_place(
        &self,
        packet_id: u32,
        from: u32,
        extra_nonce: u32,
        buf: &mut [u8],
    ) -> Result<(), CryptError>;
}

/// Copies ciphertext as plaintext. Used for 0-byte / index-`0x00` channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoopCipher;

impl InPlaceCrypt for NoopCipher {
    fn crypt_in_place(
        &self,
        _packet_id: u32,
        _from: u32,
        _extra_nonce: u32,
        _buf: &mut [u8],
    ) -> Result<(), CryptError> {
        Ok(())
    }
}

#[derive(ZeroizeOnDrop)]
pub struct MeshtasticAesCtr {
    key: ExpandedPsk,
}

impl core::fmt::Debug for MeshtasticAesCtr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MeshtasticAesCtr")
            .field("key", &self.key)
            .finish()
    }
}

impl MeshtasticAesCtr {
    pub fn new(psk: &[u8]) -> Result<Self, PskError> {
        Ok(Self {
            key: expand_psk(psk)?,
        })
    }

    pub fn from_expanded(key: ExpandedPsk) -> Self {
        Self { key }
    }

    pub fn key(&self) -> &ExpandedPsk {
        &self.key
    }
}

impl InPlaceCrypt for MeshtasticAesCtr {
    fn crypt_in_place(
        &self,
        packet_id: u32,
        from: u32,
        extra_nonce: u32,
        buf: &mut [u8],
    ) -> Result<(), CryptError> {
        let nonce = init_nonce(packet_id, from, extra_nonce);
        apply_ctr(self.key.as_bytes(), &nonce, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::psk::{DEFAULT_PSK, ExpandedPsk, PskError};
    use mesh_wire::{Destination, Header, Hops, NodeNum, PacketId};

    const PACKET_ID: u32 = 0x13B2_D662;
    const FROM: u32 = 0x0000_0929;

    fn sample_header() -> Header {
        Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(FROM).expect("from"),
            id: PacketId::new(PACKET_ID),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: mesh_wire::ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        }
    }

    #[test]
    fn nonce_matches_init_nonce_layout() {
        struct Case {
            name: &'static str,
            extra: u32,
            want: [u8; 16],
        }
        let extra = 0x89AB_CDEF;
        let cases = [
            Case {
                name: "extra0",
                extra: 0,
                want: [
                    0x62, 0xd6, 0xb2, 0x13, 0x00, 0x00, 0x00, 0x00, 0x29, 0x09, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00,
                ],
            },
            Case {
                name: "extra",
                extra,
                want: [
                    0x62, 0xd6, 0xb2, 0x13, 0xef, 0xcd, 0xab, 0x89, 0x29, 0x09, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00,
                ],
            },
        ];
        for case in cases {
            assert_eq!(
                init_nonce(PACKET_ID, FROM, case.extra),
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn header_fields_feed_the_same_nonce() {
        let header = sample_header();
        let packet_id = PacketId::to_wire(header.id);
        let nonce = init_nonce(packet_id, header.from.get(), 0);
        assert_eq!(nonce, init_nonce(PACKET_ID, FROM, 0));
    }

    #[test]
    fn noop_leaves_bytes_alone() {
        let mut buf = *b"hi";
        NoopCipher.crypt_in_place(1, 2, 3, &mut buf).expect("noop");
        assert_eq!(&buf, b"hi");
    }

    #[test]
    fn empty_key_matches_noop() {
        let mut a = [1u8, 2, 3, 4];
        let mut b = a;
        MeshtasticAesCtr::new(&[])
            .expect("empty")
            .crypt_in_place(PACKET_ID, FROM, 0, &mut a)
            .expect("crypt");
        NoopCipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut b)
            .expect("noop");
        assert_eq!(a, b);
    }

    #[test]
    fn round_trip_default_psk() {
        let cipher = MeshtasticAesCtr::new(&[0x01]).expect("psk");
        let mut buf = [0u8; 64];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = i as u8;
        }
        let plain = buf;
        cipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut buf)
            .expect("enc");
        assert_ne!(buf, plain);
        cipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut buf)
            .expect("dec");
        assert_eq!(buf, plain);
    }

    #[test]
    fn extra_nonce_changes_keystream() {
        let cipher = MeshtasticAesCtr::new(&DEFAULT_PSK).expect("psk");
        let mut a = [0x55u8; 17];
        let mut b = a;
        cipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut a)
            .expect("a");
        cipher
            .crypt_in_place(PACKET_ID, FROM, 1, &mut b)
            .expect("b");
        assert_ne!(a, b);
    }

    #[test]
    fn apply_ctr_rejects_wrong_key_len() {
        let nonce = init_nonce(1, 2, 0);
        struct Case {
            name: &'static str,
            key: &'static [u8],
            want: Result<(), CryptError>,
        }
        let cases = [
            Case {
                name: "empty_identity",
                key: &[],
                want: Ok(()),
            },
            Case {
                name: "len_15",
                key: &[0xAA; 15],
                want: Err(CryptError::InvalidKey),
            },
            Case {
                name: "len_7",
                key: &[0xAA; 7],
                want: Err(CryptError::InvalidKey),
            },
        ];
        for case in cases {
            let mut buf = [0u8; 4];
            assert_eq!(
                apply_ctr(case.key, &nonce, &mut buf),
                case.want,
                "case: {}",
                case.name
            );
        }
    }

    #[test]
    fn new_rejects_invalid_psk() {
        assert_eq!(
            MeshtasticAesCtr::new(&[0x0B]).map(|_| ()),
            Err(PskError::InvalidShortIndex(0x0B))
        );
        assert_eq!(
            MeshtasticAesCtr::new(&[0xAA; 3]).map(|_| ()),
            Err(PskError::InvalidLength(3))
        );
        let cipher = MeshtasticAesCtr::from_expanded(ExpandedPsk::None);
        assert_eq!(cipher.key(), &ExpandedPsk::None);
        let mut buf = *b"hi";
        cipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut buf)
            .expect("none");
        assert_eq!(&buf, b"hi");
    }
}
