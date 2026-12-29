// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::OtaError;

pub const MAGIC: [u8; 4] = *b"MOTA";
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 80;
pub const SIGNATURE_LEN: usize = 64;
pub const PUBKEY_LEN: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub image_len: u32,
    pub crc32: u32,
    pub signature: [u8; SIGNATURE_LEN],
}

impl Header {
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, OtaError> {
        let buf = out.get_mut(..HEADER_LEN).ok_or(OtaError::Truncated)?;
        if let Some(slot) = buf.get_mut(..4) {
            slot.copy_from_slice(&MAGIC);
        }
        if let Some(slot) = buf.get_mut(4) {
            *slot = VERSION;
        }
        if let Some(slot) = buf.get_mut(5..8) {
            slot.fill(0);
        }
        if let Some(slot) = buf.get_mut(8..12) {
            slot.copy_from_slice(&self.image_len.to_le_bytes());
        }
        if let Some(slot) = buf.get_mut(12..16) {
            slot.copy_from_slice(&self.crc32.to_le_bytes());
        }
        if let Some(slot) = buf.get_mut(16..HEADER_LEN) {
            slot.copy_from_slice(&self.signature);
        }
        Ok(HEADER_LEN)
    }

    pub fn decode(buf: &[u8]) -> Result<Self, OtaError> {
        let buf = buf.get(..HEADER_LEN).ok_or(OtaError::Truncated)?;
        let magic = buf.get(..4).ok_or(OtaError::Truncated)?;
        if magic != MAGIC {
            return Err(OtaError::Magic);
        }
        let version = buf.get(4).copied().ok_or(OtaError::Truncated)?;
        if version != VERSION {
            return Err(OtaError::Version);
        }
        let image_len = u32::from_le_bytes(read4(buf, 8)?);
        let crc32 = u32::from_le_bytes(read4(buf, 12)?);
        if image_len == 0 {
            return Err(OtaError::Empty);
        }
        let mut signature = [0u8; SIGNATURE_LEN];
        let sig = buf.get(16..HEADER_LEN).ok_or(OtaError::Truncated)?;
        signature.copy_from_slice(sig);
        Ok(Self {
            image_len,
            crc32,
            signature,
        })
    }
}

fn read4(buf: &[u8], off: usize) -> Result<[u8; 4], OtaError> {
    let slice = buf
        .get(off..off.saturating_add(4))
        .ok_or(OtaError::Truncated)?;
    let mut out = [0u8; 4];
    out.copy_from_slice(slice);
    Ok(out)
}
