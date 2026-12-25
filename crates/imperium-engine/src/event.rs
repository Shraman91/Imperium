//! Simulation event keys, priorities, scheduled payloads, and structured event log records.

use imperium_core::{
    DeviceConfig, DeviceId, DropReason, EventId, LinkConfig, LinkId, PacketId, PacketState,
    SimPacket, SimTime,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Explicit tie-breaking priority for simultaneous simulation timestamps.
///
/// Lower discriminant values execute first.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EventPriority {
    /// Topology and link/device up-down mutations apply first at any timestamp.
    TopologyMutation = 0,
    /// Protocol and device control timers (e.g., ARP retry, RTO, aging).
    ControlTimer = 1,
    /// Link administrative/operational transitions.
    LinkState = 2,
    /// Beginning of frame serialization onto a directional link.
    PacketTx = 3,
    /// Arrival of a frame at the remote link endpoint.
    PacketArrival = 4,
    /// Periodic metrics/telemetry sampling.
    Telemetry = 5,
}

/// Total-order scheduling key: `(SimTime, EventPriority, EventId)`.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct EventKey {
    /// Scheduled virtual timestamp.
    pub time: SimTime,
    /// Explicit priority tier.
    pub priority: EventPriority,
    /// Unique monotonic event ID.
    pub id: EventId,
}

/// Direction along a full-duplex virtual link.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum LinkDirection {
    /// From `LinkConfig::a` to `LinkConfig::b`.
    AToB,
    /// From `LinkConfig::b` to `LinkConfig::a`.
    BToA,
}

/// Deterministic topology or fault mutation applied via the event queue.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum TopologyMutation {
    /// Change administrative up/down state of a link.
    SetLinkAdminUp {
        /// Target link.
        link_id: LinkId,
        /// New administrative state.
        admin_up: bool,
    },
    /// Change administrative up/down state of a device.
    SetDeviceAdminUp {
        /// Target device.
        device_id: DeviceId,
        /// New administrative state.
        admin_up: bool,
    },
    /// Update parameters of an existing link (bandwidth, delay, jitter, loss, queue cap).
    UpdateLinkConfig {
        /// Replacement link configuration (endpoints must match existing link).
        config: LinkConfig,
    },
    /// Add a new device to the running topology.
    AddDevice {
        /// Device configuration.
        device: DeviceConfig,
    },
    /// Remove a device (and cascade-remove attached links).
    RemoveDevice {
        /// Target device.
        device_id: DeviceId,
    },
    /// Add a new link between existing interfaces.
    AddLink {
        /// Link configuration.
        link: LinkConfig,
    },
    /// Remove an existing link and drop queued/in-flight packets.
    RemoveLink {
        /// Target link.
        link_id: LinkId,
    },
}

/// Internal scheduled discrete event variants processed by [`crate::SimEngine`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum EventKind {
    /// Scheduled topology edit or fault/recovery mutation.
    TopologyMutation(TopologyMutation),
    /// Device control timer hook for higher-layer protocols.
    ControlTimer {
        /// Target device.
        device_id: DeviceId,
        /// Human-readable timer tag (e.g. `arp-retry`).
        tag: String,
    },
    /// Pop and serialize the next queued packet on a directional link transmitter.
    PacketTx {
        /// Link being transmitted on.
        link_id: LinkId,
        /// Direction of transmission.
        direction: LinkDirection,
    },
    /// Packet reaches the remote endpoint after serialization, propagation, and jitter.
    PacketArrival {
        /// Link traversed.
        link_id: LinkId,
        /// Direction traversed.
        direction: LinkDirection,
        /// Destination endpoint of this hop.
        to_device: DeviceId,
        /// Virtual timestamp when packet was originally created.
        created_at: SimTime,
        /// Packet envelope in flight.
        packet: SimPacket,
    },
    /// Periodic telemetry sample tick.
    TelemetrySample,
}

/// Scheduled event entry stored inside the priority queue.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledEvent {
    /// Total-order scheduling key.
    pub key: EventKey,
    /// Event payload.
    pub kind: EventKind,
}

impl Ord for ScheduledEvent {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key)
    }
}

impl PartialOrd for ScheduledEvent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Structured observable event kind recorded in the bounded simulation event log.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum SimEventKind {
    /// Packet transitioned through a lifecycle state.
    PacketLifecycle {
        /// Packet identifier.
        packet_id: PacketId,
        /// Optional link associated with this transition.
        link_id: Option<LinkId>,
        /// Optional device associated with this transition.
        device_id: Option<DeviceId>,
        /// Lifecycle state reached.
        state: PacketState,
        /// Scheduled arrival time when transitioning to `Transmitted`.
        arrival_time: Option<SimTime>,
        /// Explicit drop cause when `state` is `Dropped` or `Expired`.
        drop_reason: Option<DropReason>,
    },
    /// Scheduled topology/fault mutation applied cleanly.
    MutationApplied {
        /// Applied mutation.
        mutation: TopologyMutation,
    },
    /// Scheduled topology/fault mutation rejected due to invalid state.
    MutationRejected {
        /// Attempted mutation.
        mutation: TopologyMutation,
        /// Rejection reason.
        reason: String,
    },
    /// Control timer fired.
    ControlTimerFired {
        /// Target device.
        device_id: DeviceId,
        /// Timer tag.
        tag: String,
    },
}

/// Timestamped structured simulation log record.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimEventRecord {
    /// Monotonic log record ID.
    pub id: EventId,
    /// Virtual timestamp when this event occurred.
    pub time: SimTime,
    /// Structured payload.
    pub kind: SimEventKind,
}

/// Protocol-agnostic event returned by [`crate::SimEngine::step_event`] so higher
/// layers (e.g., `imperium-net`) can process arrivals, timers, and mutations without
/// coupling the core engine to protocol types.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum DispatchedEvent {
    /// Event was handled completely inside the engine (e.g., `PacketTx`, dropped arrival).
    Internal,
    /// Packet arrived at `to_device` over `link_id` and awaits device/protocol handling.
    PacketArrived {
        /// Link over which the packet arrived.
        link_id: LinkId,
        /// Link traversal direction.
        direction: LinkDirection,
        /// Receiving device.
        to_device: DeviceId,
        /// Original packet creation virtual timestamp.
        created_at: SimTime,
        /// Arrived packet envelope.
        packet: SimPacket,
    },
    /// A scheduled control timer fired for a device.
    ControlTimerFired {
        /// Target device.
        device_id: DeviceId,
        /// Timer tag.
        tag: String,
    },
    /// A scheduled topology mutation was applied cleanly.
    MutationApplied(TopologyMutation),
    /// A scheduled topology mutation was rejected without halting simulation.
    MutationRejected {
        /// Attempted mutation.
        mutation: TopologyMutation,
        /// Rejection reason.
        reason: String,
    },
}
