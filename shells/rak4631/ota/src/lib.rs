// SPDX-License-Identifier: MIT OR Apache-2.0
//! MOTA image receive, CRC, and Ed25519 header parse.

#![no_std]

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod crc;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod header;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod session;

pub use crc::crc32;
pub use header::{HEADER_LEN, Header, MAGIC, PUBKEY_LEN, SIGNATURE_LEN, VERSION};
pub use session::{
    ACTIVE_BYTES, FirmwareSink, ImageSource, OtaSession, PAGE_BYTES, read_exact, receive,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
pub enum OtaError {
    Empty,
    Oversize,
    Truncated,
    Align,
    Write,
    Crc,
    Signature,
    Magic,
    Version,
    Source,
    Busy,
}

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
impl OtaError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Oversize => "oversize",
            Self::Truncated => "trunc",
            Self::Align => "align",
            Self::Write => "write",
            Self::Crc => "crc",
            Self::Signature => "sig",
            Self::Magic => "magic",
            Self::Version => "version",
            Self::Source => "source",
            Self::Busy => "busy",
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
    use pollster::block_on;
    use sha2::{Digest, Sha512};
    use std::vec::Vec;

    const MAX: usize = 1024;

    struct FakeFlash {
        buf: [u8; MAX],
        writes: Vec<(usize, usize)>,
        marked: bool,
        fail_write: bool,
        expected_pk: [u8; PUBKEY_LEN],
    }

    impl FakeFlash {
        fn new(pk: [u8; PUBKEY_LEN]) -> Self {
            Self {
                buf: [0xFF; MAX],
                writes: Vec::new(),
                marked: false,
                fail_write: false,
                expected_pk: pk,
            }
        }
    }

    impl FirmwareSink for FakeFlash {
        async fn write_firmware(&mut self, offset: usize, data: &[u8]) -> Result<(), OtaError> {
            if self.fail_write {
                return Err(OtaError::Write);
            }
            if offset % 4 != 0 || data.len() % 4 != 0 || data.is_empty() {
                return Err(OtaError::Align);
            }
            let end = offset.checked_add(data.len()).ok_or(OtaError::Oversize)?;
            let dst = self.buf.get_mut(offset..end).ok_or(OtaError::Oversize)?;
            dst.copy_from_slice(data);
            self.writes.push((offset, data.len()));
            Ok(())
        }

        async fn verify_and_mark_updated(
            &mut self,
            public_key: &[u8; PUBKEY_LEN],
            signature: &[u8; SIGNATURE_LEN],
            update_len: u32,
        ) -> Result<(), OtaError> {
            let len = usize::try_from(update_len).map_err(|_| OtaError::Oversize)?;
            let image = self.buf.get(..len).ok_or(OtaError::Oversize)?;
            let digest = Sha512::digest(image);
            let pk = VerifyingKey::from_bytes(public_key).map_err(|_| OtaError::Signature)?;
            let sig = ed25519_dalek::Signature::from_bytes(signature);
            pk.verify(&digest, &sig).map_err(|_| OtaError::Signature)?;
            if public_key != &self.expected_pk {
                return Err(OtaError::Signature);
            }
            self.marked = true;
            Ok(())
        }
    }

    struct ChunkSrc<'a> {
        data: &'a [u8],
        off: usize,
        chunk: usize,
    }

    impl ImageSource for ChunkSrc<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, OtaError> {
            if self.off >= self.data.len() {
                return Ok(0);
            }
            let left = self.data.len().saturating_sub(self.off);
            let n = core::cmp::min(core::cmp::min(buf.len(), left), self.chunk);
            let src = self
                .data
                .get(self.off..self.off.saturating_add(n))
                .ok_or(OtaError::Align)?;
            let dst = buf.get_mut(..n).ok_or(OtaError::Align)?;
            dst.copy_from_slice(src);
            self.off = self.off.saturating_add(n);
            Ok(n)
        }
    }

    fn keypair() -> (SigningKey, [u8; PUBKEY_LEN]) {
        let sk = SigningKey::from_bytes(&[0xA5; 32]);
        let pk = sk.verifying_key().to_bytes();
        (sk, pk)
    }

    fn sign(sk: &SigningKey, image: &[u8]) -> [u8; SIGNATURE_LEN] {
        let digest = Sha512::digest(image);
        sk.sign(&digest).to_bytes()
    }

    fn header_for(sk: &SigningKey, image: &[u8]) -> Header {
        Header {
            image_len: u32::try_from(image.len()).expect("len"),
            crc32: crc32(image),
            signature: sign(sk, image),
        }
    }

    fn run_receive(
        image: &[u8],
        chunk: usize,
        flash: FakeFlash,
        hdr: &Header,
        pk: &[u8; PUBKEY_LEN],
    ) -> (Result<(), OtaError>, FakeFlash) {
        let mut src = ChunkSrc {
            data: image,
            off: 0,
            chunk,
        };
        let mut marked_flash = flash;
        let result = block_on(receive(
            &mut src,
            &mut marked_flash,
            image.len(),
            MAX,
            hdr.crc32,
            pk,
            &hdr.signature,
        ));
        (result, marked_flash)
    }

    impl FirmwareSink for &mut FakeFlash {
        async fn write_firmware(&mut self, offset: usize, data: &[u8]) -> Result<(), OtaError> {
            FakeFlash::write_firmware(self, offset, data).await
        }

        async fn verify_and_mark_updated(
            &mut self,
            public_key: &[u8; PUBKEY_LEN],
            signature: &[u8; SIGNATURE_LEN],
            update_len: u32,
        ) -> Result<(), OtaError> {
            FakeFlash::verify_and_mark_updated(self, public_key, signature, update_len).await
        }
    }

    #[test]
    fn good_signed_image_unaligned_chunks() {
        let (sk, pk) = keypair();
        let image: Vec<u8> = (0..300).map(|i| i as u8).collect();
        let hdr = header_for(&sk, &image);
        for chunk in [1usize, 3, 7, 17, 64, 255, 256, 512] {
            let (result, flash) = run_receive(&image, chunk, FakeFlash::new(pk), &hdr, &pk);
            assert_eq!(result, Ok(()), "chunk={chunk}");
            assert!(flash.marked, "chunk={chunk}");
            assert_eq!(&flash.buf[..image.len()], image.as_slice());
            for (off, len) in &flash.writes {
                assert_eq!(off % 4, 0, "offset {off}");
                assert_eq!(len % 4, 0, "len {len}");
            }
            let last = flash.writes.last().expect("write");
            if image.len() % 4 != 0 {
                assert!(last.1 >= 4);
            }
        }
    }

    #[test]
    fn truncation_does_not_mark() {
        let (sk, pk) = keypair();
        let image: Vec<u8> = (0..200).map(|i| i as u8).collect();
        let hdr = header_for(&sk, &image);
        let mut src = ChunkSrc {
            data: image.get(..50).expect("prefix"),
            off: 0,
            chunk: 8,
        };
        let mut flash = FakeFlash::new(pk);
        let err = block_on(receive(
            &mut src,
            &mut flash,
            image.len(),
            MAX,
            hdr.crc32,
            &pk,
            &hdr.signature,
        ));
        assert_eq!(err, Err(OtaError::Truncated));
        assert!(!flash.marked);
    }

    #[test]
    fn oversize_rejected_at_begin() {
        let flash = FakeFlash::new([0; 32]);
        let err = OtaSession::begin(flash, MAX + 1, MAX).err();
        assert_eq!(err, Some(OtaError::Oversize));
    }

    #[test]
    fn extra_bytes_after_len_are_oversize() {
        let (sk, pk) = keypair();
        let image: Vec<u8> = (0..16).map(|i| i as u8).collect();
        let _hdr = header_for(&sk, &image);
        let mut session = OtaSession::begin(FakeFlash::new(pk), image.len(), MAX).expect("begin");
        block_on(session.write(&image)).expect("write");
        let err = block_on(session.write(&[0xAA]));
        assert_eq!(err, Err(OtaError::Oversize));
    }

    #[test]
    fn tampered_payload_fails_crc_or_sig_without_mark() {
        let (sk, pk) = keypair();
        let mut image: Vec<u8> = (0..128).map(|i| i as u8).collect();
        let hdr = header_for(&sk, &image);
        if let Some(b) = image.get_mut(10) {
            *b ^= 0xFF;
        }
        let (result, flash) = run_receive(&image, 32, FakeFlash::new(pk), &hdr, &pk);
        assert_eq!(result, Err(OtaError::Crc));
        assert!(!flash.marked);
    }

    #[test]
    fn tampered_matching_crc_fails_signature() {
        let (sk, pk) = keypair();
        let original: Vec<u8> = (0..128).map(|i| i as u8).collect();
        let mut image = original.clone();
        if let Some(b) = image.get_mut(10) {
            *b ^= 0xFF;
        }
        let mut hdr = header_for(&sk, &original);
        hdr.crc32 = crc32(&image);
        let (result, flash) = run_receive(&image, 13, FakeFlash::new(pk), &hdr, &pk);
        assert_eq!(result, Err(OtaError::Signature));
        assert!(!flash.marked);
    }

    #[test]
    fn unsigned_zero_signature_rejected() {
        let (_sk, pk) = keypair();
        let image: Vec<u8> = (0..64).map(|i| i as u8).collect();
        let hdr = Header {
            image_len: 64,
            crc32: crc32(&image),
            signature: [0; SIGNATURE_LEN],
        };
        let (result, flash) = run_receive(&image, 64, FakeFlash::new(pk), &hdr, &pk);
        assert_eq!(result, Err(OtaError::Signature));
        assert!(!flash.marked);
    }

    #[test]
    fn missing_header_is_truncated_or_magic() {
        assert_eq!(Header::decode(&[]), Err(OtaError::Truncated));
        let mut buf = [0u8; HEADER_LEN];
        assert_eq!(Header::decode(&buf), Err(OtaError::Magic));
        buf[..4].copy_from_slice(&MAGIC);
        buf[4] = 99;
        assert_eq!(Header::decode(&buf), Err(OtaError::Version));
    }

    #[test]
    fn header_roundtrip() {
        let (sk, _pk) = keypair();
        let image = [7u8; 40];
        let hdr = header_for(&sk, &image);
        let mut buf = [0u8; HEADER_LEN];
        assert_eq!(hdr.encode(&mut buf), Ok(HEADER_LEN));
        assert_eq!(Header::decode(&buf), Ok(hdr));
    }

    #[test]
    fn empty_image_rejected() {
        assert_eq!(
            OtaSession::begin(FakeFlash::new([0; 32]), 0, MAX).err(),
            Some(OtaError::Empty)
        );
    }

    #[test]
    fn write_fail_does_not_mark() {
        let (sk, pk) = keypair();
        let image: Vec<u8> = (0..80).map(|i| i as u8).collect();
        let hdr = header_for(&sk, &image);
        let mut flash = FakeFlash::new(pk);
        flash.fail_write = true;
        let (result, flash) = run_receive(&image, 16, flash, &hdr, &pk);
        assert_eq!(result, Err(OtaError::Write));
        assert!(!flash.marked);
    }
}
