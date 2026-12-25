//! Hard resource limits enforcing bounded memory and event counts.

use crate::CoreError;
use serde::{Deserialize, Serialize};

/// Parts-per-million denominator for integer packet loss configuration.
pub const MAX_LOSS_PPM: u32 = 1_000_000;

/// Per-session resource caps enforced by both topology validation and the DES engine.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceLimits {
    /// Maximum virtual devices allowed in a single topology.
    pub max_devices: usize,
    /// Maximum virtual links allowed in a single topology.
    pub max_links: usize,
    /// Maximum network interfaces allowed on a single device.
    pub max_interfaces_per_device: usize,
    /// Maximum pending scheduled events allowed in the DES priority queue.
    pub max_event_queue_depth: usize,
    /// Maximum retained event records in the in-memory bounded event log ring.
    pub max_event_log_len: usize,
    /// Maximum packet count allowed in a single directional link TX queue.
    pub max_tx_queue_packets: usize,
    /// Maximum byte count allowed in a single directional link TX queue.
    pub max_tx_queue_bytes: u64,
    /// Maximum permitted size of a single simulated packet in bytes.
    pub max_packet_bytes: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_devices: 1_024,
            max_links: 4_096,
            max_interfaces_per_device: 64,
            max_event_queue_depth: 100_000,
            max_event_log_len: 50_000,
            max_tx_queue_packets: 10_000,
            max_tx_queue_bytes: 64 * 1024 * 1024,
            max_packet_bytes: 65_535,
        }
    }
}

impl ResourceLimits {
    /// Validate that all limits are positive and internally consistent.
    pub fn validate(&self) -> Result<(), CoreError> {
        let checks = [
            ("max_devices", self.max_devices),
            ("max_links", self.max_links),
            ("max_interfaces_per_device", self.max_interfaces_per_device),
            ("max_event_queue_depth", self.max_event_queue_depth),
            ("max_tx_queue_packets", self.max_tx_queue_packets),
        ];
        for (field, value) in checks {
            if value == 0 {
                return Err(CoreError::InvalidResourceLimit {
                    field,
                    reason: "must be > 0",
                });
            }
        }
        if self.max_tx_queue_bytes == 0 {
            return Err(CoreError::InvalidResourceLimit {
                field: "max_tx_queue_bytes",
                reason: "must be > 0",
            });
        }
        if self.max_packet_bytes == 0 {
            return Err(CoreError::InvalidResourceLimit {
                field: "max_packet_bytes",
                reason: "must be > 0",
            });
        }
        if self.max_packet_bytes > self.max_tx_queue_bytes {
            return Err(CoreError::InvalidResourceLimit {
                field: "max_packet_bytes",
                reason: "must be <= max_tx_queue_bytes",
            });
        }
        Ok(())
    }
}
