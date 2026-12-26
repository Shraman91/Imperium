//! Core headless discrete-event simulation engine.

use crate::{
    DispatchedEvent, EngineError, EngineStats, EventKind, EventPriority, LinkDirection,
    LinkRuntime, QueuedFrame, SNAPSHOT_SCHEMA_VERSION, Scheduler, SimClock, SimEventKind,
    SimEventRecord, SimRng, SimSnapshot, TopologyMutation, compute_serialization_ns,
    sample_jitter_ns, should_drop_packet,
};
use imperium_core::{
    DeviceId, DropReason, EventId, LinkId, PacketId, PacketState, SimPacket, SimTime, Topology,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};

/// Summary returned by bounded `run_until` / `run_to_idle` calls.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct RunSummary {
    /// Number of discrete events executed during this call.
    pub events_executed: u64,
    /// True if stopped because the queue became empty.
    pub reached_idle: bool,
    /// Virtual timestamp upon return.
    pub final_time: SimTime,
}

/// Synchronous, headless, deterministic discrete-event network simulation engine.
pub struct SimEngine {
    clock: SimClock,
    scheduler: Scheduler,
    rng: SimRng,
    topology: Topology,
    link_runtimes: BTreeMap<LinkId, LinkRuntime>,
    device_up: BTreeMap<DeviceId, bool>,
    event_log: VecDeque<SimEventRecord>,
    stats: EngineStats,
    next_packet_id: u64,
    next_log_id: u64,
}

impl SimEngine {
    /// Create a new simulation engine from a validated [`Topology`] and explicit PRNG seed.
    pub fn new(topology: Topology, seed: u64) -> Result<Self, EngineError> {
        topology.validate()?;
        let max_queue_depth = topology.limits().max_event_queue_depth;
        let max_log_len = topology.limits().max_event_log_len;

        let mut link_runtimes = BTreeMap::new();
        for link in topology.links() {
            link_runtimes.insert(link.id, LinkRuntime::new(link.clone()));
        }
        let mut device_up = BTreeMap::new();
        for dev in topology.devices() {
            device_up.insert(dev.id, dev.admin_up);
        }

        Ok(Self {
            clock: SimClock::new(),
            scheduler: Scheduler::new(max_queue_depth),
            rng: SimRng::from_u64(seed),
            topology,
            link_runtimes,
            device_up,
            event_log: VecDeque::with_capacity(max_log_len.min(4_096)),
            stats: EngineStats::default(),
            next_packet_id: 0,
            next_log_id: 0,
        })
    }

    /// Access the virtual clock.
    pub const fn clock(&self) -> &SimClock {
        &self.clock
    }

    /// Access the current topology graph.
    pub const fn topology(&self) -> &Topology {
        &self.topology
    }

    /// Access deterministic metrics counters.
    pub const fn stats(&self) -> &EngineStats {
        &self.stats
    }

    /// Access the bounded simulation event log ring.
    pub const fn event_log(&self) -> &VecDeque<SimEventRecord> {
        &self.event_log
    }

    /// Return the earliest scheduled event timestamp, if any.
    pub fn next_event_time(&self) -> Option<SimTime> {
        self.scheduler.peek_next_time()
    }

    /// Number of pending events in the scheduler.
    pub fn pending_events(&self) -> usize {
        self.scheduler.len()
    }

    /// Snapshot per-link directional TX queue depths as `(a_to_b_packets, b_to_a_packets)`.
    pub fn link_queue_depths(&self) -> BTreeMap<LinkId, (usize, usize)> {
        self.link_runtimes
            .iter()
            .map(|(&link_id, rt)| {
                (
                    link_id,
                    (rt.tx_a_to_b.frames.len(), rt.tx_b_to_a.frames.len()),
                )
            })
            .collect()
    }

    /// Advance the virtual clock directly (used by replay drivers when idle between commands).
    pub fn advance_clock_to(&mut self, target: SimTime) -> Result<(), EngineError> {
        self.clock.advance_to(target)
    }

    /// Compute the next deterministic quantized control tick `>= clock.now()`.
    pub fn next_control_tick(&self, quantum_ns: u64) -> Result<SimTime, EngineError> {
        let now = self.clock.now();
        if quantum_ns == 0 {
            return Ok(now);
        }
        let rem = now.as_nanos() % quantum_ns;
        if rem == 0 {
            Ok(now)
        } else {
            now.checked_add_ns(quantum_ns - rem)
                .map_err(|_| EngineError::TimeOverflow)
        }
    }

    /// True if `device_id` exists and is currently administratively up.
    pub fn device_is_up(&self, device_id: DeviceId) -> bool {
        self.device_up.get(&device_id).copied().unwrap_or(false)
    }

    /// True if `link_id` exists and is currently administratively up.
    pub fn link_is_up(&self, link_id: LinkId) -> bool {
        self.link_runtimes
            .get(&link_id)
            .is_some_and(|r| r.config.admin_up)
    }

    /// Draw a deterministic `u64` from the session's portable `ChaCha8Rng`.
    pub fn next_u64(&mut self) -> u64 {
        self.rng.next_u64()
    }

    /// Allocate a monotonic [`PacketId`] and record `PacketState::Created` without enqueueing yet.
    pub fn create_packet(
        &mut self,
        src_device: DeviceId,
        link_id: Option<LinkId>,
    ) -> Result<PacketId, EngineError> {
        let packet_id = PacketId(self.next_packet_id);
        self.next_packet_id = self
            .next_packet_id
            .checked_add(1)
            .ok_or(EngineError::IdExhausted("packet_id"))?;
        self.stats.packets_created += 1;
        self.record_lifecycle(
            packet_id,
            link_id,
            Some(src_device),
            PacketState::Created,
            None,
            None,
        )?;
        Ok(packet_id)
    }

    /// Enqueue an already-created packet onto `link_id` originating from `src_device`.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_created_packet(
        &mut self,
        packet_id: PacketId,
        src_device: DeviceId,
        dst_device: Option<DeviceId>,
        link_id: LinkId,
        size_bytes: u64,
        ttl: u8,
        created_at: SimTime,
        payload: Vec<u8>,
    ) -> Result<(), EngineError> {
        let max_packet_bytes = self.topology.limits().max_packet_bytes;
        if size_bytes == 0 || size_bytes > max_packet_bytes {
            return Err(EngineError::InvalidPacketSize {
                size_bytes,
                max_packet_bytes,
            });
        }
        let packet = SimPacket {
            id: packet_id,
            src_device,
            dst_device,
            size_bytes,
            ttl,
            state: PacketState::Created,
            payload,
        };
        self.enqueue_packet_internal(src_device, link_id, packet, created_at)
    }

    /// Forward an arriving packet onto an egress link, preserving its `PacketId` and `created_at`.
    pub fn forward_packet_on_link(
        &mut self,
        src_device: DeviceId,
        link_id: LinkId,
        mut packet: SimPacket,
        created_at: SimTime,
    ) -> Result<(), EngineError> {
        let max_packet_bytes = self.topology.limits().max_packet_bytes;
        if packet.size_bytes == 0 || packet.size_bytes > max_packet_bytes {
            return Err(EngineError::InvalidPacketSize {
                size_bytes: packet.size_bytes,
                max_packet_bytes,
            });
        }
        packet.state = PacketState::Forwarded;
        self.stats.packets_forwarded += 1;
        self.record_lifecycle(
            packet.id,
            Some(link_id),
            Some(src_device),
            PacketState::Forwarded,
            None,
            None,
        )?;
        self.enqueue_packet_internal(src_device, link_id, packet, created_at)
    }

    /// Record final delivery of a packet at its destination device.
    pub fn record_packet_delivered(
        &mut self,
        packet_id: PacketId,
        link_id: LinkId,
        device_id: DeviceId,
        created_at: SimTime,
        size_bytes: u64,
    ) -> Result<(), EngineError> {
        let latency = self.clock.now().saturating_sub(created_at).as_nanos() as u128;
        self.stats.packets_delivered += 1;
        self.stats.bytes_delivered += size_bytes;
        self.stats.total_latency_ns += latency;
        self.record_lifecycle(
            packet_id,
            Some(link_id),
            Some(device_id),
            PacketState::Delivered,
            None,
            None,
        )
    }

    /// Record an explicit drop or TTL expiration for a packet.
    pub fn record_packet_dropped(
        &mut self,
        packet_id: PacketId,
        link_id: Option<LinkId>,
        device_id: Option<DeviceId>,
        reason: DropReason,
    ) -> Result<(), EngineError> {
        let state = if reason == DropReason::TtlExpired {
            PacketState::Expired
        } else {
            PacketState::Dropped
        };
        self.stats.record_drop(reason);
        self.record_lifecycle(packet_id, link_id, device_id, state, None, Some(reason))
    }

    /// Inject a packet at `clock.now()` onto `link_id` originating from `src_device`.
    pub fn inject_packet(
        &mut self,
        src_device: DeviceId,
        dst_device: Option<DeviceId>,
        link_id: LinkId,
        size_bytes: u64,
        ttl: u8,
        payload: Vec<u8>,
    ) -> Result<PacketId, EngineError> {
        let max_packet_bytes = self.topology.limits().max_packet_bytes;
        if size_bytes == 0 || size_bytes > max_packet_bytes {
            return Err(EngineError::InvalidPacketSize {
                size_bytes,
                max_packet_bytes,
            });
        }
        let runtime = self
            .link_runtimes
            .get(&link_id)
            .ok_or(imperium_core::CoreError::UnknownLink(link_id))?;
        let _ = runtime.direction_from(src_device)?;

        let packet_id = self.create_packet(src_device, Some(link_id))?;
        let now = self.clock.now();
        let packet = SimPacket {
            id: packet_id,
            src_device,
            dst_device,
            size_bytes,
            ttl,
            state: PacketState::Created,
            payload,
        };
        self.enqueue_packet_internal(src_device, link_id, packet, now)?;
        Ok(packet_id)
    }

    fn enqueue_packet_internal(
        &mut self,
        src_device: DeviceId,
        link_id: LinkId,
        mut packet: SimPacket,
        created_at: SimTime,
    ) -> Result<(), EngineError> {
        let (dir, link_up, max_pkts, max_bytes) = {
            let runtime = self
                .link_runtimes
                .get(&link_id)
                .ok_or(imperium_core::CoreError::UnknownLink(link_id))?;
            let (dir, _) = runtime.direction_from(src_device)?;
            (
                dir,
                runtime.config.admin_up,
                runtime.config.queue_capacity_packets,
                runtime.config.queue_capacity_bytes,
            )
        };
        let src_up = self.device_is_up(src_device);
        let now = self.clock.now();
        let packet_id = packet.id;
        let size_bytes = packet.size_bytes;

        if packet.ttl == 0 {
            return self.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(src_device),
                DropReason::TtlExpired,
            );
        }

        if !link_up || !src_up {
            return self.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(src_device),
                DropReason::LinkDown,
            );
        }

        let need_kick = {
            let runtime = self
                .link_runtimes
                .get_mut(&link_id)
                .ok_or(imperium_core::CoreError::UnknownLink(link_id))?;
            let queue = runtime.queue_mut(dir);
            if !queue.can_accept(size_bytes, max_pkts, max_bytes) {
                self.stats.record_drop(DropReason::QueueFull);
                self.record_lifecycle(
                    packet_id,
                    Some(link_id),
                    Some(src_device),
                    PacketState::Dropped,
                    None,
                    Some(DropReason::QueueFull),
                )?;
                return Ok(());
            }
            packet.state = PacketState::Queued;
            queue.queued_bytes += size_bytes;
            queue.frames.push_back(QueuedFrame { created_at, packet });
            if queue.frames.len() > self.stats.max_tx_queue_depth_seen {
                self.stats.max_tx_queue_depth_seen = queue.frames.len();
            }
            let kick = !queue.tx_active;
            if kick {
                queue.tx_active = true;
            }
            kick
        };

        self.stats.packets_queued += 1;
        self.record_lifecycle(
            packet_id,
            Some(link_id),
            Some(src_device),
            PacketState::Queued,
            None,
            None,
        )?;

        if need_kick
            && let Err(EngineError::EventQueueFull { .. }) = self.scheduler.schedule(
                now,
                EventPriority::PacketTx,
                EventKind::PacketTx {
                    link_id,
                    direction: dir,
                },
            )
        {
            if let Some(runtime) = self.link_runtimes.get_mut(&link_id) {
                let queue = runtime.queue_mut(dir);
                if let Some(removed) = queue.frames.pop_back() {
                    queue.queued_bytes =
                        queue.queued_bytes.saturating_sub(removed.packet.size_bytes);
                }
                queue.tx_active = false;
            }
            self.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(src_device),
                DropReason::QueueLimit,
            )?;
        }

        Ok(())
    }

    /// Schedule a deterministic topology or fault mutation at virtual time `at`.
    pub fn schedule_mutation(
        &mut self,
        at: SimTime,
        mutation: TopologyMutation,
    ) -> Result<EventId, EngineError> {
        if at < self.clock.now() {
            return Err(EngineError::ClockRegression {
                current: self.clock.now().as_nanos(),
                target: at.as_nanos(),
            });
        }
        self.scheduler.schedule(
            at,
            EventPriority::TopologyMutation,
            EventKind::TopologyMutation(mutation),
        )
    }

    /// Schedule a device control timer event at virtual time `at`.
    pub fn schedule_control_timer(
        &mut self,
        at: SimTime,
        device_id: DeviceId,
        tag: String,
    ) -> Result<EventId, EngineError> {
        if at < self.clock.now() {
            return Err(EngineError::ClockRegression {
                current: self.clock.now().as_nanos(),
                target: at.as_nanos(),
            });
        }
        self.scheduler.schedule(
            at,
            EventPriority::ControlTimer,
            EventKind::ControlTimer { device_id, tag },
        )
    }

    /// Execute the single next scheduled discrete event and return any higher-layer dispatch.
    ///
    /// Returns `Ok(None)` when the priority queue is empty.
    pub fn step_event(&mut self) -> Result<Option<DispatchedEvent>, EngineError> {
        let Some(event) = self.scheduler.pop_next() else {
            return Ok(None);
        };
        self.clock.advance_to(event.key.time)?;
        self.stats.events_executed += 1;

        match event.kind {
            EventKind::TopologyMutation(mutation) => {
                let dispatched = self.apply_mutation(mutation)?;
                Ok(Some(dispatched))
            }
            EventKind::ControlTimer { device_id, tag } => {
                self.push_log(SimEventKind::ControlTimerFired {
                    device_id,
                    tag: tag.clone(),
                })?;
                Ok(Some(DispatchedEvent::ControlTimerFired { device_id, tag }))
            }
            EventKind::PacketTx { link_id, direction } => {
                self.handle_packet_tx(link_id, direction)?;
                Ok(Some(DispatchedEvent::Internal))
            }
            EventKind::PacketArrival {
                link_id,
                direction,
                to_device,
                created_at,
                packet,
            } => {
                let arrived =
                    self.receive_packet_arrival(link_id, direction, to_device, created_at, packet)?;
                Ok(Some(arrived))
            }
            EventKind::TelemetrySample => Ok(Some(DispatchedEvent::Internal)),
        }
    }

    /// Execute the single next scheduled discrete event, delivering arrivals directly.
    ///
    /// Returns `Ok(false)` when the priority queue is empty.
    pub fn step(&mut self) -> Result<bool, EngineError> {
        let Some(dispatched) = self.step_event()? else {
            return Ok(false);
        };
        if let DispatchedEvent::PacketArrived {
            link_id,
            to_device,
            created_at,
            packet,
            ..
        } = dispatched
        {
            self.record_packet_delivered(
                packet.id,
                link_id,
                to_device,
                created_at,
                packet.size_bytes,
            )?;
        }
        Ok(true)
    }

    /// Run until the event queue is empty or `max_events` events have executed.
    pub fn run_to_idle(&mut self, max_events: u64) -> Result<RunSummary, EngineError> {
        let mut executed = 0u64;
        while executed < max_events {
            if !self.step()? {
                return Ok(RunSummary {
                    events_executed: executed,
                    reached_idle: true,
                    final_time: self.clock.now(),
                });
            }
            executed += 1;
        }
        Ok(RunSummary {
            events_executed: executed,
            reached_idle: self.scheduler.is_empty(),
            final_time: self.clock.now(),
        })
    }

    /// Run events with timestamps `<= max_time`, bounded by `max_events`.
    pub fn run_until(
        &mut self,
        max_time: SimTime,
        max_events: u64,
    ) -> Result<RunSummary, EngineError> {
        let mut executed = 0u64;
        while executed < max_events {
            let Some(next_time) = self.scheduler.peek_next_time() else {
                return Ok(RunSummary {
                    events_executed: executed,
                    reached_idle: true,
                    final_time: self.clock.now(),
                });
            };
            if next_time > max_time {
                break;
            }
            if !self.step()? {
                return Ok(RunSummary {
                    events_executed: executed,
                    reached_idle: true,
                    final_time: self.clock.now(),
                });
            }
            executed += 1;
        }
        Ok(RunSummary {
            events_executed: executed,
            reached_idle: self.scheduler.is_empty(),
            final_time: self.clock.now(),
        })
    }

    /// Capture a complete serializable snapshot of engine state.
    pub fn snapshot(&self) -> SimSnapshot {
        SimSnapshot {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            clock: self.clock.clone(),
            rng_state: self.rng.snapshot(),
            scheduled_events: self.scheduler.sorted_events(),
            next_event_id: self.scheduler.next_event_id(),
            next_packet_id: self.next_packet_id,
            next_log_id: self.next_log_id,
            topology: self.topology.clone(),
            link_runtimes: self.link_runtimes.clone(),
            device_up: self.device_up.clone(),
            event_log: self.event_log.clone(),
            stats: self.stats.clone(),
        }
    }

    /// Restore an engine from a previously captured [`SimSnapshot`].
    pub fn restore(snapshot: SimSnapshot) -> Result<Self, EngineError> {
        if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
            return Err(EngineError::UnsupportedSchemaVersion(
                snapshot.schema_version,
            ));
        }
        snapshot.topology.validate()?;
        for (&link_id, runtime) in &snapshot.link_runtimes {
            if !snapshot
                .topology
                .link(link_id)
                .is_some_and(|l| l == &runtime.config)
            {
                return Err(EngineError::InvalidSnapshot(format!(
                    "link runtime {link_id} does not match topology"
                )));
            }
        }
        let max_queue_depth = snapshot.topology.limits().max_event_queue_depth;
        let scheduler = Scheduler::from_snapshot(
            max_queue_depth,
            snapshot.next_event_id,
            snapshot.scheduled_events,
        )?;
        Ok(Self {
            clock: snapshot.clock,
            scheduler,
            rng: SimRng::restore(snapshot.rng_state),
            topology: snapshot.topology,
            link_runtimes: snapshot.link_runtimes,
            device_up: snapshot.device_up,
            event_log: snapshot.event_log,
            stats: snapshot.stats,
            next_packet_id: snapshot.next_packet_id,
            next_log_id: snapshot.next_log_id,
        })
    }

    /// Compute a canonical SHA-256 hex digest over the full engine snapshot state.
    pub fn state_hash(&self) -> Result<String, EngineError> {
        let bytes = serde_json::to_vec(&self.snapshot())
            .map_err(|e| EngineError::Serialization(e.to_string()))?;
        let digest = Sha256::digest(bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        Ok(hex)
    }

    fn apply_mutation(
        &mut self,
        mutation: TopologyMutation,
    ) -> Result<DispatchedEvent, EngineError> {
        let res: Result<(), EngineError> = (|| match &mutation {
            TopologyMutation::SetLinkAdminUp { link_id, admin_up } => {
                self.topology.set_link_admin_up(*link_id, *admin_up)?;
                if let Some(runtime) = self.link_runtimes.get_mut(link_id) {
                    runtime.config.admin_up = *admin_up;
                }
                if !admin_up {
                    self.drain_link(*link_id, DropReason::LinkDown)?;
                }
                Ok(())
            }
            TopologyMutation::SetDeviceAdminUp {
                device_id,
                admin_up,
            } => {
                self.topology.set_device_admin_up(*device_id, *admin_up)?;
                self.device_up.insert(*device_id, *admin_up);
                if !admin_up {
                    let attached = self.topology.neighbors_of(*device_id);
                    for n in attached {
                        self.drain_link_from(*device_id, n.link_id, DropReason::LinkDown)?;
                    }
                }
                Ok(())
            }
            TopologyMutation::UpdateLinkConfig { config } => {
                self.topology.update_link_config(config.clone())?;
                if let Some(runtime) = self.link_runtimes.get_mut(&config.id) {
                    runtime.config = config.clone();
                }
                if !config.admin_up {
                    self.drain_link(config.id, DropReason::LinkDown)?;
                }
                Ok(())
            }
            TopologyMutation::AddDevice { device } => {
                let id = device.id;
                let up = device.admin_up;
                self.topology.add_device(device.clone())?;
                self.device_up.insert(id, up);
                Ok(())
            }
            TopologyMutation::RemoveDevice { device_id } => {
                let attached = self.topology.neighbors_of(*device_id);
                for n in &attached {
                    self.drain_link(n.link_id, DropReason::LinkDown)?;
                }
                let removed = self.topology.remove_device(*device_id)?;
                for link_id in removed {
                    self.link_runtimes.remove(&link_id);
                }
                self.device_up.remove(device_id);
                Ok(())
            }
            TopologyMutation::AddLink { link } => {
                self.topology.add_link(link.clone())?;
                self.link_runtimes
                    .insert(link.id, LinkRuntime::new(link.clone()));
                Ok(())
            }
            TopologyMutation::RemoveLink { link_id } => {
                self.drain_link(*link_id, DropReason::LinkDown)?;
                let _ = self.topology.remove_link(*link_id)?;
                self.link_runtimes.remove(link_id);
                Ok(())
            }
        })();

        match res {
            Ok(()) => {
                self.push_log(SimEventKind::MutationApplied {
                    mutation: mutation.clone(),
                })?;
                Ok(DispatchedEvent::MutationApplied(mutation))
            }
            Err(err) => {
                let reason = err.to_string();
                self.push_log(SimEventKind::MutationRejected {
                    mutation: mutation.clone(),
                    reason: reason.clone(),
                })?;
                Ok(DispatchedEvent::MutationRejected { mutation, reason })
            }
        }
    }

    fn drain_link(&mut self, link_id: LinkId, reason: DropReason) -> Result<(), EngineError> {
        let (a_frames, b_frames, src_a, src_b) = {
            let Some(runtime) = self.link_runtimes.get_mut(&link_id) else {
                return Ok(());
            };
            let src_a = runtime.config.a.device_id;
            let src_b = runtime.config.b.device_id;
            (
                runtime.tx_a_to_b.drain_all(),
                runtime.tx_b_to_a.drain_all(),
                src_a,
                src_b,
            )
        };
        for frame in a_frames {
            self.stats.record_drop(reason);
            self.record_lifecycle(
                frame.packet.id,
                Some(link_id),
                Some(src_a),
                PacketState::Dropped,
                None,
                Some(reason),
            )?;
        }
        for frame in b_frames {
            self.stats.record_drop(reason);
            self.record_lifecycle(
                frame.packet.id,
                Some(link_id),
                Some(src_b),
                PacketState::Dropped,
                None,
                Some(reason),
            )?;
        }
        Ok(())
    }

    fn drain_link_from(
        &mut self,
        device_id: DeviceId,
        link_id: LinkId,
        reason: DropReason,
    ) -> Result<(), EngineError> {
        let frames = {
            let Some(runtime) = self.link_runtimes.get_mut(&link_id) else {
                return Ok(());
            };
            let Ok((dir, _)) = runtime.direction_from(device_id) else {
                return Ok(());
            };
            runtime.queue_mut(dir).drain_all()
        };
        for frame in frames {
            self.stats.record_drop(reason);
            self.record_lifecycle(
                frame.packet.id,
                Some(link_id),
                Some(device_id),
                PacketState::Dropped,
                None,
                Some(reason),
            )?;
        }
        Ok(())
    }

    fn handle_packet_tx(
        &mut self,
        link_id: LinkId,
        direction: LinkDirection,
    ) -> Result<(), EngineError> {
        let (frame, src_device, to_device, config, has_more) = {
            let Some(runtime) = self.link_runtimes.get_mut(&link_id) else {
                return Ok(());
            };
            let (src_device, to_device) = runtime.endpoints(direction);
            let config = runtime.config.clone();
            let queue = runtime.queue_mut(direction);
            let Some(frame) = queue.frames.pop_front() else {
                queue.tx_active = false;
                return Ok(());
            };
            queue.queued_bytes = queue.queued_bytes.saturating_sub(frame.packet.size_bytes);
            let has_more = !queue.frames.is_empty();
            if !has_more {
                queue.tx_active = false;
            }
            (frame, src_device, to_device, config, has_more)
        };

        let src_up = self.device_up.get(&src_device).copied().unwrap_or(false);
        if !config.admin_up || !src_up {
            self.stats.record_drop(DropReason::LinkDown);
            self.record_lifecycle(
                frame.packet.id,
                Some(link_id),
                Some(src_device),
                PacketState::Dropped,
                None,
                Some(DropReason::LinkDown),
            )?;
            if let Some(runtime) = self.link_runtimes.get_mut(&link_id) {
                runtime.queue_mut(direction).tx_active = false;
            }
            return Ok(());
        }

        let now = self.clock.now();
        let ser_ns = compute_serialization_ns(frame.packet.size_bytes, config.bandwidth_bps)?;
        let tx_end = now
            .checked_add_ns(ser_ns)
            .map_err(|_| EngineError::TimeOverflow)?;

        if has_more
            && let Err(EngineError::EventQueueFull { .. }) = self.scheduler.schedule(
                tx_end,
                EventPriority::PacketTx,
                EventKind::PacketTx { link_id, direction },
            )
        {
            self.drain_link_from(src_device, link_id, DropReason::QueueLimit)?;
        }

        if should_drop_packet(&mut self.rng, config.loss_ppm)? {
            self.stats.record_drop(DropReason::RandomLoss);
            self.record_lifecycle(
                frame.packet.id,
                Some(link_id),
                Some(src_device),
                PacketState::Dropped,
                None,
                Some(DropReason::RandomLoss),
            )?;
            return Ok(());
        }

        let jitter_ns = sample_jitter_ns(&mut self.rng, config.max_jitter_ns);
        let arrival_time = tx_end
            .checked_add_ns(config.propagation_delay_ns)
            .map_err(|_| EngineError::TimeOverflow)?
            .checked_add_ns(jitter_ns)
            .map_err(|_| EngineError::TimeOverflow)?;

        let mut packet = frame.packet;
        packet.state = PacketState::Transmitted;
        let packet_id = packet.id;

        match self.scheduler.schedule(
            arrival_time,
            EventPriority::PacketArrival,
            EventKind::PacketArrival {
                link_id,
                direction,
                to_device,
                created_at: frame.created_at,
                packet,
            },
        ) {
            Ok(_) => {
                self.stats.packets_transmitted += 1;
                self.record_lifecycle(
                    packet_id,
                    Some(link_id),
                    Some(src_device),
                    PacketState::Transmitted,
                    Some(arrival_time),
                    None,
                )?;
            }
            Err(EngineError::EventQueueFull { .. }) => {
                self.stats.record_drop(DropReason::QueueLimit);
                self.record_lifecycle(
                    packet_id,
                    Some(link_id),
                    Some(src_device),
                    PacketState::Dropped,
                    None,
                    Some(DropReason::QueueLimit),
                )?;
            }
            Err(err) => return Err(err),
        }
        Ok(())
    }

    fn receive_packet_arrival(
        &mut self,
        link_id: LinkId,
        direction: LinkDirection,
        to_device: DeviceId,
        created_at: SimTime,
        packet: SimPacket,
    ) -> Result<DispatchedEvent, EngineError> {
        let link_up = self.link_is_up(link_id);
        let dst_up = self.device_is_up(to_device);
        if !link_up || !dst_up {
            self.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(to_device),
                DropReason::LinkDown,
            )?;
            return Ok(DispatchedEvent::Internal);
        }

        self.stats.packets_received += 1;
        self.record_lifecycle(
            packet.id,
            Some(link_id),
            Some(to_device),
            PacketState::Received,
            None,
            None,
        )?;
        Ok(DispatchedEvent::PacketArrived {
            link_id,
            direction,
            to_device,
            created_at,
            packet,
        })
    }

    fn record_lifecycle(
        &mut self,
        packet_id: PacketId,
        link_id: Option<LinkId>,
        device_id: Option<DeviceId>,
        state: PacketState,
        arrival_time: Option<SimTime>,
        drop_reason: Option<DropReason>,
    ) -> Result<(), EngineError> {
        self.push_log(SimEventKind::PacketLifecycle {
            packet_id,
            link_id,
            device_id,
            state,
            arrival_time,
            drop_reason,
        })
    }

    fn push_log(&mut self, kind: SimEventKind) -> Result<(), EngineError> {
        let max_len = self.topology.limits().max_event_log_len;
        if max_len == 0 {
            return Ok(());
        }
        let id = EventId(self.next_log_id);
        self.next_log_id = self
            .next_log_id
            .checked_add(1)
            .ok_or(EngineError::IdExhausted("log_id"))?;
        if self.event_log.len() >= max_len {
            self.event_log.pop_front();
            self.stats.dropped_log_records += 1;
        }
        self.event_log.push_back(SimEventRecord {
            id,
            time: self.clock.now(),
            kind,
        });
        Ok(())
    }
}
