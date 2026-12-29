// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_wire::{ChannelHash, Header};

use crate::store::NodeRecord;

/// AES-CTR payload is at most the on-air payload.
pub const PAYLOAD_CAP: usize = mesh_wire::MAX_PAYLOAD;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySlot {
    Channel(u8),
    Peer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealError {
    Buffer,
    Key,
}

#[derive(Clone, Copy, Debug)]
pub struct PayloadBuf {
    buf: [u8; PAYLOAD_CAP],
    len: u8,
}

impl PayloadBuf {
    pub const fn new() -> Self {
        Self {
            buf: [0; PAYLOAD_CAP],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn capacity(&self) -> usize {
        PAYLOAD_CAP
    }

    pub fn as_slice(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        let len = usize::from(self.len);
        self.buf.get_mut(..len).unwrap_or(&mut [])
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn fill_from_slice(&mut self, src: &[u8]) -> Result<(), SealError> {
        if src.len() > PAYLOAD_CAP {
            return Err(SealError::Buffer);
        }
        let Some(dst) = self.buf.get_mut(..src.len()) else {
            return Err(SealError::Buffer);
        };
        if dst.len() != src.len() {
            return Err(SealError::Buffer);
        }
        dst.copy_from_slice(src);
        self.len = u8::try_from(src.len()).map_err(|_| SealError::Buffer)?;
        Ok(())
    }
}

impl Default for PayloadBuf {
    fn default() -> Self {
        Self::new()
    }
}

pub trait Cipher {
    /// Returns [`None`] when the frame is opaque.
    fn open(
        &mut self,
        header: &Header,
        sealed: &[u8],
        sender: Option<&NodeRecord>,
        plain: &mut PayloadBuf,
        is_valid: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Option<KeySlot>;

    fn seal(
        &mut self,
        key: KeySlot,
        header: &Header,
        recipient: Option<&NodeRecord>,
        salt: u32,
        payload: &mut PayloadBuf,
    ) -> Result<ChannelHash, SealError>;
}

/// Copies ciphertext as plaintext.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopCipher;

impl Cipher for NoopCipher {
    fn open(
        &mut self,
        _header: &Header,
        sealed: &[u8],
        _sender: Option<&NodeRecord>,
        plain: &mut PayloadBuf,
        is_valid: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Option<KeySlot> {
        plain.fill_from_slice(sealed).ok()?;
        if is_valid(plain.as_slice()) {
            Some(KeySlot::Channel(0))
        } else {
            None
        }
    }

    fn seal(
        &mut self,
        _key: KeySlot,
        _header: &Header,
        _recipient: Option<&NodeRecord>,
        _salt: u32,
        _payload: &mut PayloadBuf,
    ) -> Result<ChannelHash, SealError> {
        Ok(ChannelHash::new(0))
    }
}

/// Channel PSK wrapping [`mesh_crypto::MeshtasticAesCtr`].
pub struct ChannelCipher {
    inner: mesh_crypto::MeshtasticAesCtr,
    hash: ChannelHash,
}

impl ChannelCipher {
    pub fn psk(name: &str, psk: &[u8]) -> Result<Self, mesh_crypto::PskError> {
        let inner = mesh_crypto::MeshtasticAesCtr::new(psk)?;
        let hash = mesh_crypto::channel_hash(name, inner.key().as_bytes());
        Ok(Self { inner, hash })
    }

    pub fn hash(&self) -> ChannelHash {
        self.hash
    }
}

impl Cipher for ChannelCipher {
    fn open(
        &mut self,
        header: &Header,
        sealed: &[u8],
        _sender: Option<&NodeRecord>,
        plain: &mut PayloadBuf,
        is_valid: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Option<KeySlot> {
        use mesh_crypto::InPlaceCrypt;
        use mesh_wire::PacketId;
        plain.fill_from_slice(sealed).ok()?;
        self.inner
            .crypt_in_place(
                PacketId::to_wire(header.id),
                header.from.get(),
                0,
                plain.as_mut_slice(),
            )
            .ok()?;
        if is_valid(plain.as_slice()) {
            Some(KeySlot::Channel(0))
        } else {
            None
        }
    }

    fn seal(
        &mut self,
        _key: KeySlot,
        header: &Header,
        _recipient: Option<&NodeRecord>,
        salt: u32,
        payload: &mut PayloadBuf,
    ) -> Result<ChannelHash, SealError> {
        use mesh_crypto::InPlaceCrypt;
        use mesh_wire::PacketId;
        self.inner
            .crypt_in_place(
                PacketId::to_wire(header.id),
                header.from.get(),
                salt,
                payload.as_mut_slice(),
            )
            .map_err(|_| SealError::Key)?;
        Ok(self.hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_wire::{Destination, Hops, NodeNum, PacketId};

    fn header() -> Header {
        Header {
            to: Destination::BROADCAST,
            from: NodeNum::new(2).expect("node"),
            id: PacketId::new(1),
            hop_limit: Hops::DEFAULT,
            hop_start: Hops::DEFAULT,
            want_ack: false,
            via_mqtt: false,
            channel: ChannelHash::new(8),
            next_hop: None,
            relay_node: None,
        }
    }

    #[test]
    fn payload_buf_rejects_over_capacity() {
        let mut buf = PayloadBuf::new();
        assert_eq!(buf.capacity(), PAYLOAD_CAP);
        assert!(buf.is_empty());
        let too_big = [0u8; PAYLOAD_CAP + 1];
        assert_eq!(buf.fill_from_slice(&too_big), Err(SealError::Buffer));
        buf.fill_from_slice(b"ok").expect("fill");
        assert_eq!(buf.as_slice(), b"ok");
        buf.clear();
        assert!(buf.is_empty());
    }

    #[test]
    fn noop_open_copies_when_valid() {
        let mut cipher = NoopCipher;
        let mut plain = PayloadBuf::new();
        let mut valid = |bytes: &[u8]| bytes == b"hi";
        let slot = cipher.open(&header(), b"hi", None, &mut plain, &mut valid);
        assert_eq!(slot, Some(KeySlot::Channel(0)));
        assert_eq!(plain.as_slice(), b"hi");
    }

    #[test]
    fn noop_open_is_opaque_when_invalid() {
        let mut cipher = NoopCipher;
        let mut plain = PayloadBuf::new();
        let mut valid = |_bytes: &[u8]| false;
        assert_eq!(
            cipher.open(&header(), b"hi", None, &mut plain, &mut valid),
            None
        );
    }

    #[test]
    fn ctr_ccm_and_pki_shaped_ciphers_fit_the_trait() {
        struct Ctr;
        struct Ccm;
        struct Pki;
        fn accept(_: &mut impl Cipher) {}
        impl Cipher for Ctr {
            fn open(
                &mut self,
                header: &Header,
                sealed: &[u8],
                sender: Option<&NodeRecord>,
                plain: &mut PayloadBuf,
                is_valid: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Option<KeySlot> {
                NoopCipher.open(header, sealed, sender, plain, is_valid)
            }
            fn seal(
                &mut self,
                key: KeySlot,
                header: &Header,
                recipient: Option<&NodeRecord>,
                salt: u32,
                payload: &mut PayloadBuf,
            ) -> Result<ChannelHash, SealError> {
                NoopCipher.seal(key, header, recipient, salt, payload)
            }
        }
        impl Cipher for Ccm {
            fn open(
                &mut self,
                header: &Header,
                sealed: &[u8],
                sender: Option<&NodeRecord>,
                plain: &mut PayloadBuf,
                is_valid: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Option<KeySlot> {
                NoopCipher.open(header, sealed, sender, plain, is_valid)
            }
            fn seal(
                &mut self,
                key: KeySlot,
                header: &Header,
                recipient: Option<&NodeRecord>,
                salt: u32,
                payload: &mut PayloadBuf,
            ) -> Result<ChannelHash, SealError> {
                let _ = (key, header, recipient, salt, payload);
                Ok(ChannelHash::new(0xAE))
            }
        }
        impl Cipher for Pki {
            fn open(
                &mut self,
                _header: &Header,
                _sealed: &[u8],
                sender: Option<&NodeRecord>,
                _plain: &mut PayloadBuf,
                _is_valid: &mut dyn FnMut(&[u8]) -> bool,
            ) -> Option<KeySlot> {
                sender.map(|_| KeySlot::Peer)
            }
            fn seal(
                &mut self,
                key: KeySlot,
                _header: &Header,
                _recipient: Option<&NodeRecord>,
                _salt: u32,
                _payload: &mut PayloadBuf,
            ) -> Result<ChannelHash, SealError> {
                match key {
                    KeySlot::Peer => Ok(ChannelHash::new(0)),
                    KeySlot::Channel(_) => Err(SealError::Key),
                }
            }
        }
        accept(&mut Ctr);
        accept(&mut Ccm);
        accept(&mut Pki);
        accept(&mut NoopCipher);
    }

    #[test]
    fn channel_cipher_seal_open_round_trip() {
        let mut cipher = ChannelCipher::psk("LongFast", &[1]).expect("psk");
        assert_eq!(cipher.hash(), ChannelHash::new(8));
        let mut payload = PayloadBuf::new();
        payload.fill_from_slice(b"hello").expect("fill");
        let h = header();
        let hash = cipher
            .seal(KeySlot::Channel(0), &h, None, 0, &mut payload)
            .expect("seal");
        assert_eq!(hash, ChannelHash::new(8));
        assert_ne!(payload.as_slice(), b"hello");
        let mut sealed = [0u8; PAYLOAD_CAP];
        let n = payload.len();
        sealed
            .get_mut(..n)
            .expect("sealed")
            .copy_from_slice(payload.as_slice());
        let sealed = sealed.get(..n).expect("ct");
        let mut plain = PayloadBuf::new();
        let mut valid = |bytes: &[u8]| bytes == b"hello";
        assert_eq!(
            cipher.open(&h, sealed, None, &mut plain, &mut valid),
            Some(KeySlot::Channel(0))
        );
        assert_eq!(plain.as_slice(), b"hello");
        let mut invalid = |_bytes: &[u8]| false;
        let mut discarded = PayloadBuf::new();
        assert_eq!(
            cipher.open(&h, sealed, None, &mut discarded, &mut invalid),
            None
        );
    }
}
