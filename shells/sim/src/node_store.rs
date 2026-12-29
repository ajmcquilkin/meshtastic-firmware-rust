// SPDX-License-Identifier: MIT OR Apache-2.0
pub(crate) use mesh_node::RamNodeStore;

pub const STORE: usize = 16;
pub type SimStore = RamNodeStore<STORE>;
