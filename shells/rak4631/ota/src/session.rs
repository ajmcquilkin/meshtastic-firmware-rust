// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::OtaError;
use crate::crc::{CRC32_INIT, crc32_finish, crc32_update};
use crate::header::{PUBKEY_LEN, SIGNATURE_LEN};

pub const PAGE_BYTES: usize = 256;
pub const ACTIVE_BYTES: usize = 392 * 1024;

pub trait FirmwareSink {
    #[expect(
        async_fn_in_trait,
        reason = "OTA is executor-agnostic; host tests and Embassy share one async fn signature"
    )]
    async fn write_firmware(&mut self, offset: usize, data: &[u8]) -> Result<(), OtaError>;

    #[expect(
        async_fn_in_trait,
        reason = "OTA is executor-agnostic; host tests and Embassy share one async fn signature"
    )]
    async fn verify_and_mark_updated(
        &mut self,
        public_key: &[u8; PUBKEY_LEN],
        signature: &[u8; SIGNATURE_LEN],
        update_len: u32,
    ) -> Result<(), OtaError>;
}

pub trait ImageSource {
    #[expect(
        async_fn_in_trait,
        reason = "OTA is executor-agnostic; host tests and Embassy share one async fn signature"
    )]
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, OtaError>;
}

pub struct OtaSession<U> {
    sink: U,
    page: [u8; PAGE_BYTES],
    fill: usize,
    offset: usize,
    remaining: usize,
    len: usize,
    crc: u32,
}

impl<U: FirmwareSink> OtaSession<U> {
    pub fn begin(sink: U, len: usize, max: usize) -> Result<Self, OtaError> {
        if len == 0 {
            return Err(OtaError::Empty);
        }
        if len > max {
            return Err(OtaError::Oversize);
        }
        Ok(Self {
            sink,
            page: [0xFF; PAGE_BYTES],
            fill: 0,
            offset: 0,
            remaining: len,
            len,
            crc: CRC32_INIT,
        })
    }

    pub fn remaining(&self) -> usize {
        self.remaining
    }

    pub async fn write(&mut self, chunk: &[u8]) -> Result<(), OtaError> {
        let mut src_off = 0usize;
        while src_off < chunk.len() {
            if self.remaining == 0 {
                return Err(OtaError::Oversize);
            }
            let avail = chunk.len().saturating_sub(src_off);
            let space = PAGE_BYTES.saturating_sub(self.fill);
            let take = core::cmp::min(self.remaining, core::cmp::min(avail, space));
            let dst = self
                .page
                .get_mut(self.fill..self.fill.saturating_add(take))
                .ok_or(OtaError::Align)?;
            let src = chunk
                .get(src_off..src_off.saturating_add(take))
                .ok_or(OtaError::Align)?;
            dst.copy_from_slice(src);
            self.crc = crc32_update(self.crc, src);
            self.fill = self.fill.saturating_add(take);
            self.remaining = self.remaining.saturating_sub(take);
            src_off = src_off.saturating_add(take);
            if self.fill == PAGE_BYTES || self.remaining == 0 {
                self.flush_page().await?;
            }
        }
        Ok(())
    }

    pub async fn finish(
        mut self,
        public_key: &[u8; PUBKEY_LEN],
        signature: &[u8; SIGNATURE_LEN],
        expected_crc: u32,
    ) -> Result<(), OtaError> {
        if self.remaining != 0 || self.fill != 0 {
            return Err(OtaError::Truncated);
        }
        if crc32_finish(self.crc) != expected_crc {
            return Err(OtaError::Crc);
        }
        let len = u32::try_from(self.len).map_err(|_| OtaError::Oversize)?;
        self.sink
            .verify_and_mark_updated(public_key, signature, len)
            .await
    }

    async fn flush_page(&mut self) -> Result<(), OtaError> {
        let write_len = if self.remaining == 0 {
            core::cmp::max(self.fill.saturating_add(3) & !3, 4)
        } else {
            self.fill
        };
        if write_len % 4 != 0 {
            return Err(OtaError::Align);
        }
        let chunk = self.page.get(..write_len).ok_or(OtaError::Align)?;
        self.sink.write_firmware(self.offset, chunk).await?;
        self.offset = self.offset.saturating_add(write_len);
        self.page = [0xFF; PAGE_BYTES];
        self.fill = 0;
        Ok(())
    }
}

pub async fn receive<S, U>(
    src: &mut S,
    sink: U,
    len: usize,
    max: usize,
    expected_crc: u32,
    public_key: &[u8; PUBKEY_LEN],
    signature: &[u8; SIGNATURE_LEN],
) -> Result<(), OtaError>
where
    S: ImageSource,
    U: FirmwareSink,
{
    let mut session = OtaSession::begin(sink, len, max)?;
    let mut buf = [0u8; 512];
    while session.remaining() > 0 {
        let n = src.read(&mut buf).await?;
        if n == 0 {
            return Err(OtaError::Truncated);
        }
        let chunk = buf.get(..n).ok_or(OtaError::Align)?;
        session.write(chunk).await?;
    }
    session.finish(public_key, signature, expected_crc).await
}

pub async fn read_exact<S: ImageSource>(src: &mut S, buf: &mut [u8]) -> Result<(), OtaError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let dst = buf.get_mut(filled..).ok_or(OtaError::Align)?;
        let n = src.read(dst).await?;
        if n == 0 {
            return Err(OtaError::Truncated);
        }
        filled = filled.saturating_add(n);
        if filled > buf.len() {
            return Err(OtaError::Align);
        }
    }
    Ok(())
}
