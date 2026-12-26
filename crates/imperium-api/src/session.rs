//! Isolated per-session Tokio actors, dual-lane broadcast fan-out, and `SessionManager`.

use crate::config::ApiConfig;
use crate::error::ApiError;
use crate::metrics::RuntimeMetrics;
use crate::wire::{
    AggregatedPulse, ControlEvent, ControlMessage, LifecycleAction, PacketBatch, PacketPulse,
    PlayState, TelemetrySnapshot, WIRE_SCHEMA_VERSION,
};
use imperium_core::{DeviceId, DropReason, LinkId, PacketState, SimTime, Topology};
use imperium_engine::{SimEventKind, SimEventRecord, TopologyMutation};
use imperium_net::{ArpConfig, CliExecResult, NetworkSim, NetworkSnapshot, SwitchConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

const TICK_INTERVAL_MS: u64 = 25;
const MIN_SPEED_MILLI: u32 = 100; // 0.1x
const MAX_SPEED_MILLI: u32 = 100_000; // 100.0x
const MAX_STEP_COUNT: u64 = 10_000;
const VISUAL_CHANNEL_CAP: usize = 64;

/// Summary view of a live session returned by REST endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Session identifier.
    pub id: String,
    /// Owning principal ID.
    pub owner_id: String,
    /// Current play state.
    pub play_state: PlayState,
    /// Speed multiplier in milli-units (`1000` = `1.0x`).
    pub speed_milli: u32,
    /// Session epoch (bumped on reset/snapshot load/topology replace).
    pub session_epoch: u64,
    /// Latest control-lane sequence number.
    pub seq: u64,
    /// Current virtual timestamp in nanoseconds.
    pub sim_time_ns: u64,
    /// Initial deterministic seed.
    pub seed: u64,
    /// Active device count.
    pub device_count: usize,
    /// Active link count.
    pub link_count: usize,
}

/// Full session detail including topology definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    /// Summary metadata.
    #[serde(flatten)]
    pub summary: SessionSummary,
    /// Current authoritative topology graph.
    pub topology: Topology,
}

/// Filter parameters for querying simulation event logs.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EventQuery {
    /// Optional device ID filter.
    pub device_id: Option<u32>,
    /// Optional link ID filter.
    pub link_id: Option<u32>,
    /// Optional packet state filter (`created`, `queued`, `transmitted`, `received`, `forwarded`, `delivered`, `dropped`, `expired`).
    pub state: Option<String>,
    /// Minimum virtual timestamp (inclusive, nanoseconds).
    pub min_time_ns: Option<u64>,
    /// Maximum virtual timestamp (inclusive, nanoseconds).
    pub max_time_ns: Option<u64>,
    /// Offset into matching results.
    pub offset: Option<usize>,
    /// Maximum results returned (`1..=1000`, default `200`).
    pub limit: Option<usize>,
    /// Response format (`json` or `csv`).
    pub format: Option<String>,
}

/// Returned atomically when a WebSocket client attaches to a session actor.
pub struct SubscriptionAttach {
    /// Session ID.
    pub session_id: String,
    /// Current session epoch.
    pub session_epoch: u64,
    /// Current control sequence number.
    pub current_seq: u64,
    /// True if delta replay succeeded; false if full snapshot is included.
    pub replayed: bool,
    /// Sequenced control messages to replay (when `replayed == true`).
    pub replay_messages: Vec<ControlMessage>,
    /// Authoritative full snapshot (when `replayed == false`).
    pub full_snapshot: Option<ControlMessage>,
    /// Live reliable control receiver subscribed atomically alongside replay/snapshot.
    pub control_rx: broadcast::Receiver<ControlMessage>,
    /// Live lossy visual packet receiver.
    pub visual_rx: broadcast::Receiver<PacketBatch>,
    /// Conflated telemetry watch receiver.
    pub telemetry_rx: watch::Receiver<TelemetrySnapshot>,
    /// Initial telemetry snapshot.
    pub initial_telemetry: TelemetrySnapshot,
}

/// Command messages routed over a bounded `mpsc` inbox into a single session actor.
enum SessionCommand {
    GetDetail {
        reply: oneshot::Sender<Result<SessionDetail, ApiError>>,
    },
    GetTelemetry {
        reply: oneshot::Sender<Result<TelemetrySnapshot, ApiError>>,
    },
    GetSnapshot {
        reply: oneshot::Sender<Result<NetworkSnapshot, ApiError>>,
    },
    LoadSnapshot {
        snapshot: Box<NetworkSnapshot>,
        reply: oneshot::Sender<Result<SessionSummary, ApiError>>,
    },
    ReplaceTopology {
        topology: Box<Topology>,
        seed: Option<u64>,
        reply: oneshot::Sender<Result<SessionDetail, ApiError>>,
    },
    Lifecycle {
        request_id: Option<String>,
        action: LifecycleAction,
        reply: oneshot::Sender<Result<SessionSummary, ApiError>>,
    },
    ScheduleMutation {
        request_id: Option<String>,
        at_ns: Option<SimTime>,
        mutation: TopologyMutation,
        reply: oneshot::Sender<Result<SimTime, ApiError>>,
    },
    ExecuteCli {
        request_id: Option<String>,
        device_id: DeviceId,
        line: String,
        reply: oneshot::Sender<Result<CliExecResult, ApiError>>,
    },
    QueryEvents {
        query: EventQuery,
        reply: oneshot::Sender<Result<Vec<SimEventRecord>, ApiError>>,
    },
    Subscribe {
        requested_epoch: Option<u64>,
        last_seq: Option<u64>,
        reply: oneshot::Sender<SubscriptionAttach>,
    },
    Shutdown,
}

/// Public cloneable handle pointing to an isolated session actor.
#[derive(Clone)]
pub struct SessionHandle {
    /// Session ID.
    pub id: String,
    /// Owning principal ID.
    pub owner_id: String,
    inbox: mpsc::Sender<SessionCommand>,
    last_activity: Arc<RwLock<Instant>>,
    active_ws: Arc<AtomicUsize>,
    max_ws: usize,
    metrics: RuntimeMetrics,
}

impl SessionHandle {
    /// Record recent client activity to defer idle eviction.
    async fn touch(&self) {
        *self.last_activity.write().await = Instant::now();
    }

    /// True if session has been idle longer than `timeout`.
    async fn is_idle(&self, timeout: Duration) -> bool {
        self.active_ws.load(Ordering::Acquire) == 0
            && Instant::now().duration_since(*self.last_activity.read().await) > timeout
    }

    /// Attempt to reserve a WebSocket connection slot for this session.
    pub fn try_acquire_ws_slot(&self) -> Result<WsSlotGuard, ApiError> {
        let mut current = self.active_ws.load(Ordering::Acquire);
        loop {
            if current >= self.max_ws {
                self.metrics.inc_rejected("limit_exceeded");
                return Err(ApiError::TooManyRequests(
                    "session WebSocket connection limit reached".to_string(),
                ));
            }
            match self.active_ws.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.metrics.ws_connections_active.inc();
                    return Ok(WsSlotGuard {
                        active_ws: Arc::clone(&self.active_ws),
                        metrics: self.metrics.clone(),
                    });
                }
                Err(next) => current = next,
            }
        }
    }

    fn send_cmd(&self, cmd: SessionCommand) -> Result<(), ApiError> {
        self.inbox.try_send(cmd).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => {
                self.metrics.inc_rejected("inbox_full");
                ApiError::TooManyRequests("session command inbox is full".to_string())
            }
            mpsc::error::TrySendError::Closed(_) => {
                self.metrics.inc_rejected("not_found");
                ApiError::NotFound("session has closed".to_string())
            }
        })
    }

    /// Fetch full session detail including topology.
    pub async fn detail(&self) -> Result<SessionDetail, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::GetDetail { reply: tx })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Fetch current simulated network telemetry snapshot.
    pub async fn telemetry(&self) -> Result<TelemetrySnapshot, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::GetTelemetry { reply: tx })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Export full authoritative `NetworkSnapshot`.
    pub async fn snapshot(&self) -> Result<NetworkSnapshot, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::GetSnapshot { reply: tx })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Restore session from a validated `NetworkSnapshot` (bumps `session_epoch`).
    pub async fn load_snapshot(
        &self,
        snapshot: NetworkSnapshot,
    ) -> Result<SessionSummary, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::LoadSnapshot {
            snapshot: Box::new(snapshot),
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Replace full draft topology while simulation is stopped.
    pub async fn replace_topology(
        &self,
        topology: Topology,
        seed: Option<u64>,
    ) -> Result<SessionDetail, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::ReplaceTopology {
            topology: Box::new(topology),
            seed,
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Run a lifecycle command (`start`, `pause`, `resume`, `stop`, `reset`, `step`, `set_speed`).
    pub async fn lifecycle(
        &self,
        request_id: Option<String>,
        action: LifecycleAction,
    ) -> Result<SessionSummary, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::Lifecycle {
            request_id,
            action,
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Schedule a deterministic topology or fault mutation onto the event queue.
    pub async fn schedule_mutation(
        &self,
        request_id: Option<String>,
        at_ns: Option<SimTime>,
        mutation: TopologyMutation,
    ) -> Result<SimTime, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::ScheduleMutation {
            request_id,
            at_ns,
            mutation,
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Execute a sandboxed virtual terminal command strictly through `NetworkSim::execute_cli`.
    pub async fn execute_cli(
        &self,
        request_id: Option<String>,
        device_id: DeviceId,
        line: String,
    ) -> Result<CliExecResult, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::ExecuteCli {
            request_id,
            device_id,
            line,
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Query filtered simulation events from the bounded session event log.
    pub async fn query_events(&self, query: EventQuery) -> Result<Vec<SimEventRecord>, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::QueryEvents { query, reply: tx })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))?
    }

    /// Atomically subscribe to control, visual, and telemetry lanes with replay-or-snapshot.
    pub async fn subscribe(
        &self,
        requested_epoch: Option<u64>,
        last_seq: Option<u64>,
    ) -> Result<SubscriptionAttach, ApiError> {
        self.touch().await;
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SessionCommand::Subscribe {
            requested_epoch,
            last_seq,
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ApiError::NotFound("session closed".to_string()))
    }

    /// Signal the actor task to terminate cleanly.
    pub fn shutdown(&self) {
        let _ = self.inbox.try_send(SessionCommand::Shutdown);
    }
}

/// RAII guard decrementing session and global WebSocket counts on disconnect.
pub struct WsSlotGuard {
    active_ws: Arc<AtomicUsize>,
    metrics: RuntimeMetrics,
}

impl Drop for WsSlotGuard {
    fn drop(&mut self) {
        self.active_ws.fetch_sub(1, Ordering::AcqRel);
        self.metrics.ws_connections_active.dec();
    }
}

struct SessionEntry {
    handle: SessionHandle,
    task: JoinHandle<()>,
}

/// Owns all active isolated simulation actors and enforces global/per-owner limits.
#[derive(Clone)]
pub struct SessionManager {
    sessions: Arc<RwLock<BTreeMap<String, SessionEntry>>>,
    config: ApiConfig,
    metrics: RuntimeMetrics,
}

impl SessionManager {
    /// Construct a new session manager.
    pub fn new(config: ApiConfig, metrics: RuntimeMetrics) -> Self {
        Self {
            sessions: Arc::new(RwLock::new(BTreeMap::new())),
            config,
            metrics,
        }
    }

    /// Spawn a background task that periodically evicts idle sessions.
    pub fn spawn_idle_sweeper(&self) -> JoinHandle<()> {
        let mgr = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(mgr.config.idle_sweep_interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                mgr.evict_idle_sessions().await;
            }
        })
    }

    /// Evict sessions idle past `session_idle_timeout`.
    pub async fn evict_idle_sessions(&self) {
        let mut to_stop = Vec::new();
        {
            let map = self.sessions.read().await;
            for (id, entry) in map.iter() {
                if entry.handle.is_idle(self.config.session_idle_timeout).await {
                    to_stop.push(id.clone());
                }
            }
        }
        for id in to_stop {
            self.remove_unchecked(&id).await;
        }
    }

    /// Create a fresh isolated simulation session owned by `owner_id`.
    pub async fn create_session(
        &self,
        owner_id: &str,
        topology: Topology,
        seed: u64,
        switch_config: SwitchConfig,
        arp_config: ArpConfig,
    ) -> Result<SessionDetail, ApiError> {
        topology.validate()?;
        let sim = NetworkSim::new(
            topology.clone(),
            seed,
            switch_config.clone(),
            arp_config.clone(),
        )?;
        self.register_actor(owner_id, sim, topology, seed, switch_config, arp_config)
            .await
    }

    /// Clone an existing session (owned by caller) into a new isolated actor via snapshot fork.
    pub async fn clone_session(
        &self,
        owner_id: &str,
        source_session_id: &str,
    ) -> Result<SessionDetail, ApiError> {
        let src = self.get_owned(owner_id, source_session_id).await?;
        let snap = src.snapshot().await?;
        let seed = seed_u64_from_bytes(snap.engine.rng_state.seed);
        let topology = snap.engine.topology.clone();
        let switch_config = snap.switch_config.clone();
        let arp_config = snap.arp_config.clone();
        let sim = NetworkSim::restore(snap)?;
        self.register_actor(owner_id, sim, topology, seed, switch_config, arp_config)
            .await
    }

    async fn register_actor(
        &self,
        owner_id: &str,
        sim: NetworkSim,
        initial_topology: Topology,
        initial_seed: u64,
        switch_config: SwitchConfig,
        arp_config: ArpConfig,
    ) -> Result<SessionDetail, ApiError> {
        let session_id = format!("sim_{}", Uuid::new_v4().simple());
        let (inbox_tx, inbox_rx) = mpsc::channel(self.config.session_inbox_capacity);
        let (control_tx, _) = broadcast::channel(self.config.control_channel_cap);
        let (visual_tx, _) = broadcast::channel(VISUAL_CHANNEL_CAP);
        let initial_telemetry = build_telemetry(&sim, 1, PlayState::Stopped, 1_000);
        let (telemetry_tx, _) = watch::channel(initial_telemetry);

        let handle = SessionHandle {
            id: session_id.clone(),
            owner_id: owner_id.to_string(),
            inbox: inbox_tx,
            last_activity: Arc::new(RwLock::new(Instant::now())),
            active_ws: Arc::new(AtomicUsize::new(0)),
            max_ws: self.config.max_ws_per_session,
            metrics: self.metrics.clone(),
        };

        let actor = SessionActor {
            id: session_id.clone(),
            owner_id: owner_id.to_string(),
            sim,
            initial_topology,
            initial_seed,
            switch_config,
            arp_config,
            play_state: PlayState::Stopped,
            speed_milli: 1_000,
            session_epoch: 1,
            seq: 0,
            replay_ring: VecDeque::with_capacity(self.config.control_replay_ring_len.min(256)),
            replay_ring_cap: self.config.control_replay_ring_len,
            max_pulses_per_batch: self.config.max_pulses_per_batch,
            max_events_per_tick: self.config.max_events_per_tick,
            control_quantum_ns: self.config.control_quantum_ns,
            last_seen_log_id: None,
            control_tx,
            visual_tx,
            telemetry_tx,
            metrics: self.metrics.clone(),
        };

        {
            let mut map = self.sessions.write().await;
            if map.len() >= self.config.max_sessions {
                self.metrics.inc_rejected("limit_exceeded");
                return Err(ApiError::TooManyRequests(
                    "global active session limit reached".to_string(),
                ));
            }
            let owner_count = map
                .values()
                .filter(|entry| entry.handle.owner_id == owner_id)
                .count();
            if owner_count >= self.config.max_sessions_per_owner {
                self.metrics.inc_rejected("limit_exceeded");
                return Err(ApiError::TooManyRequests(
                    "per-owner active session limit reached".to_string(),
                ));
            }
            let metrics_guard = self.metrics.clone();
            metrics_guard.sim_sessions_active.inc();
            let task = tokio::spawn(async move {
                actor.run(inbox_rx).await;
                metrics_guard.sim_sessions_active.dec();
            });
            map.insert(
                session_id,
                SessionEntry {
                    handle: handle.clone(),
                    task,
                },
            );
        }

        handle.detail().await
    }

    /// Look up a session strictly owned by `owner_id`.
    /// Returns `NotFound` for both missing and foreign sessions to prevent enumeration.
    pub async fn get_owned(
        &self,
        owner_id: &str,
        session_id: &str,
    ) -> Result<SessionHandle, ApiError> {
        let map = self.sessions.read().await;
        let Some(entry) = map.get(session_id) else {
            return Err(ApiError::NotFound("session not found".to_string()));
        };
        if entry.handle.owner_id != owner_id {
            self.metrics.inc_rejected("forbidden");
            return Err(ApiError::NotFound("session not found".to_string()));
        }
        Ok(entry.handle.clone())
    }

    /// List summaries for all active sessions owned strictly by `owner_id`.
    pub async fn list_owned(&self, owner_id: &str) -> Result<Vec<SessionSummary>, ApiError> {
        let handles: Vec<SessionHandle> = {
            let map = self.sessions.read().await;
            map.values()
                .filter(|entry| entry.handle.owner_id == owner_id)
                .map(|entry| entry.handle.clone())
                .collect()
        };
        let mut out = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Ok(detail) = handle.detail().await {
                out.push(detail.summary);
            }
        }
        Ok(out)
    }

    /// Delete and stop a session owned by `owner_id`.
    pub async fn delete_owned(&self, owner_id: &str, session_id: &str) -> Result<(), ApiError> {
        let entry = {
            let mut map = self.sessions.write().await;
            match map.get(session_id) {
                None => return Err(ApiError::NotFound("session not found".to_string())),
                Some(existing) if existing.handle.owner_id != owner_id => {
                    self.metrics.inc_rejected("forbidden");
                    return Err(ApiError::NotFound("session not found".to_string()));
                }
                Some(_) => map.remove(session_id),
            }
        };
        if let Some(e) = entry {
            e.handle.shutdown();
            let _ = tokio::time::timeout(Duration::from_secs(2), e.task).await;
        }
        Ok(())
    }

    async fn remove_unchecked(&self, session_id: &str) {
        let entry = self.sessions.write().await.remove(session_id);
        if let Some(e) = entry {
            e.handle.shutdown();
            let _ = tokio::time::timeout(Duration::from_secs(2), e.task).await;
        }
    }

    /// Gracefully shut down every active session actor.
    pub async fn shutdown_all(&self) {
        let entries: Vec<SessionEntry> = {
            let mut map = self.sessions.write().await;
            std::mem::take(&mut *map).into_values().collect()
        };
        for entry in entries {
            entry.handle.shutdown();
            let _ = tokio::time::timeout(Duration::from_secs(2), entry.task).await;
        }
    }
}

struct SessionActor {
    id: String,
    owner_id: String,
    sim: NetworkSim,
    initial_topology: Topology,
    initial_seed: u64,
    switch_config: SwitchConfig,
    arp_config: ArpConfig,
    play_state: PlayState,
    speed_milli: u32,
    session_epoch: u64,
    seq: u64,
    replay_ring: VecDeque<ControlMessage>,
    replay_ring_cap: usize,
    max_pulses_per_batch: usize,
    max_events_per_tick: u64,
    control_quantum_ns: u64,
    last_seen_log_id: Option<u64>,
    control_tx: broadcast::Sender<ControlMessage>,
    visual_tx: broadcast::Sender<PacketBatch>,
    telemetry_tx: watch::Sender<TelemetrySnapshot>,
    metrics: RuntimeMetrics,
}

impl SessionActor {
    async fn run(mut self, mut inbox: mpsc::Receiver<SessionCommand>) {
        let mut ticker = tokio::time::interval(Duration::from_millis(TICK_INTERVAL_MS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                maybe_cmd = inbox.recv() => {
                    let Some(cmd) = maybe_cmd else { break; };
                    if matches!(cmd, SessionCommand::Shutdown) {
                        break;
                    }
                    self.handle_command(cmd);
                }
                _ = ticker.tick(), if self.play_state == PlayState::Running => {
                    self.run_tick();
                }
            }
        }
    }

    fn run_tick(&mut self) {
        let started = Instant::now();
        let dt_ns =
            (TICK_INTERVAL_MS as u128 * 1_000_000u128 * self.speed_milli as u128) / 1_000u128;
        let dt_ns = u64::try_from(dt_ns).unwrap_or(u64::MAX);
        let now = self.sim.engine().clock().now();
        if let Ok(target) = now.checked_add_ns(dt_ns) {
            match self.sim.run_until(target, self.max_events_per_tick) {
                Ok(_summary) => {
                    let next_time = self.sim.engine().next_event_time();
                    if next_time.is_none_or(|t| t > target) {
                        let _ = self.sim.engine_mut().advance_clock_to(target);
                    }
                }
                Err(err) => {
                    tracing::warn!(session_id = %self.id, error = %err, "simulation tick halted");
                    self.play_state = PlayState::Paused;
                    self.emit_control(ControlEvent::SessionStateChanged {
                        play_state: self.play_state,
                        speed_milli: self.speed_milli,
                        sim_time_ns: self.sim.engine().clock().now().as_nanos(),
                    });
                }
            }
        }
        let elapsed_s = started.elapsed().as_secs_f64();
        self.metrics.sim_tick_duration_seconds.observe(elapsed_s);
        self.drain_new_events();
        self.publish_telemetry();
    }

    fn handle_command(&mut self, cmd: SessionCommand) {
        match cmd {
            SessionCommand::GetDetail { reply } => {
                let _ = reply.send(Ok(self.detail()));
            }
            SessionCommand::GetTelemetry { reply } => {
                let snap = self.current_telemetry();
                let _ = reply.send(Ok(snap));
            }
            SessionCommand::GetSnapshot { reply } => {
                let _ = reply.send(Ok(self.sim.snapshot()));
            }
            SessionCommand::LoadSnapshot { snapshot, reply } => {
                let res = self.apply_load_snapshot(*snapshot);
                let _ = reply.send(res);
            }
            SessionCommand::ReplaceTopology {
                topology,
                seed,
                reply,
            } => {
                let res = self.apply_replace_topology(*topology, seed);
                let _ = reply.send(res);
            }
            SessionCommand::Lifecycle {
                request_id,
                action,
                reply,
            } => {
                let res = self.apply_lifecycle(request_id, action);
                let _ = reply.send(res);
            }
            SessionCommand::ScheduleMutation {
                request_id,
                at_ns,
                mutation,
                reply,
            } => {
                let res = self.apply_schedule_mutation(request_id, at_ns, mutation);
                let _ = reply.send(res);
            }
            SessionCommand::ExecuteCli {
                request_id,
                device_id,
                line,
                reply,
            } => {
                let res = self.apply_cli(request_id, device_id, &line);
                let _ = reply.send(res);
            }
            SessionCommand::QueryEvents { query, reply } => {
                let res = self.filter_events(&query);
                let _ = reply.send(res);
            }
            SessionCommand::Subscribe {
                requested_epoch,
                last_seq,
                reply,
            } => {
                let attach = self.attach_subscriber(requested_epoch, last_seq);
                let _ = reply.send(attach);
            }
            SessionCommand::Shutdown => {}
        }
    }

    fn apply_load_snapshot(
        &mut self,
        snapshot: NetworkSnapshot,
    ) -> Result<SessionSummary, ApiError> {
        let restored = NetworkSim::restore(snapshot)?;
        self.initial_seed = seed_u64_from_bytes(restored.engine().snapshot().rng_state.seed);
        self.initial_topology = restored.engine().topology().clone();
        self.last_seen_log_id = restored.engine().event_log().back().map(|r| r.id.0);
        self.sim = restored;
        self.play_state = PlayState::Paused;
        self.bump_epoch_with_full_snapshot();
        Ok(self.summary())
    }

    fn apply_replace_topology(
        &mut self,
        topology: Topology,
        seed: Option<u64>,
    ) -> Result<SessionDetail, ApiError> {
        if self.play_state != PlayState::Stopped {
            return Err(ApiError::Conflict(
                "stop or reset the session before replacing the full topology; use scheduled mutations while running/paused".to_string(),
            ));
        }
        topology.validate()?;
        let new_seed = seed.unwrap_or(self.initial_seed);
        let sim = NetworkSim::new(
            topology.clone(),
            new_seed,
            self.switch_config.clone(),
            self.arp_config.clone(),
        )?;
        self.sim = sim;
        self.initial_topology = topology;
        self.initial_seed = new_seed;
        self.last_seen_log_id = None;
        self.bump_epoch_with_full_snapshot();
        Ok(self.detail())
    }

    fn apply_lifecycle(
        &mut self,
        request_id: Option<String>,
        action: LifecycleAction,
    ) -> Result<SessionSummary, ApiError> {
        match action {
            LifecycleAction::Start => {
                self.play_state = PlayState::Running;
                self.emit_state_changed();
            }
            LifecycleAction::Pause => {
                self.play_state = PlayState::Paused;
                self.emit_state_changed();
            }
            LifecycleAction::Resume => {
                self.play_state = PlayState::Running;
                self.emit_state_changed();
            }
            LifecycleAction::Stop => {
                self.play_state = PlayState::Stopped;
                self.emit_state_changed();
            }
            LifecycleAction::Reset => {
                let sim = NetworkSim::new(
                    self.initial_topology.clone(),
                    self.initial_seed,
                    self.switch_config.clone(),
                    self.arp_config.clone(),
                )?;
                self.sim = sim;
                self.play_state = PlayState::Stopped;
                self.last_seen_log_id = None;
                self.bump_epoch_with_full_snapshot();
            }
            LifecycleAction::Step { count } => {
                if count == 0 || count > MAX_STEP_COUNT {
                    self.metrics.inc_rejected("invalid");
                    return Err(ApiError::BadRequest(format!(
                        "step count must be 1..={MAX_STEP_COUNT}"
                    )));
                }
                if self.play_state == PlayState::Running {
                    self.play_state = PlayState::Paused;
                }
                let started = Instant::now();
                for _ in 0..count {
                    match self.sim.step() {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(err) => {
                            self.emit_control(ControlEvent::CommandRejected {
                                request_id,
                                code: "step_error".to_string(),
                                message: err.to_string(),
                            });
                            return Err(ApiError::from(err));
                        }
                    }
                }
                self.metrics
                    .sim_tick_duration_seconds
                    .observe(started.elapsed().as_secs_f64());
                self.drain_new_events();
                self.emit_state_changed();
            }
            LifecycleAction::SetSpeed { speed_milli } => {
                if !(MIN_SPEED_MILLI..=MAX_SPEED_MILLI).contains(&speed_milli) {
                    self.metrics.inc_rejected("invalid");
                    return Err(ApiError::BadRequest(format!(
                        "speed_milli must be {MIN_SPEED_MILLI}..={MAX_SPEED_MILLI}"
                    )));
                }
                self.speed_milli = speed_milli;
                self.emit_state_changed();
            }
        }
        if let Some(req_id) = request_id {
            self.emit_control(ControlEvent::CommandAck {
                request_id: Some(req_id),
                message: "lifecycle updated".to_string(),
            });
        }
        self.publish_telemetry();
        Ok(self.summary())
    }

    fn apply_schedule_mutation(
        &mut self,
        request_id: Option<String>,
        at_ns: Option<SimTime>,
        mutation: TopologyMutation,
    ) -> Result<SimTime, ApiError> {
        let now = self.sim.engine().clock().now();
        let target = match at_ns {
            Some(t) if t < now => {
                self.metrics.inc_rejected("invalid");
                return Err(ApiError::BadRequest(
                    "mutation timestamp cannot be earlier than current virtual clock".to_string(),
                ));
            }
            Some(t) => t,
            None => self
                .sim
                .engine()
                .next_control_tick(self.control_quantum_ns)?,
        };
        self.sim.schedule_mutation(target, mutation)?;
        self.emit_control(ControlEvent::CommandAck {
            request_id,
            message: format!("mutation scheduled at {} ns", target.as_nanos()),
        });
        self.publish_telemetry();
        Ok(target)
    }

    fn apply_cli(
        &mut self,
        request_id: Option<String>,
        device_id: DeviceId,
        line: &str,
    ) -> Result<CliExecResult, ApiError> {
        if line.trim().is_empty() || line.len() > 256 {
            self.metrics.inc_rejected("invalid");
            return Err(ApiError::BadRequest(
                "CLI line must be 1..=256 bytes".to_string(),
            ));
        }
        match self.sim.execute_cli(device_id, line) {
            Ok(res) => {
                self.emit_control(ControlEvent::CliOutput {
                    device_id,
                    lines: res.lines.clone(),
                    pending: res.pending,
                });
                if let Some(req_id) = request_id {
                    self.emit_control(ControlEvent::CommandAck {
                        request_id: Some(req_id),
                        message: "cli executed".to_string(),
                    });
                }
                self.drain_new_events();
                self.publish_telemetry();
                Ok(res)
            }
            Err(err) => {
                self.metrics.inc_rejected("invalid");
                self.emit_control(ControlEvent::CommandRejected {
                    request_id,
                    code: "cli_error".to_string(),
                    message: err.to_string(),
                });
                Err(ApiError::from(err))
            }
        }
    }

    fn filter_events(&self, query: &EventQuery) -> Result<Vec<SimEventRecord>, ApiError> {
        let state_filter = match query.state.as_deref() {
            Some(raw) => Some(parse_packet_state(raw)?),
            None => None,
        };
        let limit = query.limit.unwrap_or(200).clamp(1, 1_000);
        let offset = query.offset.unwrap_or(0);

        let matched = self
            .sim
            .engine()
            .event_log()
            .iter()
            .filter(|rec| {
                if let Some(min_t) = query.min_time_ns
                    && rec.time.as_nanos() < min_t
                {
                    return false;
                }
                if let Some(max_t) = query.max_time_ns
                    && rec.time.as_nanos() > max_t
                {
                    return false;
                }
                match &rec.kind {
                    SimEventKind::PacketLifecycle {
                        device_id,
                        link_id,
                        state,
                        ..
                    } => {
                        if let Some(d) = query.device_id
                            && device_id.map(|id| id.0) != Some(d)
                        {
                            return false;
                        }
                        if let Some(l) = query.link_id
                            && link_id.map(|id| id.0) != Some(l)
                        {
                            return false;
                        }
                        if let Some(st) = state_filter
                            && *state != st
                        {
                            return false;
                        }
                        true
                    }
                    SimEventKind::ControlTimerFired { device_id, .. } => {
                        query.link_id.is_none()
                            && state_filter.is_none()
                            && query.device_id.is_none_or(|d| device_id.0 == d)
                    }
                    SimEventKind::MutationApplied { .. }
                    | SimEventKind::MutationRejected { .. } => {
                        query.device_id.is_none()
                            && query.link_id.is_none()
                            && state_filter.is_none()
                    }
                }
            })
            .skip(offset)
            .take(limit)
            .cloned()
            .collect();
        Ok(matched)
    }

    fn drain_new_events(&mut self) {
        let new_records: Vec<SimEventRecord> = self
            .sim
            .engine()
            .event_log()
            .iter()
            .filter(|rec| match self.last_seen_log_id {
                Some(last) => rec.id.0 > last,
                None => true,
            })
            .cloned()
            .collect();
        if let Some(last) = new_records.last() {
            self.last_seen_log_id = Some(last.id.0);
        }

        let mut pulses = Vec::new();
        let mut agg: BTreeMap<(Option<LinkId>, PacketState, Option<DropReason>), u64> =
            BTreeMap::new();

        for rec in new_records {
            match rec.kind {
                SimEventKind::PacketLifecycle {
                    packet_id,
                    link_id,
                    device_id,
                    state,
                    arrival_time,
                    drop_reason,
                } => {
                    if pulses.len() < self.max_pulses_per_batch {
                        pulses.push(PacketPulse {
                            event_id: rec.id,
                            sim_time_ns: rec.time.as_nanos(),
                            packet_id,
                            link_id,
                            device_id,
                            state,
                            arrival_time_ns: arrival_time.map(SimTime::as_nanos),
                            drop_reason,
                        });
                    } else {
                        *agg.entry((link_id, state, drop_reason)).or_insert(0) += 1;
                    }
                }
                SimEventKind::MutationApplied { mutation } => {
                    self.emit_control(ControlEvent::MutationApplied {
                        sim_time_ns: rec.time.as_nanos(),
                        mutation,
                    });
                }
                SimEventKind::MutationRejected { mutation, reason } => {
                    self.emit_control(ControlEvent::MutationRejected {
                        sim_time_ns: rec.time.as_nanos(),
                        mutation,
                        reason,
                    });
                }
                SimEventKind::ControlTimerFired { .. } => {}
            }
        }

        if (!pulses.is_empty() || !agg.is_empty()) && self.visual_tx.receiver_count() > 0 {
            let aggregated = agg
                .into_iter()
                .map(|((link_id, state, drop_reason), count)| AggregatedPulse {
                    link_id,
                    state,
                    drop_reason,
                    count,
                })
                .collect();
            let batch = PacketBatch {
                v: WIRE_SCHEMA_VERSION,
                session_epoch: self.session_epoch,
                sim_time_ns: self.sim.engine().clock().now().as_nanos(),
                packets: pulses,
                aggregated,
            };
            let _ = self.visual_tx.send(batch);
        }
    }

    fn attach_subscriber(
        &mut self,
        requested_epoch: Option<u64>,
        last_seq: Option<u64>,
    ) -> SubscriptionAttach {
        let control_rx = self.control_tx.subscribe();
        let visual_rx = self.visual_tx.subscribe();
        let telemetry_rx = self.telemetry_tx.subscribe();
        let initial_telemetry = self.current_telemetry();

        let can_replay = match (requested_epoch, last_seq) {
            (Some(epoch), Some(seq)) if epoch == self.session_epoch && seq <= self.seq => {
                match self.replay_ring.front() {
                    Some(oldest) => seq.saturating_add(1) >= oldest.seq,
                    None => seq == self.seq,
                }
            }
            _ => false,
        };

        if can_replay {
            let start = last_seq.unwrap_or(0);
            let replay_messages = self
                .replay_ring
                .iter()
                .filter(|m| m.seq > start)
                .cloned()
                .collect();
            SubscriptionAttach {
                session_id: self.id.clone(),
                session_epoch: self.session_epoch,
                current_seq: self.seq,
                replayed: true,
                replay_messages,
                full_snapshot: None,
                control_rx,
                visual_rx,
                telemetry_rx,
                initial_telemetry,
            }
        } else {
            let full_snapshot = ControlMessage {
                v: WIRE_SCHEMA_VERSION,
                session_epoch: self.session_epoch,
                seq: self.seq,
                event: ControlEvent::FullSnapshot {
                    play_state: self.play_state,
                    speed_milli: self.speed_milli,
                    snapshot: Box::new(self.sim.snapshot()),
                },
            };
            SubscriptionAttach {
                session_id: self.id.clone(),
                session_epoch: self.session_epoch,
                current_seq: self.seq,
                replayed: false,
                replay_messages: Vec::new(),
                full_snapshot: Some(full_snapshot),
                control_rx,
                visual_rx,
                telemetry_rx,
                initial_telemetry,
            }
        }
    }

    fn bump_epoch_with_full_snapshot(&mut self) {
        self.session_epoch = self.session_epoch.saturating_add(1);
        self.seq = 0;
        self.replay_ring.clear();
        let snapshot = self.sim.snapshot();
        self.emit_control(ControlEvent::FullSnapshot {
            play_state: self.play_state,
            speed_milli: self.speed_milli,
            snapshot: Box::new(snapshot),
        });
        self.publish_telemetry();
    }

    fn emit_state_changed(&mut self) {
        self.emit_control(ControlEvent::SessionStateChanged {
            play_state: self.play_state,
            speed_milli: self.speed_milli,
            sim_time_ns: self.sim.engine().clock().now().as_nanos(),
        });
    }

    fn emit_control(&mut self, event: ControlEvent) {
        self.seq = self.seq.saturating_add(1);
        let msg = ControlMessage {
            v: WIRE_SCHEMA_VERSION,
            session_epoch: self.session_epoch,
            seq: self.seq,
            event,
        };
        if self.replay_ring.len() >= self.replay_ring_cap {
            self.replay_ring.pop_front();
        }
        self.replay_ring.push_back(msg.clone());
        let _ = self.control_tx.send(msg);
    }

    fn publish_telemetry(&self) {
        let snap = self.current_telemetry();
        let _ = self.telemetry_tx.send(snap);
    }

    fn current_telemetry(&self) -> TelemetrySnapshot {
        build_telemetry(
            &self.sim,
            self.session_epoch,
            self.play_state,
            self.speed_milli,
        )
    }

    fn summary(&self) -> SessionSummary {
        let topo = self.sim.engine().topology();
        SessionSummary {
            id: self.id.clone(),
            owner_id: self.owner_id.clone(),
            play_state: self.play_state,
            speed_milli: self.speed_milli,
            session_epoch: self.session_epoch,
            seq: self.seq,
            sim_time_ns: self.sim.engine().clock().now().as_nanos(),
            seed: self.initial_seed,
            device_count: topo.devices().count(),
            link_count: topo.links().count(),
        }
    }

    fn detail(&self) -> SessionDetail {
        SessionDetail {
            summary: self.summary(),
            topology: self.sim.engine().topology().clone(),
        }
    }
}

fn build_telemetry(
    sim: &NetworkSim,
    session_epoch: u64,
    play_state: PlayState,
    speed_milli: u32,
) -> TelemetrySnapshot {
    let stats = sim.engine().stats();
    let total_terminal = stats.packets_delivered + stats.packets_dropped + stats.packets_expired;
    let pdr = if total_terminal > 0 {
        Some(stats.packets_delivered as f64 / total_terminal as f64)
    } else {
        None
    };
    let avg_latency_ns = if stats.packets_delivered > 0 {
        u64::try_from(stats.total_latency_ns / stats.packets_delivered as u128).ok()
    } else {
        None
    };
    let link_queue_depths = sim
        .link_queue_depths()
        .into_iter()
        .map(|(lid, (a, b))| (lid.0.to_string(), [a, b]))
        .collect();

    TelemetrySnapshot {
        v: WIRE_SCHEMA_VERSION,
        session_epoch,
        sim_time_ns: sim.engine().clock().now().as_nanos(),
        play_state,
        speed_milli,
        pending_events: sim.engine().pending_events(),
        events_executed: stats.events_executed,
        packets_created: stats.packets_created,
        packets_queued: stats.packets_queued,
        packets_transmitted: stats.packets_transmitted,
        packets_received: stats.packets_received,
        packets_forwarded: stats.packets_forwarded,
        packets_delivered: stats.packets_delivered,
        packets_dropped: stats.packets_dropped,
        packets_expired: stats.packets_expired,
        pdr,
        avg_latency_ns,
        max_tx_queue_depth_seen: stats.max_tx_queue_depth_seen,
        bytes_delivered: stats.bytes_delivered,
        drops_by_reason: stats.drops_by_reason.clone(),
        link_queue_depths,
        arp_requests_sent: sim.arp_requests_sent(),
        dns_queries_sent: sim.dns_queries_sent(),
        tcp_retransmissions: sim.total_tcp_retransmits(),
    }
}

fn seed_u64_from_bytes(bytes: [u8; 32]) -> u64 {
    let mut head = [0u8; 8];
    head.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(head)
}

fn parse_packet_state(raw: &str) -> Result<PacketState, ApiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "created" => Ok(PacketState::Created),
        "queued" => Ok(PacketState::Queued),
        "transmitted" => Ok(PacketState::Transmitted),
        "received" => Ok(PacketState::Received),
        "forwarded" => Ok(PacketState::Forwarded),
        "delivered" => Ok(PacketState::Delivered),
        "dropped" => Ok(PacketState::Dropped),
        "expired" => Ok(PacketState::Expired),
        other => Err(ApiError::BadRequest(format!(
            "unknown packet state filter `{other}`"
        ))),
    }
}
