//! Minimal packet envelope, lifecycle states, and explicit drop reasons.

use crate::{DeviceId, PacketId};
use serde::{Deserialize, Serialize};

/// Lifecycle state tracked for every simulated packet.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum PacketState {
    /// Packet instantiated at source device.
    Created,
    /// Packet buffered in an egress/ingress queue awaiting transmission.
    Queued,
    /// Packet serialized onto a virtual link toward the next hop.
    Transmitted,
    /// Packet arrived at the remote endpoint of a virtual link.
    Received,
    /// Packet accepted for forwarding to a subsequent hop.
    Forwarded,
    /// Packet discarded before final delivery.
    Dropped,
    /// Packet discarded due to TTL expiration.
    Expired,
    /// Packet delivered to its final destination device.
    Delivered,
}

/// Explicit cause recorded whenever a packet is dropped or expired.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum DropReason {
    /// Link or device queue capacity reached.
    QueueFull,
    /// Link or endpoint device was administratively down or removed.
    LinkDown,
    /// Seeded stochastic packet loss triggered.
    RandomLoss,
    /// Packet TTL reached zero.
    TtlExpired,
    /// No forwarding entry matched destination.
    NoRoute,
    /// ARP resolution failed after bounded retries.
    ArpTimeout,
    /// Rejected by firewall policy.
    FirewallDeny,
    /// Protocol handler not implemented or disabled.
    UnsupportedProtocol,
    /// Malformed frame or oversized packet rejected.
    InvalidFrame,
    /// Global DES event queue reached hard cap.
    QueueLimit,
}

/// Opaque simulated packet envelope carried by the Phase 1 DES engine.
///
/// Protocol-specific headers (Ethernet, ARP, IPv4, ICMP, UDP, TCP) are layered in
/// `imperium-net` during Phases 2–4 without coupling the core engine to protocol enums.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimPacket {
    /// Unique monotonic packet identifier.
    pub id: PacketId,
    /// Originating device.
    pub src_device: DeviceId,
    /// Optional target device (`None` for broadcast/link-local packets).
    pub dst_device: Option<DeviceId>,
    /// Virtual frame/packet size in bytes (used for serialization delay and buffer accounting).
    pub size_bytes: u64,
    /// Remaining hop limit.
    pub ttl: u8,
    /// Current lifecycle state.
    pub state: PacketState,
    /// Opaque payload bytes.
    pub payload: Vec<u8>,
}
