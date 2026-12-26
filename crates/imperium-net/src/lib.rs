//! Virtual network protocols, Layer 1–4 devices, routing algorithms, DNS, DHCP, and sandboxed CLI.

pub mod cli;
pub mod devices;
mod error;
mod l2;
mod l4_ops;
mod network;
pub mod protocols;
pub mod routing;

pub use cli::{CliCommand, CliError, parse_cli_command};
pub use devices::switch::{MacTableEntry, SwitchAction, SwitchConfig, SwitchState};
pub use error::NetError;
pub use l2::{DeliveredL2Frame, L2_SNAPSHOT_SCHEMA_VERSION, L2Network, L2SendOutcome, L2Snapshot};
pub use l4_ops::ReceivedUdpDatagram;
pub use network::{CliExecResult, NETWORK_SNAPSHOT_SCHEMA_VERSION, NetworkSim, NetworkSnapshot};
pub use protocols::arp::{
    ARP_WIRE_LEN, ArpConfig, ArpEnqueueOutcome, ArpEntry, ArpOperation, ArpPacket, ArpRetryOutcome,
    ArpTable, HeldFrame,
};
pub use protocols::dhcp::{
    DHCP_CLIENT_PORT, DHCP_SERVER_PORT, DHCP_WIRE_LEN, DhcpLease, DhcpMessageType, DhcpPacket,
    DhcpPoolConfig, DhcpServerState,
};
pub use protocols::dns::{
    DNS_PORT, DnsCacheEntry, DnsClientCache, DnsMessage, DnsRcode, DnsServerState, MAX_DOMAIN_LEN,
    normalize_domain,
};
pub use protocols::ethernet::{
    ETHERNET_HEADER_LEN, EtherType, EthernetFrame, EthernetHeader, MAX_ETHERNET_PAYLOAD,
};
pub use protocols::icmp::{ICMP_HEADER_LEN, IcmpPacket};
pub use protocols::ipv4::{IPV4_HEADER_LEN, IpProtocol, Ipv4Header, Ipv4Packet, MAX_IPV4_PAYLOAD};
pub use protocols::tcp::{
    MAX_TCP_PAYLOAD, TCP_HEADER_LEN, TcpConfig, TcpConnection, TcpFlags, TcpSegment, TcpState,
};
pub use protocols::udp::{MAX_UDP_PAYLOAD, UDP_HEADER_LEN, UdpDatagram};
pub use routing::algorithms::{
    BellmanFordConfig, DvResult, PathResult, bellman_ford_converge, bfs_reachability,
    dijkstra_shortest_paths,
};
pub use routing::table::{RouteEntry, RouteOrigin, RoutingTable};
