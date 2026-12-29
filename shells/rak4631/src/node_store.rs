// SPDX-License-Identifier: MIT OR Apache-2.0
pub use mesh_node::RamNodeStore;

pub const STORE: usize = 16;
pub type BoardStore = RamNodeStore<STORE>;
