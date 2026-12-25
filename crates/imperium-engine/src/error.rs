//! Error types for `imperium-engine`.

use imperium_core::{CoreError, DeviceId, LinkId};
use thiserror::Error;

/// Errors returned by discrete-event engine operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// Propagated core validation or topology error.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// Attempted to move the virtual clock backwards.
    #[error("virtual clock regression: current={current}, target={target}")]
    ClockRegression {
        /// Current virtual clock time in nanoseconds.
        current: u64,
        /// Requested earlier timestamp in nanoseconds.
        target: u64,
    },

    /// Virtual timestamp overflowed `u64::MAX`.
    #[error("virtual timestamp overflow")]
    TimeOverflow,

    /// Monotonic event or packet identifier space exhausted.
    #[error("identifier space exhausted for '{0}'")]
    IdExhausted(&'static str),

    /// Priority queue reached configured hard cap.
    #[error("event queue capacity reached (max={max})")]
    EventQueueFull {
        /// Hard maximum number of pending events.
        max: usize,
    },

    /// Link bandwidth must be positive.
    #[error("invalid link bandwidth {0} bps (must be > 0)")]
    InvalidBandwidth(u64),

    /// Packet loss rate exceeded parts-per-million denominator.
    #[error("invalid loss_ppm {0} (must be <= 1_000_000)")]
    InvalidLossPpm(u32),

    /// Packet size was zero or exceeded `max_packet_bytes`.
    #[error("invalid packet size {size_bytes} bytes (must be 1..={max_packet_bytes})")]
    InvalidPacketSize {
        /// Requested packet size.
        size_bytes: u64,
        /// Configured hard maximum packet size.
        max_packet_bytes: u64,
    },

    /// Referenced device is not attached to the referenced link.
    #[error("device {device} is not an endpoint of link {link}")]
    DeviceNotOnLink {
        /// Device ID.
        device: DeviceId,
        /// Link ID.
        link: LinkId,
    },

    /// Unsupported snapshot or replay schema version.
    #[error("unsupported schema version {0}")]
    UnsupportedSchemaVersion(u32),

    /// Snapshot consistency check failed during restore.
    #[error("invalid snapshot state: {0}")]
    InvalidSnapshot(String),

    /// Deterministic serialization error (e.g. snapshot or state hash).
    #[error("engine serialization error: {0}")]
    Serialization(String),
}
