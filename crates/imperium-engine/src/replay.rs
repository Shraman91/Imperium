//! Deterministic replay traces and execution helpers.

use crate::{EngineError, EngineStats, SimEngine, TopologyMutation};
use imperium_core::{DeviceId, LinkId, SimTime, Topology};
use serde::{Deserialize, Serialize};

/// Current replay trace schema version.
pub const REPLAY_SCHEMA_VERSION: u32 = 1;

/// High-level external command recorded in a deterministic replay trace.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReplayCommand {
    /// Inject a packet on a link originating from `src_device`.
    InjectPacket {
        /// Source endpoint device.
        src_device: DeviceId,
        /// Optional target device.
        dst_device: Option<DeviceId>,
        /// Attached link to transmit onto.
        link_id: LinkId,
        /// Packet size in bytes.
        size_bytes: u64,
        /// Initial TTL.
        ttl: u8,
        /// Opaque payload bytes.
        payload: Vec<u8>,
    },
    /// Apply a topology or fault mutation.
    Mutation(TopologyMutation),
    /// Schedule a control timer event.
    ControlTimer {
        /// Target device.
        device_id: DeviceId,
        /// Timer tag.
        tag: String,
    },
}

/// Command stamped with its exact deterministic virtual execution time.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledCommand {
    /// Virtual timestamp at which the command executes.
    pub at: SimTime,
    /// Command payload.
    pub command: ReplayCommand,
}

/// Self-contained reproducible experiment trace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayTrace {
    /// Schema version checked before replay.
    pub schema_version: u32,
    /// Session PRNG seed.
    pub initial_seed: u64,
    /// Initial validated topology.
    pub initial_topology: Topology,
    /// Commands executed at deterministic virtual timestamps.
    pub commands: Vec<ScheduledCommand>,
}

/// Deterministic summary produced by replaying a [`ReplayTrace`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplayReport {
    /// Virtual timestamp when simulation reached idle or event cap.
    pub final_time: SimTime,
    /// Exact deterministic simulation metrics.
    pub stats: EngineStats,
    /// SHA-256 hex digest of the canonical final snapshot state.
    pub state_hash: String,
}

/// Execute a [`ReplayTrace`] deterministically from scratch up to `max_events`.
pub fn replay_trace(trace: &ReplayTrace, max_events: u64) -> Result<ReplayReport, EngineError> {
    if trace.schema_version != REPLAY_SCHEMA_VERSION {
        return Err(EngineError::UnsupportedSchemaVersion(trace.schema_version));
    }
    let mut engine = SimEngine::new(trace.initial_topology.clone(), trace.initial_seed)?;

    // Sort stably by virtual timestamp so command execution order is deterministic.
    let mut indexed: Vec<(usize, &ScheduledCommand)> = trace.commands.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, cmd)| (cmd.at, *idx));

    let mut remaining_events = max_events;
    for (_, cmd) in indexed {
        // Advance pending simulation events strictly earlier than `cmd.at` first.
        while let Some(next_time) = engine.next_event_time() {
            if next_time >= cmd.at || remaining_events == 0 {
                break;
            }
            if !engine.step()? {
                break;
            }
            remaining_events -= 1;
        }
        if remaining_events == 0 {
            break;
        }
        // Only advance clock to `cmd.at` if no earlier event remains queued.
        if engine.clock().now() < cmd.at {
            engine.advance_clock_to(cmd.at)?;
        }
        match &cmd.command {
            ReplayCommand::InjectPacket {
                src_device,
                dst_device,
                link_id,
                size_bytes,
                ttl,
                payload,
            } => {
                let _ = engine.inject_packet(
                    *src_device,
                    *dst_device,
                    *link_id,
                    *size_bytes,
                    *ttl,
                    payload.clone(),
                )?;
            }
            ReplayCommand::Mutation(mutation) => {
                let _ = engine.schedule_mutation(cmd.at, mutation.clone())?;
            }
            ReplayCommand::ControlTimer { device_id, tag } => {
                let _ = engine.schedule_control_timer(cmd.at, *device_id, tag.clone())?;
            }
        }
    }

    if remaining_events > 0 {
        let _ = engine.run_to_idle(remaining_events)?;
    }

    Ok(ReplayReport {
        final_time: engine.clock().now(),
        stats: engine.stats().clone(),
        state_hash: engine.state_hash()?,
    })
}
