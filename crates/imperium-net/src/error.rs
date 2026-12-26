//! Error types for `imperium-net`.

use crate::cli::CliError;
use imperium_core::{CoreError, DeviceId, InterfaceId};
use imperium_engine::EngineError;
use std::net::Ipv4Addr;
use thiserror::Error;

/// Errors returned by virtual protocol encoding/decoding, CLI parsing, and simulation runtimes.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum NetError {
    /// Propagated core topology or validation error.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// Propagated DES engine error.
    #[error(transparent)]
    Engine(#[from] EngineError),

    /// Propagated virtual CLI parse or execution error.
    #[error(transparent)]
    Cli(#[from] CliError),

    /// Ethernet frame shorter than 14-byte header.
    #[error("truncated Ethernet frame: {actual} bytes (minimum {min})")]
    TruncatedFrame {
        /// Observed frame length.
        actual: usize,
        /// Minimum required header length.
        min: usize,
    },

    /// Ethernet or IPv4 payload exceeded MTU bounds.
    #[error("payload too large: {actual} bytes (max {max})")]
    PayloadTooLarge {
        /// Observed payload length.
        actual: usize,
        /// Maximum permitted payload length.
        max: usize,
    },

    /// ARP packet failed wire-format or header validation.
    #[error("invalid ARP packet: {0}")]
    InvalidArpPacket(String),

    /// IPv4 packet failed wire-format or header validation.
    #[error("invalid IPv4 packet: {0}")]
    InvalidIpv4Packet(String),

    /// ICMP packet failed wire-format or header validation.
    #[error("invalid ICMP packet: {0}")]
    InvalidIcmpPacket(String),

    /// UDP datagram failed wire-format or header validation.
    #[error("invalid UDP datagram: {0}")]
    InvalidUdpPacket(String),

    /// TCP segment failed wire-format or header validation.
    #[error("invalid TCP segment: {0}")]
    InvalidTcpPacket(String),

    /// DNS message or domain name failed validation.
    #[error("invalid DNS message: {0}")]
    InvalidDnsPacket(String),

    /// DHCP packet or pool config failed validation.
    #[error("invalid DHCP packet: {0}")]
    InvalidDhcpPacket(String),

    /// Referenced TCP connection ID does not exist.
    #[error("unknown TCP connection id {0}")]
    UnknownTcpConnection(u64),

    /// Operation is invalid in the connection's current TCP state.
    #[error("invalid TCP state transition: {0}")]
    InvalidTcpState(String),

    /// DNS lookup requested on a client with no configured virtual DNS server.
    #[error("device {0} has no virtual DNS server configured")]
    NoDnsServer(DeviceId),

    /// Device has no IPv4 interface available to originate L3 traffic.
    #[error("device {0} has no configured IPv4 interface")]
    NoLocalIpv4Address(DeviceId),

    /// Referenced interface has no IPv4 address configured for ARP/IP sends.
    #[error("interface {interface} on device {device} has no IPv4 address configured")]
    InterfaceMissingIpv4 {
        /// Device ID.
        device: DeviceId,
        /// Interface ID.
        interface: InterfaceId,
    },

    /// Destination IPv4 is outside the local interface subnet (L3 routing is Phase 3+).
    #[error("destination {dst_ip} is not local to interface {interface} on device {device}")]
    NonLocalDestination {
        /// Source device.
        device: DeviceId,
        /// Source interface.
        interface: InterfaceId,
        /// Target IPv4 address.
        dst_ip: Ipv4Addr,
    },

    /// Interface is not attached to any virtual link.
    #[error("interface {interface} on device {device} is not attached to a link")]
    InterfaceUnlinked {
        /// Device ID.
        device: DeviceId,
        /// Interface ID.
        interface: InterfaceId,
    },

    /// Unsupported snapshot schema version.
    #[error("unsupported L2 snapshot schema version {0}")]
    UnsupportedSchemaVersion(u32),

    /// Serialization error during snapshot or state hashing.
    #[error("network serialization error: {0}")]
    Serialization(String),
}
