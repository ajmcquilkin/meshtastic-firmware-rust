// SPDX-License-Identifier: MIT OR Apache-2.0

pub(crate) const CRC32_INIT: u32 = 0xFFFF_FFFF;

pub fn crc32(data: &[u8]) -> u32 {
    crc32_finish(crc32_update(CRC32_INIT, data))
}

pub(crate) fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = if crc & 1 == 1 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    crc
}

pub(crate) fn crc32_finish(crc: u32) -> u32 {
    crc ^ 0xFFFF_FFFF
}
