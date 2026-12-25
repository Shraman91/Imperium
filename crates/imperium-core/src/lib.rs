//! Core types, addressing, validated topology graph, and resource limits for IMPERIUM.

mod addr;
mod error;
mod ids;
mod limits;
mod packet;
mod time;
mod topology;

pub use addr::{Ipv4Cidr, MacAddr};
pub use error::CoreError;
pub use ids::{DeviceId, EventId, InterfaceId, LinkId, PacketId};
pub use limits::{MAX_LOSS_PPM, ResourceLimits};
pub use packet::{DropReason, PacketState, SimPacket};
pub use time::{NS_PER_MICROS, NS_PER_MILLIS, NS_PER_SEC, SimTime};
pub use topology::{
    DeviceConfig, DeviceKind, InterfaceConfig, LinkConfig, LinkEndpoint, NeighborRef,
    TOPOLOGY_SCHEMA_VERSION, Topology,
};
