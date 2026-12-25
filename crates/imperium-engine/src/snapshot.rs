//! Serializable full engine snapshots for pause/restore and deterministic verification.

use crate::{EngineStats, LinkRuntime, ScheduledEvent, SimClock, SimEventRecord, SimRngState};
use imperium_core::{DeviceId, LinkId, Topology};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// Current snapshot schema version.
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Complete deterministic snapshot of a [`crate::SimEngine`] instance.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimSnapshot {
    /// Version tag checked during restore.
    pub schema_version: u32,
    /// Virtual clock value.
    pub clock: SimClock,
    /// Exact PRNG seed and word position.
    pub rng_state: SimRngState,
    /// Pending scheduled events in sorted execution order.
    pub scheduled_events: Vec<ScheduledEvent>,
    /// Next scheduler event ID counter.
    pub next_event_id: u64,
    /// Next packet ID counter.
    pub next_packet_id: u64,
    /// Next event log record ID counter.
    pub next_log_id: u64,
    /// Topology snapshot.
    pub topology: Topology,
    /// Per-link runtime TX queue state.
    pub link_runtimes: BTreeMap<LinkId, LinkRuntime>,
    /// Per-device runtime up/down map.
    pub device_up: BTreeMap<DeviceId, bool>,
    /// Bounded event log ring contents.
    pub event_log: VecDeque<SimEventRecord>,
    /// Deterministic metrics counters.
    pub stats: EngineStats,
}
