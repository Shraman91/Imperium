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

/// Serialize `u128` as a decimal string so JSON tagged enums (`#[serde(tag = "type")]`)
/// and JavaScript clients preserve full 128-bit precision without Serde `Content` errors.
pub(crate) mod serde_u128_str {
    use serde::{Deserializer, Serializer, de};
    use std::fmt;

    pub(crate) fn serialize<S>(value: &u128, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<u128, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct U128Visitor;

        impl de::Visitor<'_> for U128Visitor {
            type Value = u128;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a u128 encoded as a decimal string or non-negative integer")
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(value as u128)
            }

            fn visit_u128<E>(self, value: u128) -> Result<Self::Value, E> {
                Ok(value)
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                value.parse::<u128>().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(U128Visitor)
    }
}
