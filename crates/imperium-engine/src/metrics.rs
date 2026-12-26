//! Deterministic simulation counters accumulated by `SimEngine`.

use imperium_core::DropReason;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Exact deterministic simulation metrics (distinct from server runtime metrics).
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EngineStats {
    /// Total discrete events processed from the priority queue.
    pub events_executed: u64,
    /// Packets created.
    pub packets_created: u64,
    /// Packets placed in a link TX queue.
    pub packets_queued: u64,
    /// Packets started transmission onto a link.
    pub packets_transmitted: u64,
    /// Packets received at a link endpoint.
    pub packets_received: u64,
    /// Packets forwarded across intermediate hops.
    pub packets_forwarded: u64,
    /// Packets delivered to final destination.
    pub packets_delivered: u64,
    /// Packets dropped before delivery.
    pub packets_dropped: u64,
    /// Packets expired due to TTL.
    pub packets_expired: u64,
    /// Total bytes delivered across completed packets.
    pub bytes_delivered: u64,
    /// Cumulative end-to-end virtual latency (nanoseconds) across delivered packets.
    #[serde(with = "crate::snapshot::serde_u128_str")]
    pub total_latency_ns: u128,
    /// Peak occupancy seen across any single directional TX queue (packets).
    pub max_tx_queue_depth_seen: usize,
    /// Log records evicted due to bounded event log capacity.
    pub dropped_log_records: u64,
    /// Drop and expiry counts broken down by explicit [`DropReason`].
    pub drops_by_reason: BTreeMap<DropReason, u64>,
}

impl EngineStats {
    /// Record a drop/expiry event against its explicit reason.
    pub fn record_drop(&mut self, reason: DropReason) {
        *self.drops_by_reason.entry(reason).or_insert(0) += 1;
        if reason == DropReason::TtlExpired {
            self.packets_expired += 1;
        } else {
            self.packets_dropped += 1;
        }
    }
}
