//! Virtual network protocols, Layer 1–3 devices, routing algorithms, and sandboxed CLI.

pub mod cli;
pub mod devices;
mod error;
mod l2;
mod network;
pub mod protocols;
pub mod routing;

pub use cli::{CliCommand, CliError, parse_cli_command};
pub use devices::switch::{MacTableEntry, SwitchAction, SwitchConfig, SwitchState};
pub use error::NetError;
pub use l2::{DeliveredL2Frame, L2_SNAPSHOT_SCHEMA_VERSION, L2Network, L2SendOutcome, L2Snapshot};
pub use network::{CliExecResult, NETWORK_SNAPSHOT_SCHEMA_VERSION, NetworkSim, NetworkSnapshot};
pub use protocols::arp::{
    ARP_WIRE_LEN, ArpConfig, ArpEnqueueOutcome, ArpEntry, ArpOperation, ArpPacket, ArpRetryOutcome,
    ArpTable, HeldFrame,
};
pub use protocols::ethernet::{
    ETHERNET_HEADER_LEN, EtherType, EthernetFrame, EthernetHeader, MAX_ETHERNET_PAYLOAD,
};
pub use protocols::icmp::{ICMP_HEADER_LEN, IcmpPacket};
pub use protocols::ipv4::{IPV4_HEADER_LEN, IpProtocol, Ipv4Header, Ipv4Packet, MAX_IPV4_PAYLOAD};
pub use routing::algorithms::{
    BellmanFordConfig, DvResult, PathResult, bellman_ford_converge, bfs_reachability,
    dijkstra_shortest_paths,
};
pub use routing::table::{RouteEntry, RouteOrigin, RoutingTable};
