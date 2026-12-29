// SPDX-License-Identifier: MIT OR Apache-2.0
use embassy_nrf::rng::Rng as NrfRng;
use mesh_router::Rng;

pub(crate) struct HwRng {
    inner: NrfRng<'static, embassy_nrf::mode::Async>,
}

impl HwRng {
    pub(crate) fn new(inner: NrfRng<'static, embassy_nrf::mode::Async>) -> Self {
        Self { inner }
    }
}

impl Rng for HwRng {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = [0u8; 4];
        self.inner.blocking_fill_bytes(&mut bytes);
        u32::from_le_bytes(bytes)
    }
}
