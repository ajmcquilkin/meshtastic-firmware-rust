// SPDX-License-Identifier: MIT OR Apache-2.0
//! Port modules, periodic broadcast, and the bounded `NodeNum` table.
#![no_std]
#![forbid(unsafe_code)]

mod broadcast;
mod nodeinfo;
mod port;
mod table;

pub use broadcast::{
    Broadcast, BroadcastPolicy, BroadcastSkip, NODEINFO_INTERVAL_MS, NODEINFO_THROTTLE_MS,
    NODEINFO_UNKNOWN_HOP_SLACK, NODEINFO_UNKNOWN_UTIL_PERCENT, PRIMARY_CHANNEL, PeriodicGates,
    UnicastGates, util_ok,
};
pub use nodeinfo::NodeInfo;
pub use port::{PortEvent, PortGates, PortModule, PortTx};
pub use table::NodeTable;
