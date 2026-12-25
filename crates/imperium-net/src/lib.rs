//! Virtual network protocols, Layer 1/2 devices, and L2 simulation runtime for IMPERIUM.

pub mod devices;
mod error;
mod l2;
pub mod protocols;

pub use devices::switch::{MacTableEntry, SwitchAction, SwitchConfig, SwitchState};
pub use error::NetError;
pub use l2::{DeliveredL2Frame, L2_SNAPSHOT_SCHEMA_VERSION, L2Network, L2SendOutcome, L2Snapshot};
pub use protocols::arp::{
    ARP_WIRE_LEN, ArpConfig, ArpEnqueueOutcome, ArpEntry, ArpOperation, ArpPacket, ArpRetryOutcome,
    ArpTable, HeldFrame,
};
pub use protocols::ethernet::{
    ETHERNET_HEADER_LEN, EtherType, EthernetFrame, EthernetHeader, MAX_ETHERNET_PAYLOAD,
};
