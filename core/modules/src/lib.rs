// SPDX-License-Identifier: MIT OR Apache-2.0
//! Port modules, periodic broadcast, and the bounded `NodeNum` table.
#![no_std]
#![forbid(unsafe_code)]

mod broadcast;
mod neighbors;
mod nodeinfo;
mod port;
mod table;

pub use broadcast::{
    Broadcast, BroadcastPolicy, BroadcastSkip, NODEINFO_INTERVAL_MS, NODEINFO_THROTTLE_MS,
    NODEINFO_UNKNOWN_HOP_SLACK, NODEINFO_UNKNOWN_UTIL_PERCENT, PRIMARY_CHANNEL, PeriodicGates,
    UnicastGates, util_ok,
};
pub use neighbors::{
    MAX_NEIGHBORS, NEIGHBOR_INTERVAL_SECS, NEIGHBOR_MAX_AGE_MS, Neighbor, NeighborEntry,
    NeighborHear, Neighbors,
};
pub use nodeinfo::NodeInfo;
pub use port::{PortEvent, PortGates, PortModule, PortTx};
pub use table::NodeTable;
