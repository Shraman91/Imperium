//! Headless synchronous discrete-event simulation engine for IMPERIUM.

mod clock;
mod engine;
mod error;
mod event;
mod link_runtime;
mod metrics;
mod replay;
mod rng;
mod scheduler;
mod snapshot;

pub use clock::SimClock;
pub use engine::{RunSummary, SimEngine};
pub use error::EngineError;
pub use event::{
    DispatchedEvent, EventKey, EventKind, EventPriority, LinkDirection, ScheduledEvent,
    SimEventKind, SimEventRecord, TopologyMutation,
};
pub use link_runtime::{
    DirectionalTxQueue, LinkRuntime, QueuedFrame, compute_serialization_ns, sample_jitter_ns,
    should_drop_packet,
};
pub use metrics::EngineStats;
pub use replay::{
    REPLAY_SCHEMA_VERSION, ReplayCommand, ReplayReport, ReplayTrace, ScheduledCommand, replay_trace,
};
pub use rng::{SimRng, SimRngState};
pub use scheduler::Scheduler;
pub use snapshot::{SNAPSHOT_SCHEMA_VERSION, SimSnapshot};
