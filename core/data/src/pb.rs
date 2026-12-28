pub(crate) const WIRE_VARINT: u32 = 0;
pub(crate) const WIRE_64: u32 = 1;
pub(crate) const WIRE_LEN: u32 = 2;
pub(crate) const WIRE_32: u32 = 5;

use crate::{DecodeError, EncodeError};

pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(crate) fn at_end(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn read_u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self.buf.get(self.pos).ok_or(DecodeError::Truncated)?;
        self.pos = self.pos.checked_add(1).ok_or(DecodeError::Truncated)?;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Truncated)?;
        let slice = self.buf.get(self.pos..end).ok_or(DecodeError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn take_len(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::LengthOverflow)?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or(DecodeError::LengthOverflow)?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn varint32(&mut self) -> Result<u32, DecodeError> {
        let mut result = 0u32;
        let mut shift = 0u32;
        for _ in 0..4 {
            let b = self.read_u8()?;
            result |= u32::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        let b = self.read_u8()?;
        if b > 0x0F {
            return Err(DecodeError::OverlongVarint);
        }
        Ok(result | (u32::from(b) << 28))
    }

    fn skip_varint(&mut self) -> Result<(), DecodeError> {
        for n in 0..10 {
            let b = self.read_u8()?;
            if b & 0x80 == 0 {
                if n == 9 && b > 1 {
                    return Err(DecodeError::OverlongVarint);
                }
                return Ok(());
            }
        }
        Err(DecodeError::OverlongVarint)
    }

    pub(crate) fn fixed32(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.take(4)?;
        let arr: [u8; 4] = bytes.try_into().map_err(|_| DecodeError::Truncated)?;
        Ok(u32::from_le_bytes(arr))
    }

    pub(crate) fn skip_field(&mut self, wire: u32) -> Result<(), DecodeError> {
        match wire {
            WIRE_VARINT => self.skip_varint(),
            WIRE_64 => {
                let _ = self.take(8)?;
                Ok(())
            }
            WIRE_LEN => {
                let len = self.varint32()?;
                let n = usize::try_from(len).map_err(|_| DecodeError::LengthOverflow)?;
                let _ = self.take_len(n)?;
                Ok(())
            }
            WIRE_32 => {
                let _ = self.take(4)?;
                Ok(())
            }
            3 | 4 | 6 | 7 => Err(DecodeError::BadWireType),
            _ => Err(DecodeError::BadWireType),
        }
    }
}

pub(crate) struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Writer<'_> {
    pub(crate) fn new(buf: &mut [u8]) -> Writer<'_> {
        Writer { buf, pos: 0 }
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    fn write_u8(&mut self, b: u8) -> Result<(), EncodeError> {
        *self.buf.get_mut(self.pos).ok_or(EncodeError::BufferFull)? = b;
        self.pos = self.pos.checked_add(1).ok_or(EncodeError::BufferFull)?;
        Ok(())
    }

    pub(crate) fn write_slice(&mut self, src: &[u8]) -> Result<(), EncodeError> {
        let end = self
            .pos
            .checked_add(src.len())
            .ok_or(EncodeError::BufferFull)?;
        let dst = self
            .buf
            .get_mut(self.pos..end)
            .ok_or(EncodeError::BufferFull)?;
        if dst.len() != src.len() {
            return Err(EncodeError::BufferFull);
        }
        dst.copy_from_slice(src);
        self.pos = end;
        Ok(())
    }

    pub(crate) fn varint32(&mut self, mut v: u32) -> Result<(), EncodeError> {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            self.write_u8(b)?;
            if v == 0 {
                return Ok(());
            }
        }
    }

    pub(crate) fn key(&mut self, field: u32, wire: u32) -> Result<(), EncodeError> {
        self.varint32((field << 3) | wire)
    }

    pub(crate) fn fixed32(&mut self, v: u32) -> Result<(), EncodeError> {
        self.write_slice(&v.to_le_bytes())
    }
}
