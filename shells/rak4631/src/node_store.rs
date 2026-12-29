// SPDX-License-Identifier: MIT OR Apache-2.0
pub(crate) use mesh_node::RamNodeStore;

pub(crate) const STORE: usize = 16;
pub(crate) type BoardStore = RamNodeStore<STORE>;
