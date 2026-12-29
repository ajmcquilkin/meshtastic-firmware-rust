// SPDX-License-Identifier: MIT OR Apache-2.0
//! Port modules, periodic broadcast, and the bounded `NodeNum` table.
#![no_std]
#![forbid(unsafe_code)]

#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod battery;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod broadcast;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod neighborinfo;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod neighbors;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod nodeinfo;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod port;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod position;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod table;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod telemetry;
#[expect(missing_docs, reason = "MES-25: public names are the contract")]
mod time;

pub use battery::{Battery, BatteryReading, NoopBattery, lipo_percent};
pub use broadcast::{
    Broadcast, BroadcastPolicy, BroadcastSkip, NODEINFO_INTERVAL_MS, NODEINFO_THROTTLE_MS,
    NODEINFO_UNKNOWN_HOP_SLACK, NODEINFO_UNKNOWN_UTIL_PERCENT, POSITION_INTERVAL_MS,
    POSITION_RETRY_MS, POSITION_UTIL_PERCENT, PRIMARY_CHANNEL, PeriodicGates, UnicastGates,
    util_ok,
};
pub use neighborinfo::{
    NEIGHBORINFO_INTERVAL_MS, NEIGHBORINFO_POLITE_UTIL_PERCENT, NEIGHBORINFO_REPLY_THROTTLE_MS,
    NEIGHBORINFO_START_DELAY_MS, NeighborInfo,
};
pub use neighbors::{
    MAX_NEIGHBORS, NEIGHBOR_INTERVAL_SECS, NEIGHBOR_MAX_AGE_MS, Neighbor, NeighborEntry,
    NeighborHear, Neighbors, max_age_ms,
};
pub use nodeinfo::NodeInfo;
pub use port::{PortEvent, PortGates, PortModule, PortTx};
pub use position::{FixedPosition, Position, PositionSource};
pub use table::NodeTable;
pub use telemetry::{
    DeviceTelemetry, TELEMETRY_INTERVAL_MS, TELEMETRY_POLITE_UTIL_PERCENT, TELEMETRY_START_DELAY_MS,
};
pub use time::{
    ClientTime, CoarseTime, NoopTime, TimeQuality, TimeSource, UnixMillis, require_precise,
};
