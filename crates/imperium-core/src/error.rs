//! Error types for `imperium-core`.

use crate::{DeviceId, InterfaceId, LinkId, MacAddr};
use std::net::Ipv4Addr;
use thiserror::Error;

/// Errors returned by core value types, resource limits, and topology operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// Virtual clock arithmetic exceeded `u64::MAX` nanoseconds.
    #[error("virtual timestamp overflow")]
    TimeOverflow,

    /// MAC address string failed validation.
    #[error("invalid MAC address '{0}'")]
    InvalidMacAddress(String),

    /// IPv4 CIDR string failed parsing or prefix validation.
    #[error("invalid IPv4 CIDR '{0}'")]
    InvalidIpv4Cidr(String),

    /// IPv4 prefix length exceeded 32.
    #[error("invalid IPv4 prefix length {prefix_len} for {addr} (must be 0..=32)")]
    InvalidPrefixLength {
        /// Parsed IPv4 address.
        addr: Ipv4Addr,
        /// Invalid prefix length.
        prefix_len: u8,
    },

    /// Configured resource limit was zero or inconsistent.
    #[error("invalid resource limit '{field}': {reason}")]
    InvalidResourceLimit {
        /// Name of the invalid limit field.
        field: &'static str,
        /// Human-readable reason.
        reason: &'static str,
    },

    /// Operation would exceed a configured resource limit.
    #[error("resource limit exceeded for '{resource}' (max={max})")]
    LimitExceeded {
        /// Resource name.
        resource: &'static str,
        /// Configured hard maximum.
        max: usize,
    },

    /// Required device or interface name was empty or whitespace-only.
    #[error("name for {entity} cannot be empty")]
    EmptyName {
        /// Description of entity missing a name.
        entity: String,
    },

    /// Device ID already exists in the topology.
    #[error("duplicate device id {0}")]
    DuplicateDevice(DeviceId),

    /// Link ID already exists in the topology.
    #[error("duplicate link id {0}")]
    DuplicateLink(LinkId),

    /// Referenced device does not exist.
    #[error("unknown device id {0}")]
    UnknownDevice(DeviceId),

    /// Referenced interface does not exist on the device.
    #[error("unknown interface {interface} on device {device}")]
    UnknownInterface {
        /// Device ID.
        device: DeviceId,
        /// Missing interface ID.
        interface: InterfaceId,
    },

    /// Referenced link does not exist.
    #[error("unknown link id {0}")]
    UnknownLink(LinkId),

    /// Interface MAC cannot be zero, broadcast, or multicast.
    #[error("invalid interface MAC {mac} on device {device} interface {interface}")]
    InvalidInterfaceMac {
        /// Device ID.
        device: DeviceId,
        /// Interface ID.
        interface: InterfaceId,
        /// Offending MAC address.
        mac: MacAddr,
    },

    /// MAC address is already assigned to another interface.
    #[error("duplicate MAC address {mac} (already used by {existing_device}/{existing_interface})")]
    DuplicateMac {
        /// Duplicated MAC address.
        mac: MacAddr,
        /// Existing owner device.
        existing_device: DeviceId,
        /// Existing owner interface.
        existing_interface: InterfaceId,
    },

    /// IPv4 address is already assigned to another interface.
    #[error("duplicate IPv4 address {ip} (already used by {existing_device}/{existing_interface})")]
    DuplicateIp {
        /// Duplicated IPv4 address.
        ip: Ipv4Addr,
        /// Existing owner device.
        existing_device: DeviceId,
        /// Existing owner interface.
        existing_interface: InterfaceId,
    },

    /// Default gateway is self or outside every local interface subnet.
    #[error("invalid default gateway {gateway} on device {device} interface {interface}")]
    InvalidGateway {
        /// Device ID.
        device: DeviceId,
        /// Interface ID.
        interface: InterfaceId,
        /// Offending gateway address.
        gateway: Ipv4Addr,
    },

    /// Link connects a device to itself.
    #[error("link {0} cannot connect a device to itself")]
    SelfLoopLink(LinkId),

    /// Interface already has an attached link.
    #[error("interface {interface} on device {device} is already attached to link {existing_link}")]
    InterfaceAlreadyLinked {
        /// Device ID.
        device: DeviceId,
        /// Interface ID.
        interface: InterfaceId,
        /// Already-attached link.
        existing_link: LinkId,
    },

    /// Link bandwidth must be strictly positive.
    #[error("invalid bandwidth {bandwidth_bps} bps on link {link} (must be > 0)")]
    InvalidBandwidth {
        /// Link ID.
        link: LinkId,
        /// Configured bandwidth.
        bandwidth_bps: u64,
    },

    /// Packet loss PPM must be in `0..=1_000_000`.
    #[error("invalid loss_ppm {loss_ppm} on link {link} (must be <= 1_000_000)")]
    InvalidLossPpm {
        /// Link ID.
        link: LinkId,
        /// Configured loss in parts per million.
        loss_ppm: u32,
    },

    /// Link queue capacity must be positive and within resource limits.
    #[error("invalid queue capacity on link {link}: packets={packets}, bytes={bytes}")]
    InvalidQueueCapacity {
        /// Link ID.
        link: LinkId,
        /// Packet limit.
        packets: usize,
        /// Byte limit.
        bytes: u64,
    },

    /// Link endpoint update attempted to rewire endpoints rather than replace link.
    #[error("cannot change endpoints of existing link {0} via update_link_config")]
    LinkEndpointsImmutable(LinkId),

    /// Device interface map key did not match `InterfaceConfig::id`.
    #[error("interface key {key} does not match config id {config_id} on device {device}")]
    MismatchedInterfaceId {
        /// Device ID.
        device: DeviceId,
        /// Map key.
        key: InterfaceId,
        /// Config struct ID.
        config_id: InterfaceId,
    },

    /// Unsupported topology JSON schema version.
    #[error("unsupported topology schema version {0}")]
    UnsupportedSchemaVersion(u32),

    /// JSON serialization or deserialization failed.
    #[error("topology JSON error: {0}")]
    Serialization(String),
}
