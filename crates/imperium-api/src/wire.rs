//! Versioned JSON wire envelopes shared between REST API, WebSocket dual lanes, and clients.

use imperium_core::{
    DeviceId, DropReason, EventId, LinkId, PacketId, PacketState, SimTime, Topology,
};
use imperium_engine::TopologyMutation;
use imperium_net::NetworkSnapshot;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Current wire envelope schema version.
pub const WIRE_SCHEMA_VERSION: u32 = 1;

/// WebSocket close code sent when a slow consumer overflows the control replay ring.
pub const WS_CLOSE_RESYNC_REQUIRED: u16 = 4001;

/// Play/pause/stop lifecycle state reported authoritatively by the session actor.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayState {
    /// Simulation is stopped (topology replacement allowed).
    Stopped,
    /// Outer wall-clock driver advances virtual time continuously.
    Running,
    /// Simulation is paused mid-run (stepping and scheduled mutations allowed).
    Paused,
}

/// Reliable, sequenced control-lane event payload.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ControlEvent {
    /// Play state or simulation speed changed.
    SessionStateChanged {
        /// New play state.
        play_state: PlayState,
        /// Speed ratio in milli-multipliers (`1000` = `1.0x`).
        speed_milli: u32,
        /// Authoritative current virtual timestamp.
        sim_time_ns: u64,
    },
    /// Draft/full topology replaced while stopped.
    TopologyUpdated {
        /// New topology definition.
        topology: Box<Topology>,
    },
    /// Deterministic topology or fault mutation applied inside the DES.
    MutationApplied {
        /// Virtual timestamp when applied.
        sim_time_ns: u64,
        /// Applied mutation.
        mutation: TopologyMutation,
    },
    /// Deterministic topology or fault mutation rejected inside the DES.
    MutationRejected {
        /// Virtual timestamp when rejected.
        sim_time_ns: u64,
        /// Attempted mutation.
        mutation: TopologyMutation,
        /// Rejection reason.
        reason: String,
    },
    /// Sandboxed virtual terminal output emitted on a device.
    CliOutput {
        /// Target device ID.
        device_id: DeviceId,
        /// Lines emitted by the command.
        lines: Vec<String>,
        /// True if ongoing DES probes/timers were scheduled.
        pending: bool,
    },
    /// A client command succeeded.
    CommandAck {
        /// Client-supplied correlation ID (if any).
        request_id: Option<String>,
        /// Summary message.
        message: String,
    },
    /// A client command was rejected.
    CommandRejected {
        /// Client-supplied correlation ID (if any).
        request_id: Option<String>,
        /// Bounded rejection code.
        code: String,
        /// Human-readable reason.
        message: String,
    },
    /// Authoritative full snapshot sent when delta replay is impossible.
    FullSnapshot {
        /// Play state.
        play_state: PlayState,
        /// Speed ratio in milli-multipliers (`1000` = `1.0x`).
        speed_milli: u32,
        /// Full serialized `NetworkSnapshot`.
        snapshot: Box<NetworkSnapshot>,
    },
}

/// Sequenced control-lane envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlMessage {
    /// Wire schema version (`1`).
    pub v: u32,
    /// Bumped whenever state resets or restores from a snapshot.
    pub session_epoch: u64,
    /// Monotonic sequence number within `session_epoch`.
    pub seq: u64,
    /// Event body.
    pub event: ControlEvent,
}

/// Individual packet lifecycle pulse emitted on the lossy visual lane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PacketPulse {
    /// Authoritative event record ID.
    pub event_id: EventId,
    /// Authoritative virtual timestamp.
    pub sim_time_ns: u64,
    /// Packet identifier.
    pub packet_id: PacketId,
    /// Link associated with this transition, if any.
    pub link_id: Option<LinkId>,
    /// Device associated with this transition, if any.
    pub device_id: Option<DeviceId>,
    /// Lifecycle state reached.
    pub state: PacketState,
    /// Scheduled arrival virtual timestamp (when `Transmitted`).
    pub arrival_time_ns: Option<u64>,
    /// Explicit drop cause (when `Dropped` or `Expired`).
    pub drop_reason: Option<DropReason>,
}

/// Decimated visual summary emitted when a tick exceeds `max_pulses_per_batch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregatedPulse {
    /// Link identifier, if applicable.
    pub link_id: Option<LinkId>,
    /// Lifecycle state aggregated.
    pub state: PacketState,
    /// Explicit drop cause, if any.
    pub drop_reason: Option<DropReason>,
    /// Exact number of real transitions folded into this visual pulse.
    pub count: u64,
}

/// Lossy visual-lane batch frame sent to PixiJS renderers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PacketBatch {
    /// Wire schema version (`1`).
    pub v: u32,
    /// Session epoch at batch generation time.
    pub session_epoch: u64,
    /// Latest virtual timestamp covered by this batch.
    pub sim_time_ns: u64,
    /// Detailed individual packet pulses (capped at `max_pulses_per_batch`).
    pub packets: Vec<PacketPulse>,
    /// Overflow events aggregated by `(link_id, state, drop_reason)`.
    pub aggregated: Vec<AggregatedPulse>,
}

/// Authoritative session-scoped simulated network metrics (never exported to Prometheus).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    /// Wire schema version (`1`).
    pub v: u32,
    /// Current session epoch.
    pub session_epoch: u64,
    /// Current virtual timestamp in nanoseconds.
    pub sim_time_ns: u64,
    /// Current play state.
    pub play_state: PlayState,
    /// Speed multiplier in milli-units (`1000` = `1.0x`).
    pub speed_milli: u32,
    /// Pending events in scheduler priority queue.
    pub pending_events: usize,
    /// Total discrete events executed.
    pub events_executed: u64,
    /// Packets created.
    pub packets_created: u64,
    /// Packets placed in link TX queues.
    pub packets_queued: u64,
    /// Packets transmitted onto links.
    pub packets_transmitted: u64,
    /// Packets received at link endpoints.
    pub packets_received: u64,
    /// Packets forwarded at intermediate hops.
    pub packets_forwarded: u64,
    /// Packets delivered to destination.
    pub packets_delivered: u64,
    /// Packets dropped before delivery.
    pub packets_dropped: u64,
    /// Packets expired due to TTL.
    pub packets_expired: u64,
    /// Packet delivery ratio (`delivered / (delivered + dropped + expired)`), if denominator > 0.
    pub pdr: Option<f64>,
    /// Mean end-to-end virtual latency in nanoseconds across delivered packets.
    pub avg_latency_ns: Option<u64>,
    /// Peak directional TX queue depth observed (packets).
    pub max_tx_queue_depth_seen: usize,
    /// Total delivered payload bytes.
    pub bytes_delivered: u64,
    /// Drop and expiry counts by explicit reason.
    pub drops_by_reason: BTreeMap<DropReason, u64>,
    /// Current per-link directional TX queue depths `(a_to_b, b_to_a)` keyed by link ID string.
    pub link_queue_depths: BTreeMap<String, [usize; 2]>,
    /// Total ARP requests transmitted.
    pub arp_requests_sent: u64,
    /// Total DNS queries transmitted.
    pub dns_queries_sent: u64,
    /// Total TCP RTO retransmissions across connections.
    pub tcp_retransmissions: u64,
}

/// Lifecycle action accepted by REST and WS command endpoints.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LifecycleAction {
    /// Start continuous virtual-time stepping.
    Start,
    /// Pause continuous stepping without resetting state.
    Pause,
    /// Resume continuous stepping from paused state.
    Resume,
    /// Stop stepping (permits full draft topology replacement).
    Stop,
    /// Reset simulation back to initial topology & seed (bumps `session_epoch`).
    Reset,
    /// Execute `count` discrete events (`1..=10_000`).
    Step {
        /// Number of events to step.
        count: u64,
    },
    /// Change speed ratio in milli-units (`100..=100_000`, i.e., `0.1x..=100.0x`).
    SetSpeed {
        /// Speed ratio in milli-units.
        speed_milli: u32,
    },
}

/// Commands accepted over an authenticated WebSocket connection.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum WsCommandPayload {
    /// Lifecycle action (`start`, `pause`, `step`, etc.).
    Lifecycle(LifecycleAction),
    /// Schedule a deterministic topology/fault mutation.
    ScheduleMutation {
        /// Optional exact virtual timestamp (`>= now`); defaults to next quantized control tick.
        at_ns: Option<SimTime>,
        /// Mutation payload.
        mutation: TopologyMutation,
    },
    /// Execute a sandboxed virtual terminal command on `device_id`.
    Cli {
        /// Target device ID.
        device_id: DeviceId,
        /// Command line passed strictly to the typed virtual CLI parser.
        line: String,
    },
}

/// Frames sent by a WebSocket client to `/api/v1/ws`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum WsClientFrame {
    /// Must be the very first frame sent after connecting (single-use 30s ticket).
    Authenticate {
        /// Opaque single-use WS ticket from `POST /api/v1/sessions/{id}/ws-ticket`.
        ticket: String,
        /// Last known session epoch for delta replay.
        session_epoch: Option<u64>,
        /// Last applied control sequence number within `session_epoch`.
        last_seq: Option<u64>,
    },
    /// Authenticated runtime command.
    Command {
        /// Optional correlation ID echoed in `CommandAck` / `CommandRejected`.
        request_id: Option<String>,
        /// Command payload.
        command: WsCommandPayload,
    },
    /// Lightweight keepalive ping.
    Ping {
        /// Client-supplied timestamp echoed back unchanged.
        ts: u64,
    },
}

/// Frames emitted by the server on `/api/v1/ws`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum WsServerFrame {
    /// Sent once the single-use ticket is accepted and session lanes are attached atomically.
    Authenticated {
        /// Wire schema version (`1`).
        v: u32,
        /// Attached session ID.
        session_id: String,
        /// Current authoritative epoch.
        session_epoch: u64,
        /// Current authoritative sequence number.
        seq: u64,
        /// True if server replayed delta events; false if sending a `FullSnapshot`.
        replayed: bool,
    },
    /// Reliable, sequenced control-lane event.
    Control(Box<ControlMessage>),
    /// Lossy batched visual-lane packet pulses.
    PacketBatch(PacketBatch),
    /// Conflated simulated network telemetry snapshot.
    Telemetry(TelemetrySnapshot),
    /// Keepalive response.
    Pong {
        /// Echoed timestamp.
        ts: u64,
    },
}

// Custom `Deserialize` implementations avoid `serde::de::Content` buffering used by
// `#[serde(tag = ...)]`, which rejects non-string map keys (e.g., `BTreeMap<DeviceId, _>`)
// and `u128` inside JSON envelopes.

fn split_tagged_envelope<'de, D>(deserializer: D) -> Result<(String, Value), D::Error>
where
    D: Deserializer<'de>,
{
    let mut map = Map::<String, Value>::deserialize(deserializer)?;
    let kind = map
        .remove("type")
        .ok_or_else(|| de::Error::missing_field("type"))?
        .as_str()
        .ok_or_else(|| de::Error::custom("`type` must be a string"))?
        .to_string();
    let data = map.remove("data").unwrap_or(Value::Null);
    Ok((kind, data))
}

fn from_val<T, E>(v: Value) -> Result<T, E>
where
    T: for<'de> Deserialize<'de>,
    E: de::Error,
{
    serde_json::from_value(v).map_err(E::custom)
}

impl<'de> Deserialize<'de> for ControlEvent {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let (kind, data) = split_tagged_envelope(deserializer)?;
        match kind.as_str() {
            "session_state_changed" => {
                #[derive(Deserialize)]
                struct Inner {
                    play_state: PlayState,
                    speed_milli: u32,
                    sim_time_ns: u64,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::SessionStateChanged {
                    play_state: d.play_state,
                    speed_milli: d.speed_milli,
                    sim_time_ns: d.sim_time_ns,
                })
            }
            "topology_updated" => {
                #[derive(Deserialize)]
                struct Inner {
                    topology: Box<Topology>,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::TopologyUpdated {
                    topology: d.topology,
                })
            }
            "mutation_applied" => {
                #[derive(Deserialize)]
                struct Inner {
                    sim_time_ns: u64,
                    mutation: TopologyMutation,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::MutationApplied {
                    sim_time_ns: d.sim_time_ns,
                    mutation: d.mutation,
                })
            }
            "mutation_rejected" => {
                #[derive(Deserialize)]
                struct Inner {
                    sim_time_ns: u64,
                    mutation: TopologyMutation,
                    reason: String,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::MutationRejected {
                    sim_time_ns: d.sim_time_ns,
                    mutation: d.mutation,
                    reason: d.reason,
                })
            }
            "cli_output" => {
                #[derive(Deserialize)]
                struct Inner {
                    device_id: DeviceId,
                    lines: Vec<String>,
                    pending: bool,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::CliOutput {
                    device_id: d.device_id,
                    lines: d.lines,
                    pending: d.pending,
                })
            }
            "command_ack" => {
                #[derive(Deserialize)]
                struct Inner {
                    request_id: Option<String>,
                    message: String,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::CommandAck {
                    request_id: d.request_id,
                    message: d.message,
                })
            }
            "command_rejected" => {
                #[derive(Deserialize)]
                struct Inner {
                    request_id: Option<String>,
                    code: String,
                    message: String,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::CommandRejected {
                    request_id: d.request_id,
                    code: d.code,
                    message: d.message,
                })
            }
            "full_snapshot" => {
                #[derive(Deserialize)]
                struct Inner {
                    play_state: PlayState,
                    speed_milli: u32,
                    snapshot: Box<NetworkSnapshot>,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::FullSnapshot {
                    play_state: d.play_state,
                    speed_milli: d.speed_milli,
                    snapshot: d.snapshot,
                })
            }
            other => Err(de::Error::custom(format!(
                "unknown ControlEvent type `{other}`"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for WsCommandPayload {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let (kind, data) = split_tagged_envelope(deserializer)?;
        match kind.as_str() {
            "lifecycle" => Ok(Self::Lifecycle(from_val(data)?)),
            "schedule_mutation" => {
                #[derive(Deserialize)]
                struct Inner {
                    at_ns: Option<SimTime>,
                    mutation: TopologyMutation,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::ScheduleMutation {
                    at_ns: d.at_ns,
                    mutation: d.mutation,
                })
            }
            "cli" => {
                #[derive(Deserialize)]
                struct Inner {
                    device_id: DeviceId,
                    line: String,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Cli {
                    device_id: d.device_id,
                    line: d.line,
                })
            }
            other => Err(de::Error::custom(format!(
                "unknown WsCommandPayload type `{other}`"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for WsClientFrame {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let (kind, data) = split_tagged_envelope(deserializer)?;
        match kind.as_str() {
            "authenticate" => {
                #[derive(Deserialize)]
                struct Inner {
                    ticket: String,
                    session_epoch: Option<u64>,
                    last_seq: Option<u64>,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Authenticate {
                    ticket: d.ticket,
                    session_epoch: d.session_epoch,
                    last_seq: d.last_seq,
                })
            }
            "command" => {
                #[derive(Deserialize)]
                struct Inner {
                    request_id: Option<String>,
                    command: WsCommandPayload,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Command {
                    request_id: d.request_id,
                    command: d.command,
                })
            }
            "ping" => {
                #[derive(Deserialize)]
                struct Inner {
                    ts: u64,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Ping { ts: d.ts })
            }
            other => Err(de::Error::custom(format!(
                "unknown WsClientFrame type `{other}`"
            ))),
        }
    }
}

impl<'de> Deserialize<'de> for WsServerFrame {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let (kind, data) = split_tagged_envelope(deserializer)?;
        match kind.as_str() {
            "authenticated" => {
                #[derive(Deserialize)]
                struct Inner {
                    v: u32,
                    session_id: String,
                    session_epoch: u64,
                    seq: u64,
                    replayed: bool,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Authenticated {
                    v: d.v,
                    session_id: d.session_id,
                    session_epoch: d.session_epoch,
                    seq: d.seq,
                    replayed: d.replayed,
                })
            }
            "control" => Ok(Self::Control(from_val(data)?)),
            "packet_batch" => Ok(Self::PacketBatch(from_val(data)?)),
            "telemetry" => Ok(Self::Telemetry(from_val(data)?)),
            "pong" => {
                #[derive(Deserialize)]
                struct Inner {
                    ts: u64,
                }
                let d: Inner = from_val(data)?;
                Ok(Self::Pong { ts: d.ts })
            }
            other => Err(de::Error::custom(format!(
                "unknown WsServerFrame type `{other}`"
            ))),
        }
    }
}
