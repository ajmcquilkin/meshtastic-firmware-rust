// SPDX-License-Identifier: MIT OR Apache-2.0

use mesh_data::{DecodeError, EncodeError, PortNum};
use mesh_router::Instant;
use mesh_wire::{Destination, NodeNum};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortTx {
    pub dest: Destination,
    pub want_response: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortGates {
    pub channel: u8,
    pub channel_util_percent: u8,
    pub air_util_percent: u8,
    pub hop_limit: u8,
    pub hops_used: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortEvent {
    Boot,
    Tick,
    Unknown { from: NodeNum },
}

pub trait PortModule {
    type Decoded;

    fn portnum(&self) -> PortNum;
    fn encode(&self, buf: &mut [u8]) -> Result<usize, EncodeError>;
    fn decode(payload: &[u8]) -> Result<Self::Decoded, DecodeError>;
    fn handle(&mut self, now: Instant, event: PortEvent, gates: PortGates) -> Option<PortTx>;
    fn next_wake(&self) -> Option<Instant>;
    fn mark(&mut self, now: Instant, dest_broadcast: bool);
}
