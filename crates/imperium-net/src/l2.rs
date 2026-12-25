//! Layer 2 simulation runtime integrating Ethernet II, hubs, switches, and dynamic ARP
//! on top of the headless [`SimEngine`].
//!
//! # Educational Simplifications (Phase 2 Boundary)
//! - Non-local IPv4 destinations return [`NetError::NonLocalDestination`]; IPv4 forwarding,
//!   CIDR routing tables, and default gateways are implemented in Phase 3.
//! - Device `processing_delay_ns` is retained in topology config and not yet injected as an
//!   extra internal switching timer in Phase 2.

use crate::NetError;
use crate::devices::hub;
use crate::devices::switch::{MacTableEntry, SwitchAction, SwitchConfig, SwitchState};
use crate::protocols::arp::{
    ArpConfig, ArpEnqueueOutcome, ArpOperation, ArpPacket, ArpRetryOutcome, ArpTable, HeldFrame,
};
use crate::protocols::ethernet::{EtherType, EthernetFrame, EthernetHeader};
use imperium_core::{
    DeviceId, DeviceKind, DropReason, InterfaceId, LinkId, MacAddr, PacketId, SimPacket, SimTime,
    Topology,
};
use imperium_engine::{DispatchedEvent, RunSummary, SimEngine, SimSnapshot, TopologyMutation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

/// Current L2 snapshot schema version.
pub const L2_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Frame delivered to an endpoint device's local interface.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeliveredL2Frame {
    /// Virtual timestamp when delivered.
    pub delivered_at: SimTime,
    /// Tracking packet identifier.
    pub packet_id: PacketId,
    /// Receiving device.
    pub device_id: DeviceId,
    /// Receiving interface.
    pub interface_id: InterfaceId,
    /// Frame source MAC.
    pub src_mac: MacAddr,
    /// Frame destination MAC.
    pub dst_mac: MacAddr,
    /// Encapsulated EtherType.
    pub ethertype: EtherType,
    /// Encapsulated payload bytes.
    pub payload: Vec<u8>,
}

/// Outcome returned when sending an L2 payload addressed to a local-subnet IPv4 neighbor.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum L2SendOutcome {
    /// ARP cache hit; Ethernet frame queued onto link immediately.
    Transmitted {
        /// Tracking packet ID.
        packet_id: PacketId,
        /// Resolved destination MAC.
        dst_mac: MacAddr,
    },
    /// ARP cache miss; frame buffered in bounded hold queue pending resolution.
    QueuedForArp {
        /// Tracking packet ID.
        packet_id: PacketId,
        /// True if a new ARP Request was broadcast by this call.
        started_resolution: bool,
    },
    /// ARP hold queue was full; frame dropped explicitly with `DropReason::QueueFull`.
    DroppedHoldQueueFull {
        /// Tracking packet ID.
        packet_id: PacketId,
    },
}

/// Complete serializable snapshot of [`L2Network`] state.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct L2Snapshot {
    /// Snapshot schema version.
    pub schema_version: u32,
    /// Underlying DES engine snapshot.
    pub engine: SimSnapshot,
    /// Default config used for newly added switches.
    pub switch_config: SwitchConfig,
    /// Default config used for newly added interfaces.
    pub arp_config: ArpConfig,
    /// Per-switch forwarding tables.
    pub switches: BTreeMap<DeviceId, SwitchState>,
    /// Per-interface ARP caches and hold queues (nested maps for JSON string keys).
    pub arp_tables: BTreeMap<DeviceId, BTreeMap<InterfaceId, ArpTable>>,
    /// Bounded buffer of delivered endpoint frames.
    pub delivered_frames: VecDeque<DeliveredL2Frame>,
    /// Count of ARP Request frames transmitted across the session.
    pub arp_requests_sent: u64,
    /// Count of ARP Reply frames transmitted across the session.
    pub arp_replies_sent: u64,
}

/// Deterministic Layer 2 network runtime driven strictly by `SimEngine`.
pub struct L2Network {
    engine: SimEngine,
    switch_config: SwitchConfig,
    arp_config: ArpConfig,
    switches: BTreeMap<DeviceId, SwitchState>,
    arp_tables: BTreeMap<(DeviceId, InterfaceId), ArpTable>,
    delivered_frames: VecDeque<DeliveredL2Frame>,
    arp_requests_sent: u64,
    arp_replies_sent: u64,
}

impl L2Network {
    /// Initialize an L2 simulation runtime from a validated [`Topology`].
    pub fn new(
        topology: Topology,
        seed: u64,
        switch_config: SwitchConfig,
        arp_config: ArpConfig,
    ) -> Result<Self, NetError> {
        let mut switches = BTreeMap::new();
        let mut arp_tables = BTreeMap::new();
        for dev in topology.devices() {
            if dev.kind == DeviceKind::Switch {
                switches.insert(dev.id, SwitchState::new(switch_config.clone()));
            }
            for &iface_id in dev.interfaces.keys() {
                arp_tables.insert((dev.id, iface_id), ArpTable::new(arp_config.clone()));
            }
        }
        let engine = SimEngine::new(topology, seed)?;
        Ok(Self {
            engine,
            switch_config,
            arp_config,
            switches,
            arp_tables,
            delivered_frames: VecDeque::new(),
            arp_requests_sent: 0,
            arp_replies_sent: 0,
        })
    }

    /// Borrow the underlying DES engine.
    pub const fn engine(&self) -> &SimEngine {
        &self.engine
    }

    /// Mutably borrow the underlying DES engine (e.g., to schedule control timers).
    pub const fn engine_mut(&mut self) -> &mut SimEngine {
        &mut self.engine
    }

    /// Return the MAC forwarding table for a switch device, if present.
    pub fn switch_mac_table(
        &self,
        device_id: DeviceId,
    ) -> Option<&BTreeMap<MacAddr, MacTableEntry>> {
        self.switches.get(&device_id).map(SwitchState::mac_table)
    }

    /// Return the ARP table for `(device_id, interface_id)`, if present.
    pub fn arp_table(&self, device_id: DeviceId, interface_id: InterfaceId) -> Option<&ArpTable> {
        self.arp_tables.get(&(device_id, interface_id))
    }

    /// Return all retained delivered endpoint frames (FIFO, bounded by `max_event_log_len`).
    pub fn delivered_frames(&self) -> &VecDeque<DeliveredL2Frame> {
        &self.delivered_frames
    }

    /// Total ARP Request frames transmitted.
    pub const fn arp_requests_sent(&self) -> u64 {
        self.arp_requests_sent
    }

    /// Total ARP Reply frames transmitted.
    pub const fn arp_replies_sent(&self) -> u64 {
        self.arp_replies_sent
    }

    /// Schedule a deterministic topology or fault mutation on the engine queue.
    pub fn schedule_mutation(
        &mut self,
        at: SimTime,
        mutation: TopologyMutation,
    ) -> Result<(), NetError> {
        let _ = self.engine.schedule_mutation(at, mutation)?;
        Ok(())
    }

    /// Transmit a raw Ethernet II frame from `(src_device, src_iface)`.
    pub fn send_raw_ethernet(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        dst_mac: MacAddr,
        ethertype: EtherType,
        payload: Vec<u8>,
    ) -> Result<PacketId, NetError> {
        let src_mac = self.iface_mac(src_device, src_iface)?;
        let link_id = self.iface_link(src_device, src_iface)?;
        let frame = EthernetFrame {
            header: EthernetHeader {
                dst_mac,
                src_mac,
                ethertype,
            },
            payload,
        };
        let wire = frame.encode()?;
        let wire_len = wire.len() as u64;
        let pkt_id = self
            .engine
            .inject_packet(src_device, None, link_id, wire_len, 64, wire)?;
        Ok(pkt_id)
    }

    /// Send an Ethernet payload to an IPv4 neighbor on the same subnet using dynamic ARP.
    pub fn send_l2_payload_to_ip(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        dst_ip: Ipv4Addr,
        ethertype: EtherType,
        payload: Vec<u8>,
    ) -> Result<L2SendOutcome, NetError> {
        let (src_mac, src_cidr) = self.iface_mac_and_ipv4(src_device, src_iface)?;
        if !src_cidr.contains(dst_ip) {
            return Err(NetError::NonLocalDestination {
                device: src_device,
                interface: src_iface,
                dst_ip,
            });
        }
        let link_id = self.iface_link(src_device, src_iface)?;
        let now = self.engine.clock().now();

        // Validate MTU up front before allocating tracking IDs or mutating hold queue.
        let frame_check = EthernetFrame {
            header: EthernetHeader {
                dst_mac: MacAddr::BROADCAST,
                src_mac,
                ethertype,
            },
            payload,
        };
        let _ = frame_check.encode()?;
        let payload = frame_check.payload;

        let cached_mac = self
            .arp_tables
            .get_mut(&(src_device, src_iface))
            .and_then(|t| t.lookup(dst_ip, now));

        if let Some(dst_mac) = cached_mac {
            let pkt_id =
                self.send_raw_ethernet(src_device, src_iface, dst_mac, ethertype, payload)?;
            return Ok(L2SendOutcome::Transmitted {
                packet_id: pkt_id,
                dst_mac,
            });
        }

        let packet_id = self.engine.create_packet(src_device, Some(link_id))?;
        let held = HeldFrame {
            packet_id,
            ethertype,
            payload,
            created_at: now,
        };
        let outcome = self
            .arp_tables
            .entry((src_device, src_iface))
            .or_insert_with(|| ArpTable::new(self.arp_config.clone()))
            .enqueue_pending(dst_ip, held);

        match outcome {
            ArpEnqueueOutcome::StartResolution { generation } => {
                self.emit_arp_request(src_device, src_iface, src_mac, src_cidr.addr(), dst_ip)?;
                self.schedule_arp_retry(src_device, src_iface, dst_ip, generation, now)?;
                Ok(L2SendOutcome::QueuedForArp {
                    packet_id,
                    started_resolution: true,
                })
            }
            ArpEnqueueOutcome::JoinedPending => Ok(L2SendOutcome::QueuedForArp {
                packet_id,
                started_resolution: false,
            }),
            ArpEnqueueOutcome::HoldQueueFull => {
                self.engine.record_packet_dropped(
                    packet_id,
                    Some(link_id),
                    Some(src_device),
                    DropReason::QueueFull,
                )?;
                Ok(L2SendOutcome::DroppedHoldQueueFull { packet_id })
            }
        }
    }

    /// Execute the single next discrete event through L2 device and ARP handlers.
    pub fn step(&mut self) -> Result<bool, NetError> {
        let Some(dispatched) = self.engine.step_event()? else {
            return Ok(false);
        };
        match dispatched {
            DispatchedEvent::Internal => {}
            DispatchedEvent::PacketArrived {
                link_id,
                direction: _,
                to_device,
                created_at,
                packet,
            } => {
                self.on_packet_arrived(link_id, to_device, created_at, packet)?;
            }
            DispatchedEvent::ControlTimerFired { device_id, tag } => {
                self.on_control_timer(device_id, &tag)?;
            }
            DispatchedEvent::MutationApplied(mutation) => {
                self.sync_mutation_state(&mutation);
            }
            DispatchedEvent::MutationRejected { .. } => {}
        }
        Ok(true)
    }

    /// Run until idle or `max_events` events have executed.
    pub fn run_to_idle(&mut self, max_events: u64) -> Result<RunSummary, NetError> {
        let mut executed = 0u64;
        while executed < max_events {
            if !self.step()? {
                return Ok(RunSummary {
                    events_executed: executed,
                    reached_idle: true,
                    final_time: self.engine.clock().now(),
                });
            }
            executed += 1;
        }
        Ok(RunSummary {
            events_executed: executed,
            reached_idle: self.engine.pending_events() == 0,
            final_time: self.engine.clock().now(),
        })
    }

    /// Capture a complete serializable snapshot of engine + L2 state.
    pub fn snapshot(&self) -> L2Snapshot {
        let mut arp_tables: BTreeMap<DeviceId, BTreeMap<InterfaceId, ArpTable>> = BTreeMap::new();
        for (&(dev_id, iface_id), table) in &self.arp_tables {
            arp_tables
                .entry(dev_id)
                .or_default()
                .insert(iface_id, table.clone());
        }
        L2Snapshot {
            schema_version: L2_SNAPSHOT_SCHEMA_VERSION,
            engine: self.engine.snapshot(),
            switch_config: self.switch_config.clone(),
            arp_config: self.arp_config.clone(),
            switches: self.switches.clone(),
            arp_tables,
            delivered_frames: self.delivered_frames.clone(),
            arp_requests_sent: self.arp_requests_sent,
            arp_replies_sent: self.arp_replies_sent,
        }
    }

    /// Restore an [`L2Network`] from a previously saved [`L2Snapshot`].
    pub fn restore(snapshot: L2Snapshot) -> Result<Self, NetError> {
        if snapshot.schema_version != L2_SNAPSHOT_SCHEMA_VERSION {
            return Err(NetError::UnsupportedSchemaVersion(snapshot.schema_version));
        }
        let engine = SimEngine::restore(snapshot.engine)?;
        let mut arp_tables = BTreeMap::new();
        for (dev_id, ifaces) in snapshot.arp_tables {
            for (iface_id, table) in ifaces {
                arp_tables.insert((dev_id, iface_id), table);
            }
        }
        Ok(Self {
            engine,
            switch_config: snapshot.switch_config,
            arp_config: snapshot.arp_config,
            switches: snapshot.switches,
            arp_tables,
            delivered_frames: snapshot.delivered_frames,
            arp_requests_sent: snapshot.arp_requests_sent,
            arp_replies_sent: snapshot.arp_replies_sent,
        })
    }

    /// Compute canonical SHA-256 hex digest covering both engine and L2 state.
    pub fn state_hash(&self) -> Result<String, NetError> {
        let bytes = serde_json::to_vec(&self.snapshot())
            .map_err(|e| NetError::Serialization(e.to_string()))?;
        let digest = Sha256::digest(bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        Ok(hex)
    }

    fn on_packet_arrived(
        &mut self,
        link_id: LinkId,
        to_device: DeviceId,
        created_at: SimTime,
        packet: SimPacket,
    ) -> Result<(), NetError> {
        let ingress_iface = self.ingress_interface(link_id, to_device)?;
        let Some(device) = self.engine.topology().device(to_device) else {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(to_device),
                DropReason::LinkDown,
            )?;
            return Ok(());
        };
        let kind = device.kind;
        let iface_admin_up = device
            .interfaces
            .get(&ingress_iface)
            .is_some_and(|i| i.admin_up);
        if !iface_admin_up {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(to_device),
                DropReason::LinkDown,
            )?;
            return Ok(());
        }

        let frame = match EthernetFrame::decode(&packet.payload) {
            Ok(f) => f,
            Err(_) => {
                self.engine.record_packet_dropped(
                    packet.id,
                    Some(link_id),
                    Some(to_device),
                    DropReason::InvalidFrame,
                )?;
                return Ok(());
            }
        };

        match kind {
            DeviceKind::Hub => {
                let up_ports = self.up_linked_ports(to_device);
                let egress = hub::flood_ports(ingress_iface, &up_ports);
                self.forward_to_ports(to_device, packet, created_at, &egress)?;
            }
            DeviceKind::Switch => {
                let up_ports = self.up_linked_ports(to_device);
                let now = self.engine.clock().now();
                let action = self
                    .switches
                    .entry(to_device)
                    .or_insert_with(|| SwitchState::new(self.switch_config.clone()))
                    .process_frame(
                        ingress_iface,
                        frame.header.src_mac,
                        frame.header.dst_mac,
                        &up_ports,
                        now,
                    );
                match action {
                    SwitchAction::ForwardUnicast { egress_interface } => {
                        self.forward_to_ports(to_device, packet, created_at, &[egress_interface])?;
                    }
                    SwitchAction::Flood { egress_interfaces } => {
                        self.forward_to_ports(to_device, packet, created_at, &egress_interfaces)?;
                    }
                    SwitchAction::FilterSamePort => {}
                }
            }
            _ => {
                self.handle_endpoint_frame(
                    link_id,
                    to_device,
                    ingress_iface,
                    created_at,
                    packet,
                    frame,
                )?;
            }
        }
        Ok(())
    }

    fn handle_endpoint_frame(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        iface_id: InterfaceId,
        created_at: SimTime,
        packet: SimPacket,
        frame: EthernetFrame,
    ) -> Result<(), NetError> {
        let Some(iface) = self
            .engine
            .topology()
            .device(device_id)
            .and_then(|d| d.interfaces.get(&iface_id))
        else {
            return Ok(());
        };
        let local_mac = iface.mac;
        let local_cidr = iface.ipv4;

        let dst_mac = frame.header.dst_mac;
        if dst_mac != local_mac && !dst_mac.is_broadcast() {
            // Unicast frame intended for another host (e.g., flooded by hub or unknown switch).
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(device_id),
                DropReason::InvalidFrame,
            )?;
            return Ok(());
        }

        self.engine.record_packet_delivered(
            packet.id,
            link_id,
            device_id,
            created_at,
            packet.size_bytes,
        )?;

        if frame.header.ethertype == EtherType::Arp {
            let arp = match ArpPacket::decode(&frame.payload) {
                Ok(p) => p,
                Err(_) => return Ok(()),
            };
            if let Some(cidr) = local_cidr {
                let now = self.engine.clock().now();
                let mut flushed = Vec::new();
                if cidr.contains(arp.sender_ip) && arp.sender_mac.is_unicast() {
                    flushed = self
                        .arp_tables
                        .entry((device_id, iface_id))
                        .or_insert_with(|| ArpTable::new(self.arp_config.clone()))
                        .insert_learned(arp.sender_ip, arp.sender_mac, now);
                }
                for held in flushed {
                    let wire = EthernetFrame {
                        header: EthernetHeader {
                            dst_mac: arp.sender_mac,
                            src_mac: local_mac,
                            ethertype: held.ethertype,
                        },
                        payload: held.payload,
                    }
                    .encode()?;
                    let wire_len = wire.len() as u64;
                    self.engine.enqueue_created_packet(
                        held.packet_id,
                        device_id,
                        None,
                        link_id,
                        wire_len,
                        64,
                        held.created_at,
                        wire,
                    )?;
                }
                if arp.op == ArpOperation::Request && arp.target_ip == cidr.addr() {
                    self.emit_arp_reply(
                        device_id,
                        iface_id,
                        local_mac,
                        cidr.addr(),
                        arp.sender_mac,
                        arp.sender_ip,
                    )?;
                }
            }
            return Ok(());
        }

        self.push_delivered(DeliveredL2Frame {
            delivered_at: self.engine.clock().now(),
            packet_id: packet.id,
            device_id,
            interface_id: iface_id,
            src_mac: frame.header.src_mac,
            dst_mac: frame.header.dst_mac,
            ethertype: frame.header.ethertype,
            payload: frame.payload,
        });
        Ok(())
    }

    fn forward_to_ports(
        &mut self,
        device_id: DeviceId,
        packet: SimPacket,
        created_at: SimTime,
        ports: &[InterfaceId],
    ) -> Result<(), NetError> {
        for (idx, &port) in ports.iter().enumerate() {
            let Some(egress_link) = self.engine.topology().link_for_interface(device_id, port)
            else {
                continue;
            };
            if idx == 0 {
                self.engine.forward_packet_on_link(
                    device_id,
                    egress_link,
                    packet.clone(),
                    created_at,
                )?;
            } else {
                let _ = self.engine.inject_packet(
                    device_id,
                    packet.dst_device,
                    egress_link,
                    packet.size_bytes,
                    packet.ttl,
                    packet.payload.clone(),
                )?;
            }
        }
        Ok(())
    }

    fn on_control_timer(&mut self, device_id: DeviceId, tag: &str) -> Result<(), NetError> {
        let now = self.engine.clock().now();
        if tag == "mac-age" {
            if let Some(sw) = self.switches.get_mut(&device_id) {
                sw.age_expired(now);
            }
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("arp-retry:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 3 {
                return Ok(());
            }
            let (Ok(if_raw), Ok(target_ip), Ok(generation)) = (
                parts[0].parse::<u32>(),
                parts[1].parse::<Ipv4Addr>(),
                parts[2].parse::<u64>(),
            ) else {
                return Ok(());
            };
            let iface_id = InterfaceId(if_raw);
            let outcome = self
                .arp_tables
                .get_mut(&(device_id, iface_id))
                .map(|t| t.on_retry_timeout(target_ip, generation))
                .unwrap_or(ArpRetryOutcome::Stale);

            match outcome {
                ArpRetryOutcome::Stale => {}
                ArpRetryOutcome::Retry { generation } => {
                    if let Ok((src_mac, src_cidr)) = self.iface_mac_and_ipv4(device_id, iface_id) {
                        self.emit_arp_request(
                            device_id,
                            iface_id,
                            src_mac,
                            src_cidr.addr(),
                            target_ip,
                        )?;
                        self.schedule_arp_retry(device_id, iface_id, target_ip, generation, now)?;
                    }
                }
                ArpRetryOutcome::TimedOut(dropped) => {
                    let link_id = self
                        .engine
                        .topology()
                        .link_for_interface(device_id, iface_id);
                    for held in dropped {
                        self.engine.record_packet_dropped(
                            held.packet_id,
                            link_id,
                            Some(device_id),
                            DropReason::ArpTimeout,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    fn sync_mutation_state(&mut self, mutation: &TopologyMutation) {
        match mutation {
            TopologyMutation::AddDevice { device } => {
                if device.kind == DeviceKind::Switch {
                    self.switches
                        .insert(device.id, SwitchState::new(self.switch_config.clone()));
                }
                for &iface_id in device.interfaces.keys() {
                    self.arp_tables.insert(
                        (device.id, iface_id),
                        ArpTable::new(self.arp_config.clone()),
                    );
                }
            }
            TopologyMutation::RemoveDevice { device_id } => {
                self.switches.remove(device_id);
                self.arp_tables.retain(|(d, _), _| d != device_id);
            }
            _ => {}
        }
    }

    fn emit_arp_request(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        sender_mac: MacAddr,
        sender_ip: Ipv4Addr,
        target_ip: Ipv4Addr,
    ) -> Result<(), NetError> {
        let arp = ArpPacket {
            op: ArpOperation::Request,
            sender_mac,
            sender_ip,
            target_mac: MacAddr::ZERO,
            target_ip,
        };
        let _ = self.send_raw_ethernet(
            src_device,
            src_iface,
            MacAddr::BROADCAST,
            EtherType::Arp,
            arp.encode().to_vec(),
        )?;
        self.arp_requests_sent += 1;
        Ok(())
    }

    fn emit_arp_reply(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        sender_mac: MacAddr,
        sender_ip: Ipv4Addr,
        target_mac: MacAddr,
        target_ip: Ipv4Addr,
    ) -> Result<(), NetError> {
        let arp = ArpPacket {
            op: ArpOperation::Reply,
            sender_mac,
            sender_ip,
            target_mac,
            target_ip,
        };
        let _ = self.send_raw_ethernet(
            src_device,
            src_iface,
            target_mac,
            EtherType::Arp,
            arp.encode().to_vec(),
        )?;
        self.arp_replies_sent += 1;
        Ok(())
    }

    fn schedule_arp_retry(
        &mut self,
        device_id: DeviceId,
        iface_id: InterfaceId,
        target_ip: Ipv4Addr,
        generation: u64,
        now: SimTime,
    ) -> Result<(), NetError> {
        let at = now
            .checked_add_ns(self.arp_config.retry_interval_ns)
            .map_err(NetError::Core)?;
        let tag = format!("arp-retry:{}:{target_ip}:{generation}", iface_id.0);
        let _ = self.engine.schedule_control_timer(at, device_id, tag)?;
        Ok(())
    }

    fn iface_mac(&self, device_id: DeviceId, iface_id: InterfaceId) -> Result<MacAddr, NetError> {
        let dev = self
            .engine
            .topology()
            .device(device_id)
            .ok_or(imperium_core::CoreError::UnknownDevice(device_id))?;
        let iface =
            dev.interfaces
                .get(&iface_id)
                .ok_or(imperium_core::CoreError::UnknownInterface {
                    device: device_id,
                    interface: iface_id,
                })?;
        Ok(iface.mac)
    }

    fn iface_mac_and_ipv4(
        &self,
        device_id: DeviceId,
        iface_id: InterfaceId,
    ) -> Result<(MacAddr, imperium_core::Ipv4Cidr), NetError> {
        let dev = self
            .engine
            .topology()
            .device(device_id)
            .ok_or(imperium_core::CoreError::UnknownDevice(device_id))?;
        let iface =
            dev.interfaces
                .get(&iface_id)
                .ok_or(imperium_core::CoreError::UnknownInterface {
                    device: device_id,
                    interface: iface_id,
                })?;
        let cidr = iface.ipv4.ok_or(NetError::InterfaceMissingIpv4 {
            device: device_id,
            interface: iface_id,
        })?;
        Ok((iface.mac, cidr))
    }

    fn iface_link(&self, device_id: DeviceId, iface_id: InterfaceId) -> Result<LinkId, NetError> {
        self.engine
            .topology()
            .link_for_interface(device_id, iface_id)
            .ok_or(NetError::InterfaceUnlinked {
                device: device_id,
                interface: iface_id,
            })
    }

    fn ingress_interface(
        &self,
        link_id: LinkId,
        to_device: DeviceId,
    ) -> Result<InterfaceId, NetError> {
        let link = self
            .engine
            .topology()
            .link(link_id)
            .ok_or(imperium_core::CoreError::UnknownLink(link_id))?;
        if link.a.device_id == to_device {
            Ok(link.a.interface_id)
        } else if link.b.device_id == to_device {
            Ok(link.b.interface_id)
        } else {
            Err(NetError::Engine(
                imperium_engine::EngineError::DeviceNotOnLink {
                    device: to_device,
                    link: link_id,
                },
            ))
        }
    }

    fn up_linked_ports(&self, device_id: DeviceId) -> Vec<InterfaceId> {
        let Some(dev) = self.engine.topology().device(device_id) else {
            return Vec::new();
        };
        dev.interfaces
            .iter()
            .filter(|(iface_id, iface)| {
                iface.admin_up
                    && self
                        .engine
                        .topology()
                        .link_for_interface(device_id, **iface_id)
                        .is_some_and(|link_id| self.engine.link_is_up(link_id))
            })
            .map(|(&iface_id, _)| iface_id)
            .collect()
    }

    fn push_delivered(&mut self, frame: DeliveredL2Frame) {
        let cap = self.engine.topology().limits().max_event_log_len;
        if cap == 0 {
            return;
        }
        if self.delivered_frames.len() >= cap {
            self.delivered_frames.pop_front();
        }
        self.delivered_frames.push_back(frame);
    }
}
