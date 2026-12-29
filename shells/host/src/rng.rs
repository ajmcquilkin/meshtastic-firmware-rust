// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_router::Rng;

pub struct HostRng(u32);

impl HostRng {
    pub fn new(seed: u32) -> Self {
        Self(seed | 1)
    }
}

impl Rng for HostRng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}
