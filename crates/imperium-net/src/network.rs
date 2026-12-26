//! Integrated Layer 2 + Layer 3 simulation runtime (`NetworkSim`) with real per-hop
//! switching, dynamic ARP, IPv4 LPM routing, ICMP errors, and sandboxed virtual CLI.
//!
//! # Educational Simplifications (Phase 3 Boundary)
//! - Virtual `traceroute` sends incrementing-TTL ICMP Echo probes rather than high-port UDP probes.
//! - IPv4 and ICMP header checksums are omitted (encoded as `0`).
//! - IPv4 options, fragmentation, DSCP/ECN, and L4 protocols (UDP/TCP, Phase 4) are not yet simulated.
//! - Graph algorithms (`BFS`, `Dijkstra`, `Bellman-Ford`) are strictly observable/table-populating
//!   and never bypass per-device forwarding tables.

use crate::NetError;
use crate::cli::{CliCommand, parse_cli_command};
use crate::devices::hub;
use crate::devices::switch::{MacTableEntry, SwitchAction, SwitchConfig, SwitchState};
use crate::l4_ops::L4State;
use crate::protocols::arp::{
    ArpConfig, ArpEnqueueOutcome, ArpOperation, ArpPacket, ArpRetryOutcome, ArpTable, HeldFrame,
};
use crate::protocols::ethernet::{EtherType, EthernetFrame, EthernetHeader};
use crate::protocols::icmp::IcmpPacket;
use crate::protocols::ipv4::{IpProtocol, Ipv4Header, Ipv4Packet};
use crate::routing::table::{RouteOrigin, RoutingTable};
use imperium_core::{
    DeviceId, DeviceKind, DropReason, InterfaceId, Ipv4Cidr, LinkId, MacAddr, SimPacket, SimTime,
    Topology,
};
use imperium_engine::{DispatchedEvent, RunSummary, SimEngine, SimSnapshot, TopologyMutation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

/// Current L2+L3 snapshot schema version.
pub const NETWORK_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_CLI_LINES_PER_DEVICE: usize = 512;

/// Immediate output returned by [`NetworkSim::execute_cli`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct CliExecResult {
    /// Lines emitted immediately by the command.
    pub lines: Vec<String>,
    /// True if command scheduled ongoing DES probes/timers (e.g., `ping`, `traceroute`).
    pub pending: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PingSession {
    device_id: DeviceId,
    icmp_id: u16,
    target: Ipv4Addr,
    ttl: u8,
    total_probes: u16,
    next_seq: u16,
    interval_ns: u64,
    timeout_ns: u64,
    in_flight: BTreeMap<u16, SimTime>,
    transmitted: u16,
    received: u16,
    rtts_ns: Vec<u64>,
    finished: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct TracerouteSession {
    device_id: DeviceId,
    icmp_id: u16,
    target: Ipv4Addr,
    current_ttl: u8,
    max_hops: u8,
    probes_per_hop: u8,
    probe_idx: u8,
    next_seq: u16,
    timeout_ns: u64,
    active_seq: Option<(u16, SimTime)>,
    current_hop_line: Vec<String>,
    last_hop_ip: Option<Ipv4Addr>,
    reached_target: bool,
    finished: bool,
}

/// Complete serializable snapshot of [`NetworkSim`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    /// Snapshot schema version.
    pub schema_version: u32,
    /// Underlying DES engine snapshot.
    pub engine: SimSnapshot,
    /// Default config for switches.
    pub switch_config: SwitchConfig,
    /// Default config for ARP tables.
    pub arp_config: ArpConfig,
    /// Per-switch forwarding tables.
    pub switches: BTreeMap<DeviceId, SwitchState>,
    /// Per-device, per-interface ARP tables (nested for JSON string keys).
    pub arp_tables: BTreeMap<DeviceId, BTreeMap<InterfaceId, ArpTable>>,
    /// Per-device IPv4 routing tables.
    pub routing_tables: BTreeMap<DeviceId, RoutingTable>,
    /// Active ping sessions keyed by session ID.
    pub(crate) ping_sessions: BTreeMap<u64, PingSession>,
    /// Active traceroute sessions keyed by session ID.
    pub(crate) traceroute_sessions: BTreeMap<u64, TracerouteSession>,
    /// Next session ID counter.
    pub next_session_id: u64,
    /// Bounded virtual terminal output log per device.
    pub cli_output: BTreeMap<DeviceId, VecDeque<String>>,
    /// Total ARP Request frames emitted.
    pub arp_requests_sent: u64,
    /// Total ARP Reply frames emitted.
    pub arp_replies_sent: u64,
    /// L4 (`UDP`/`TCP`) and application (`DNS`/`DHCP`) state.
    pub(crate) l4: L4State,
}

/// Deterministic L2/L3/L4 simulation runtime executing strictly through `SimEngine`.
pub struct NetworkSim {
    pub(crate) engine: SimEngine,
    switch_config: SwitchConfig,
    arp_config: ArpConfig,
    switches: BTreeMap<DeviceId, SwitchState>,
    arp_tables: BTreeMap<DeviceId, BTreeMap<InterfaceId, ArpTable>>,
    pub(crate) routing_tables: BTreeMap<DeviceId, RoutingTable>,
    ping_sessions: BTreeMap<u64, PingSession>,
    traceroute_sessions: BTreeMap<u64, TracerouteSession>,
    next_session_id: u64,
    cli_output: BTreeMap<DeviceId, VecDeque<String>>,
    arp_requests_sent: u64,
    arp_replies_sent: u64,
    pub(crate) l4: L4State,
}

impl NetworkSim {
    /// Construct a new L2/L3 simulation runtime from a validated [`Topology`].
    pub fn new(
        topology: Topology,
        seed: u64,
        switch_config: SwitchConfig,
        arp_config: ArpConfig,
    ) -> Result<Self, NetError> {
        let mut switches = BTreeMap::new();
        let mut arp_tables: BTreeMap<DeviceId, BTreeMap<InterfaceId, ArpTable>> = BTreeMap::new();
        let mut routing_tables = BTreeMap::new();

        for dev in topology.devices() {
            if dev.kind == DeviceKind::Switch {
                switches.insert(dev.id, SwitchState::new(switch_config.clone()));
            }
            let dev_arp = arp_tables.entry(dev.id).or_default();
            let mut rt = RoutingTable::new();
            for (&iface_id, iface) in &dev.interfaces {
                dev_arp.insert(iface_id, ArpTable::new(arp_config.clone()));
                if let Some(cidr) = iface.ipv4 {
                    rt.add(cidr, None, iface_id, 0, RouteOrigin::Connected);
                    if let Some(gw) = iface.default_gateway
                        && let Ok(default_prefix) = "0.0.0.0/0".parse::<Ipv4Cidr>()
                    {
                        rt.add(default_prefix, Some(gw), iface_id, 1, RouteOrigin::Static);
                    }
                }
            }
            routing_tables.insert(dev.id, rt);
        }

        let engine = SimEngine::new(topology, seed)?;
        Ok(Self {
            engine,
            switch_config,
            arp_config,
            switches,
            arp_tables,
            routing_tables,
            ping_sessions: BTreeMap::new(),
            traceroute_sessions: BTreeMap::new(),
            next_session_id: 1,
            cli_output: BTreeMap::new(),
            arp_requests_sent: 0,
            arp_replies_sent: 0,
            l4: L4State::new(),
        })
    }

    /// Borrow underlying DES engine.
    pub const fn engine(&self) -> &SimEngine {
        &self.engine
    }

    /// Mutably borrow underlying DES engine.
    pub const fn engine_mut(&mut self) -> &mut SimEngine {
        &mut self.engine
    }

    /// Total ARP Request frames transmitted across the simulation.
    pub const fn arp_requests_sent(&self) -> u64 {
        self.arp_requests_sent
    }

    /// Snapshot per-link directional TX queue depths as `(a_to_b_packets, b_to_a_packets)`.
    pub fn link_queue_depths(&self) -> BTreeMap<LinkId, (usize, usize)> {
        self.engine.link_queue_depths()
    }

    /// Borrow switch MAC table, if device is a switch.
    pub fn switch_mac_table(
        &self,
        device_id: DeviceId,
    ) -> Option<&BTreeMap<MacAddr, MacTableEntry>> {
        self.switches.get(&device_id).map(SwitchState::mac_table)
    }

    /// Borrow a device's IPv4 routing table.
    pub fn routing_table(&self, device_id: DeviceId) -> Option<&RoutingTable> {
        self.routing_tables.get(&device_id)
    }

    /// Borrow accumulated virtual CLI output lines for `device_id`.
    pub fn cli_output(&self, device_id: DeviceId) -> Vec<String> {
        self.cli_output
            .get(&device_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Install a static route on `device_id`.
    pub fn add_static_route(
        &mut self,
        device_id: DeviceId,
        prefix: Ipv4Cidr,
        next_hop: Option<Ipv4Addr>,
        out_iface: InterfaceId,
        metric: u32,
    ) -> Result<(), NetError> {
        let dev = self
            .engine
            .topology()
            .device(device_id)
            .ok_or(imperium_core::CoreError::UnknownDevice(device_id))?;
        if !dev.interfaces.contains_key(&out_iface) {
            return Err(NetError::Core(imperium_core::CoreError::UnknownInterface {
                device: device_id,
                interface: out_iface,
            }));
        }
        self.routing_tables.entry(device_id).or_default().add(
            prefix,
            next_hop,
            out_iface,
            metric,
            RouteOrigin::Static,
        );
        Ok(())
    }

    /// Schedule a deterministic topology or fault mutation.
    pub fn schedule_mutation(
        &mut self,
        at: SimTime,
        mutation: TopologyMutation,
    ) -> Result<(), NetError> {
        let _ = self.engine.schedule_mutation(at, mutation)?;
        Ok(())
    }

    /// Parse and execute a sandboxed virtual terminal command on `device_id`.
    pub fn execute_cli(
        &mut self,
        device_id: DeviceId,
        line: &str,
    ) -> Result<CliExecResult, NetError> {
        if self.engine.topology().device(device_id).is_none() {
            return Err(NetError::Core(imperium_core::CoreError::UnknownDevice(
                device_id,
            )));
        }
        let cmd = parse_cli_command(line)?;
        match cmd {
            CliCommand::Ping {
                target,
                count,
                ttl,
                interval_ms,
                timeout_ms,
            } => self.start_ping(device_id, target, count, ttl, interval_ms, timeout_ms),
            CliCommand::Traceroute {
                target,
                max_hops,
                probes_per_hop,
                timeout_ms,
            } => self.start_traceroute(device_id, target, max_hops, probes_per_hop, timeout_ms),
            CliCommand::IpAddr | CliCommand::ShowInterfaces => {
                let lines = self.format_interfaces(device_id);
                for l in &lines {
                    self.append_cli(device_id, l.clone());
                }
                Ok(CliExecResult {
                    lines,
                    pending: false,
                })
            }
            CliCommand::IpRoute | CliCommand::ShowRoutingTable => {
                let lines = self.format_routing_table(device_id);
                for l in &lines {
                    self.append_cli(device_id, l.clone());
                }
                Ok(CliExecResult {
                    lines,
                    pending: false,
                })
            }
            CliCommand::Arp => {
                let lines = self.format_arp(device_id);
                for l in &lines {
                    self.append_cli(device_id, l.clone());
                }
                Ok(CliExecResult {
                    lines,
                    pending: false,
                })
            }
            CliCommand::ShowMacTable => {
                let lines = self.format_mac_table(device_id);
                for l in &lines {
                    self.append_cli(device_id, l.clone());
                }
                Ok(CliExecResult {
                    lines,
                    pending: false,
                })
            }
            CliCommand::Nslookup { domain, server } => {
                self.exec_dns_cli(device_id, domain, server, false)
            }
            CliCommand::Dig { domain, server } => {
                self.exec_dns_cli(device_id, domain, server, true)
            }
            CliCommand::Netstat => {
                let lines = self.format_netstat(device_id);
                for l in &lines {
                    self.append_cli(device_id, l.clone());
                }
                Ok(CliExecResult {
                    lines,
                    pending: false,
                })
            }
        }
    }

    /// Execute the single next discrete event through L2 + L3 handlers.
    pub fn step(&mut self) -> Result<bool, NetError> {
        let Some(dispatched) = self.engine.step_event()? else {
            return Ok(false);
        };
        match dispatched {
            DispatchedEvent::Internal | DispatchedEvent::MutationRejected { .. } => {}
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

    /// Run scheduled events with timestamps `<= max_time`, bounded by `max_events`.
    pub fn run_until(
        &mut self,
        max_time: SimTime,
        max_events: u64,
    ) -> Result<RunSummary, NetError> {
        let mut executed = 0u64;
        while executed < max_events {
            let Some(next_time) = self.engine.next_event_time() else {
                return Ok(RunSummary {
                    events_executed: executed,
                    reached_idle: true,
                    final_time: self.engine.clock().now(),
                });
            };
            if next_time > max_time {
                break;
            }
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

    /// Capture a complete JSON-safe snapshot of engine + L2 + L3 + CLI state.
    pub fn snapshot(&self) -> NetworkSnapshot {
        NetworkSnapshot {
            schema_version: NETWORK_SNAPSHOT_SCHEMA_VERSION,
            engine: self.engine.snapshot(),
            switch_config: self.switch_config.clone(),
            arp_config: self.arp_config.clone(),
            switches: self.switches.clone(),
            arp_tables: self.arp_tables.clone(),
            routing_tables: self.routing_tables.clone(),
            ping_sessions: self.ping_sessions.clone(),
            traceroute_sessions: self.traceroute_sessions.clone(),
            next_session_id: self.next_session_id,
            cli_output: self.cli_output.clone(),
            arp_requests_sent: self.arp_requests_sent,
            arp_replies_sent: self.arp_replies_sent,
            l4: self.l4.clone(),
        }
    }

    /// Restore a [`NetworkSim`] from a saved [`NetworkSnapshot`].
    pub fn restore(snapshot: NetworkSnapshot) -> Result<Self, NetError> {
        if snapshot.schema_version != NETWORK_SNAPSHOT_SCHEMA_VERSION {
            return Err(NetError::UnsupportedSchemaVersion(snapshot.schema_version));
        }
        let engine = SimEngine::restore(snapshot.engine)?;
        Ok(Self {
            engine,
            switch_config: snapshot.switch_config,
            arp_config: snapshot.arp_config,
            switches: snapshot.switches,
            arp_tables: snapshot.arp_tables,
            routing_tables: snapshot.routing_tables,
            ping_sessions: snapshot.ping_sessions,
            traceroute_sessions: snapshot.traceroute_sessions,
            next_session_id: snapshot.next_session_id,
            cli_output: snapshot.cli_output,
            arp_requests_sent: snapshot.arp_requests_sent,
            arp_replies_sent: snapshot.arp_replies_sent,
            l4: snapshot.l4,
        })
    }

    /// Compute canonical SHA-256 hex digest covering engine, L2, L3, and CLI state.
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

    fn start_ping(
        &mut self,
        device_id: DeviceId,
        target: Ipv4Addr,
        count: u16,
        ttl: u8,
        interval_ms: u64,
        timeout_ms: u64,
    ) -> Result<CliExecResult, NetError> {
        let src_ip = self
            .primary_ip(device_id)
            .ok_or(NetError::NoLocalIpv4Address(device_id))?;
        let sid = self.next_session_id;
        self.next_session_id = self.next_session_id.saturating_add(1);
        let icmp_id = (self.engine.next_u64() & 0xffff) as u16;
        let header = format!("PING {target} from {src_ip}: 56 data bytes");
        self.append_cli(device_id, header.clone());

        self.ping_sessions.insert(
            sid,
            PingSession {
                device_id,
                icmp_id,
                target,
                ttl,
                total_probes: count,
                next_seq: 1,
                interval_ns: SimTime::from_millis(interval_ms).as_nanos(),
                timeout_ns: SimTime::from_millis(timeout_ms).as_nanos(),
                in_flight: BTreeMap::new(),
                transmitted: 0,
                received: 0,
                rtts_ns: Vec::new(),
                finished: false,
            },
        );
        self.send_next_ping_probe(sid)?;
        Ok(CliExecResult {
            lines: vec![header],
            pending: true,
        })
    }

    fn send_next_ping_probe(&mut self, sid: u64) -> Result<(), NetError> {
        let now = self.engine.clock().now();
        let (device_id, icmp_id, target, ttl, seq, timeout_at, next_at) = {
            let Some(session) = self.ping_sessions.get_mut(&sid) else {
                return Ok(());
            };
            if session.finished || session.next_seq > session.total_probes {
                return Ok(());
            }
            let seq = session.next_seq;
            session.next_seq += 1;
            session.transmitted += 1;
            session.in_flight.insert(seq, now);
            let timeout_at = now
                .checked_add_ns(session.timeout_ns)
                .map_err(NetError::Core)?;
            let next_at = if session.next_seq <= session.total_probes {
                Some(
                    now.checked_add_ns(session.interval_ns)
                        .map_err(NetError::Core)?,
                )
            } else {
                None
            };
            (
                session.device_id,
                session.icmp_id,
                session.target,
                session.ttl,
                seq,
                timeout_at,
                next_at,
            )
        };

        let Some(src_ip) = self.primary_ip(device_id) else {
            return Ok(());
        };
        let icmp = IcmpPacket::EchoRequest {
            id: icmp_id,
            seq,
            payload: vec![0x42; 56],
        };
        let pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl,
                protocol: IpProtocol::Icmp,
                src_ip,
                dst_ip: target,
            },
            payload: icmp.encode(),
        };
        self.send_ipv4_from_device(device_id, None, pkt, now)?;

        let _ = self.engine.schedule_control_timer(
            timeout_at,
            device_id,
            format!("cli-ping-timeout:{sid}:{seq}"),
        )?;
        if let Some(at) = next_at {
            let _ = self.engine.schedule_control_timer(
                at,
                device_id,
                format!("cli-ping-tick:{sid}"),
            )?;
        }
        Ok(())
    }

    fn finish_ping_if_done(&mut self, sid: u64) {
        let Some(session) = self.ping_sessions.get_mut(&sid) else {
            return;
        };
        if session.finished
            || session.next_seq <= session.total_probes
            || !session.in_flight.is_empty()
        {
            return;
        }
        session.finished = true;
        let loss_pct = if session.transmitted == 0 {
            0
        } else {
            ((session.transmitted - session.received) as u64 * 100) / session.transmitted as u64
        };
        let dev = session.device_id;
        let target = session.target;
        let tx = session.transmitted;
        let rx = session.received;
        self.append_cli(dev, format!("--- {target} ping statistics ---"));
        self.append_cli(
            dev,
            format!("{tx} packets transmitted, {rx} received, {loss_pct}% packet loss"),
        );
    }

    fn start_traceroute(
        &mut self,
        device_id: DeviceId,
        target: Ipv4Addr,
        max_hops: u8,
        probes_per_hop: u8,
        timeout_ms: u64,
    ) -> Result<CliExecResult, NetError> {
        if self.primary_ip(device_id).is_none() {
            return Err(NetError::NoLocalIpv4Address(device_id));
        }
        let sid = self.next_session_id;
        self.next_session_id = self.next_session_id.saturating_add(1);
        let icmp_id = (self.engine.next_u64() & 0xffff) as u16;
        let header =
            format!("traceroute to {target}, {max_hops} hops max (ICMP-probe approximation)");
        self.append_cli(device_id, header.clone());

        self.traceroute_sessions.insert(
            sid,
            TracerouteSession {
                device_id,
                icmp_id,
                target,
                current_ttl: 1,
                max_hops,
                probes_per_hop,
                probe_idx: 0,
                next_seq: 1,
                timeout_ns: SimTime::from_millis(timeout_ms).as_nanos(),
                active_seq: None,
                current_hop_line: Vec::new(),
                last_hop_ip: None,
                reached_target: false,
                finished: false,
            },
        );
        self.send_next_traceroute_probe(sid)?;
        Ok(CliExecResult {
            lines: vec![header],
            pending: true,
        })
    }

    fn send_next_traceroute_probe(&mut self, sid: u64) -> Result<(), NetError> {
        let now = self.engine.clock().now();
        let (device_id, icmp_id, target, ttl, seq, timeout_at) = {
            let Some(session) = self.traceroute_sessions.get_mut(&sid) else {
                return Ok(());
            };
            if session.finished || session.reached_target || session.current_ttl > session.max_hops
            {
                session.finished = true;
                return Ok(());
            }
            let seq = session.next_seq;
            session.next_seq += 1;
            session.probe_idx += 1;
            session.active_seq = Some((seq, now));
            let timeout_at = now
                .checked_add_ns(session.timeout_ns)
                .map_err(NetError::Core)?;
            (
                session.device_id,
                session.icmp_id,
                session.target,
                session.current_ttl,
                seq,
                timeout_at,
            )
        };
        let Some(src_ip) = self.primary_ip(device_id) else {
            return Ok(());
        };
        let icmp = IcmpPacket::EchoRequest {
            id: icmp_id,
            seq,
            payload: vec![0x54; 32],
        };
        let pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl,
                protocol: IpProtocol::Icmp,
                src_ip,
                dst_ip: target,
            },
            payload: icmp.encode(),
        };
        self.send_ipv4_from_device(device_id, None, pkt, now)?;
        let _ = self.engine.schedule_control_timer(
            timeout_at,
            device_id,
            format!("cli-trace-timeout:{sid}:{seq}"),
        )?;
        Ok(())
    }

    fn advance_traceroute(
        &mut self,
        sid: u64,
        seq: u16,
        entry: String,
        responder: Option<Ipv4Addr>,
        reached: bool,
        unreachable: bool,
    ) -> Result<(), NetError> {
        let flush_line = {
            let Some(session) = self.traceroute_sessions.get_mut(&sid) else {
                return Ok(());
            };
            if session.finished || session.active_seq.map(|(s, _)| s) != Some(seq) {
                return Ok(());
            }
            session.active_seq = None;
            if let Some(ip) = responder {
                session.last_hop_ip = Some(ip);
            }
            session.current_hop_line.push(entry);
            if reached {
                session.reached_target = true;
            }
            let hop_done = session.probe_idx >= session.probes_per_hop || unreachable;
            if hop_done {
                let hop_str = session
                    .last_hop_ip
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "*".to_string());
                let probes = session.current_hop_line.join("  ");
                let line = format!(" {:>2}  {hop_str}  {probes}", session.current_ttl);
                session.current_hop_line.clear();
                session.last_hop_ip = None;
                session.probe_idx = 0;
                session.current_ttl += 1;
                if session.reached_target || unreachable || session.current_ttl > session.max_hops {
                    session.finished = true;
                }
                Some((session.device_id, line, !session.finished))
            } else {
                Some((session.device_id, String::new(), true))
            }
        };

        if let Some((dev, line, send_more)) = flush_line {
            if !line.is_empty() {
                self.append_cli(dev, line);
            }
            if send_more {
                self.send_next_traceroute_probe(sid)?;
            }
        }
        Ok(())
    }

    fn on_packet_arrived(
        &mut self,
        link_id: LinkId,
        to_device: DeviceId,
        created_at: SimTime,
        packet: SimPacket,
    ) -> Result<(), NetError> {
        let ingress_iface = self.ingress_interface(link_id, to_device)?;
        let Some(dev) = self.engine.topology().device(to_device) else {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(to_device),
                DropReason::LinkDown,
            )?;
            return Ok(());
        };
        let kind = dev.kind;
        if !dev
            .interfaces
            .get(&ingress_iface)
            .is_some_and(|i| i.admin_up)
        {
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
                self.forward_l2_ports(to_device, packet, created_at, &egress)?;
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
                        self.forward_l2_ports(to_device, packet, created_at, &[egress_interface])?;
                    }
                    SwitchAction::Flood { egress_interfaces } => {
                        self.forward_l2_ports(to_device, packet, created_at, &egress_interfaces)?;
                    }
                    SwitchAction::FilterSamePort => {}
                }
            }
            _ => {
                self.handle_l3_device_frame(
                    link_id,
                    to_device,
                    ingress_iface,
                    kind,
                    created_at,
                    packet,
                    frame,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_l3_device_frame(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        iface_id: InterfaceId,
        kind: DeviceKind,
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

        if frame.header.dst_mac != local_mac && !frame.header.dst_mac.is_broadcast() {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(device_id),
                DropReason::InvalidFrame,
            )?;
            return Ok(());
        }

        match frame.header.ethertype {
            EtherType::Arp => {
                self.engine.record_packet_delivered(
                    packet.id,
                    link_id,
                    device_id,
                    created_at,
                    packet.size_bytes,
                )?;
                self.handle_arp(
                    link_id,
                    device_id,
                    iface_id,
                    local_mac,
                    local_cidr,
                    &frame.payload,
                )?;
            }
            EtherType::Ipv4 => {
                let ip_pkt = match Ipv4Packet::decode(&frame.payload) {
                    Ok(p) => p,
                    Err(_) => {
                        self.engine.record_packet_dropped(
                            packet.id,
                            Some(link_id),
                            Some(device_id),
                            DropReason::InvalidFrame,
                        )?;
                        return Ok(());
                    }
                };
                self.handle_ipv4(
                    link_id, device_id, iface_id, kind, created_at, packet, ip_pkt,
                )?;
            }
            EtherType::Unknown(_) => {
                self.engine.record_packet_dropped(
                    packet.id,
                    Some(link_id),
                    Some(device_id),
                    DropReason::UnsupportedProtocol,
                )?;
            }
        }
        Ok(())
    }

    fn handle_arp(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        iface_id: InterfaceId,
        local_mac: MacAddr,
        local_cidr: Option<Ipv4Cidr>,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(arp) = ArpPacket::decode(payload) else {
            return Ok(());
        };
        let Some(cidr) = local_cidr else {
            return Ok(());
        };
        let now = self.engine.clock().now();
        let mut flushed = Vec::new();
        if cidr.contains(arp.sender_ip) && arp.sender_mac.is_unicast() {
            flushed = self
                .arp_tables
                .entry(device_id)
                .or_default()
                .entry(iface_id)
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
            let reply = ArpPacket {
                op: ArpOperation::Reply,
                sender_mac: local_mac,
                sender_ip: cidr.addr(),
                target_mac: arp.sender_mac,
                target_ip: arp.sender_ip,
            };
            let _ = self.send_raw_eth(
                device_id,
                iface_id,
                arp.sender_mac,
                EtherType::Arp,
                reply.encode().to_vec(),
            )?;
            self.arp_replies_sent += 1;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_ipv4(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        ingress_iface: InterfaceId,
        kind: DeviceKind,
        created_at: SimTime,
        packet: SimPacket,
        mut ip_pkt: Ipv4Packet,
    ) -> Result<(), NetError> {
        let local_ips: Vec<Ipv4Addr> = self
            .engine
            .topology()
            .device(device_id)
            .map(|d| {
                d.interfaces
                    .values()
                    .filter_map(|i| i.ipv4.map(Ipv4Cidr::addr))
                    .collect()
            })
            .unwrap_or_default();

        if local_ips.contains(&ip_pkt.header.dst_ip) || ip_pkt.header.dst_ip == Ipv4Addr::BROADCAST
        {
            self.engine.record_packet_delivered(
                packet.id,
                link_id,
                device_id,
                created_at,
                packet.size_bytes,
            )?;
            self.deliver_local_ipv4(link_id, device_id, ingress_iface, packet.id, ip_pkt)?;
            return Ok(());
        }

        if kind != DeviceKind::Router {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(device_id),
                DropReason::NoRoute,
            )?;
            return Ok(());
        }

        // Router transit forwarding: TTL decrement + ICMP Time Exceeded.
        if ip_pkt.header.ttl <= 1 {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(device_id),
                DropReason::TtlExpired,
            )?;
            if !ip_pkt.is_icmp_error() {
                self.emit_icmp_error(device_id, ingress_iface, &ip_pkt, true, 0)?;
            }
            return Ok(());
        }
        ip_pkt.header.ttl -= 1;

        let route = self
            .routing_tables
            .get(&device_id)
            .and_then(|rt| rt.longest_prefix_match(ip_pkt.header.dst_ip))
            .cloned();

        let Some(route) = route else {
            self.engine.record_packet_dropped(
                packet.id,
                Some(link_id),
                Some(device_id),
                DropReason::NoRoute,
            )?;
            if !ip_pkt.is_icmp_error() {
                self.emit_icmp_error(device_id, ingress_iface, &ip_pkt, false, 0)?;
            }
            return Ok(());
        };

        let next_hop_ip = route.next_hop.unwrap_or(ip_pkt.header.dst_ip);
        let ip_bytes = ip_pkt.encode()?;
        self.send_eth_via_arp(
            device_id,
            route.out_iface,
            next_hop_ip,
            EtherType::Ipv4,
            ip_bytes,
            Some((packet.id, created_at)),
        )?;
        Ok(())
    }

    fn deliver_local_ipv4(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        iface_id: InterfaceId,
        packet_id: imperium_core::PacketId,
        ip_pkt: Ipv4Packet,
    ) -> Result<(), NetError> {
        match ip_pkt.header.protocol {
            IpProtocol::Udp => {
                return self.deliver_udp(
                    link_id,
                    device_id,
                    iface_id,
                    packet_id,
                    ip_pkt.header.src_ip,
                    &ip_pkt.payload,
                );
            }
            IpProtocol::Tcp => {
                return self.deliver_tcp(
                    device_id,
                    ip_pkt.header.dst_ip,
                    ip_pkt.header.src_ip,
                    &ip_pkt.payload,
                );
            }
            IpProtocol::Icmp => {}
            IpProtocol::Unknown(_) => return Ok(()),
        }
        let Ok(icmp) = IcmpPacket::decode(&ip_pkt.payload) else {
            return Ok(());
        };
        let now = self.engine.clock().now();
        match icmp {
            IcmpPacket::EchoRequest { id, seq, payload } => {
                let reply = Ipv4Packet {
                    header: Ipv4Header {
                        ttl: 64,
                        protocol: IpProtocol::Icmp,
                        src_ip: ip_pkt.header.dst_ip,
                        dst_ip: ip_pkt.header.src_ip,
                    },
                    payload: IcmpPacket::EchoReply { id, seq, payload }.encode(),
                };
                self.send_ipv4_from_device(device_id, None, reply, now)?;
            }
            IcmpPacket::EchoReply { id, seq, payload } => {
                self.on_icmp_reply(
                    device_id,
                    ip_pkt.header.src_ip,
                    ip_pkt.header.ttl,
                    id,
                    seq,
                    payload.len(),
                    now,
                )?;
            }
            IcmpPacket::TimeExceeded {
                original_icmp_id,
                original_icmp_seq,
                ..
            } => {
                if let (Some(id), Some(seq)) = (original_icmp_id, original_icmp_seq) {
                    self.on_icmp_error_reply(device_id, ip_pkt.header.src_ip, id, seq, true, now)?;
                }
            }
            IcmpPacket::DestUnreachable {
                original_icmp_id,
                original_icmp_seq,
                ..
            } => {
                if let (Some(id), Some(seq)) = (original_icmp_id, original_icmp_seq) {
                    self.on_icmp_error_reply(device_id, ip_pkt.header.src_ip, id, seq, false, now)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn on_icmp_reply(
        &mut self,
        device_id: DeviceId,
        src_ip: Ipv4Addr,
        reply_ttl: u8,
        icmp_id: u16,
        seq: u16,
        payload_len: usize,
        now: SimTime,
    ) -> Result<(), NetError> {
        let ping_hit = self
            .ping_sessions
            .iter()
            .find(|(_, s)| s.device_id == device_id && s.icmp_id == icmp_id)
            .map(|(&sid, _)| sid);
        if let Some(sid) = ping_hit {
            let line = self.ping_sessions.get_mut(&sid).and_then(|s| {
                let sent_at = s.in_flight.remove(&seq)?;
                let rtt_ns = now.saturating_sub(sent_at).as_nanos();
                s.received += 1;
                s.rtts_ns.push(rtt_ns);
                let rtt_ms = rtt_ns as f64 / 1_000_000.0;
                Some(format!(
                    "{} bytes from {src_ip}: icmp_seq={seq} ttl={reply_ttl} time={rtt_ms:.3} ms",
                    payload_len + 8
                ))
            });
            if let Some(l) = line {
                self.append_cli(device_id, l);
                self.finish_ping_if_done(sid);
            }
            return Ok(());
        }

        let trace_hit = self
            .traceroute_sessions
            .iter()
            .find(|(_, s)| s.device_id == device_id && s.icmp_id == icmp_id)
            .map(|(&sid, s)| (sid, s.active_seq));
        if let Some((sid, Some((active_seq, sent_at)))) = trace_hit
            && active_seq == seq
        {
            let rtt_ms = now.saturating_sub(sent_at).as_nanos() as f64 / 1_000_000.0;
            self.advance_traceroute(
                sid,
                seq,
                format!("{rtt_ms:.3} ms"),
                Some(src_ip),
                true,
                false,
            )?;
        }
        Ok(())
    }

    fn on_icmp_error_reply(
        &mut self,
        device_id: DeviceId,
        router_ip: Ipv4Addr,
        icmp_id: u16,
        seq: u16,
        is_time_exceeded: bool,
        now: SimTime,
    ) -> Result<(), NetError> {
        let ping_hit = self
            .ping_sessions
            .iter()
            .find(|(_, s)| s.device_id == device_id && s.icmp_id == icmp_id)
            .map(|(&sid, _)| sid);
        if let Some(sid) = ping_hit {
            let line = self.ping_sessions.get_mut(&sid).and_then(|s| {
                let _ = s.in_flight.remove(&seq)?;
                let msg = if is_time_exceeded {
                    "Time to live exceeded"
                } else {
                    "Destination Unreachable"
                };
                Some(format!("From {router_ip} icmp_seq={seq} {msg}"))
            });
            if let Some(l) = line {
                self.append_cli(device_id, l);
                self.finish_ping_if_done(sid);
            }
            return Ok(());
        }

        let trace_hit = self
            .traceroute_sessions
            .iter()
            .find(|(_, s)| s.device_id == device_id && s.icmp_id == icmp_id)
            .map(|(&sid, s)| (sid, s.active_seq));
        if let Some((sid, Some((active_seq, sent_at)))) = trace_hit
            && active_seq == seq
        {
            let rtt_ms = now.saturating_sub(sent_at).as_nanos() as f64 / 1_000_000.0;
            let entry = if is_time_exceeded {
                format!("{rtt_ms:.3} ms")
            } else {
                format!("{rtt_ms:.3} ms !N")
            };
            self.advance_traceroute(sid, seq, entry, Some(router_ip), false, !is_time_exceeded)?;
        }
        Ok(())
    }

    fn emit_icmp_error(
        &mut self,
        router_id: DeviceId,
        ingress_iface: InterfaceId,
        orig: &Ipv4Packet,
        time_exceeded: bool,
        code: u8,
    ) -> Result<(), NetError> {
        let Some(router_ip) = self
            .engine
            .topology()
            .device(router_id)
            .and_then(|d| d.interfaces.get(&ingress_iface))
            .and_then(|i| i.ipv4)
            .map(Ipv4Cidr::addr)
        else {
            return Ok(());
        };
        let (orig_id, orig_seq) = if orig.header.protocol == IpProtocol::Icmp {
            match IcmpPacket::decode(&orig.payload) {
                Ok(IcmpPacket::EchoRequest { id, seq, .. }) => (Some(id), Some(seq)),
                _ => (None, None),
            }
        } else {
            (None, None)
        };
        let icmp = if time_exceeded {
            IcmpPacket::TimeExceeded {
                code,
                original_src: orig.header.src_ip,
                original_dst: orig.header.dst_ip,
                original_proto: orig.header.protocol.to_u8(),
                original_icmp_id: orig_id,
                original_icmp_seq: orig_seq,
            }
        } else {
            IcmpPacket::DestUnreachable {
                code,
                original_src: orig.header.src_ip,
                original_dst: orig.header.dst_ip,
                original_proto: orig.header.protocol.to_u8(),
                original_icmp_id: orig_id,
                original_icmp_seq: orig_seq,
            }
        };
        let pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl: 64,
                protocol: IpProtocol::Icmp,
                src_ip: router_ip,
                dst_ip: orig.header.src_ip,
            },
            payload: icmp.encode(),
        };
        self.send_ipv4_from_device(router_id, None, pkt, self.engine.clock().now())
    }

    pub(crate) fn send_ipv4_from_device(
        &mut self,
        device_id: DeviceId,
        existing: Option<(imperium_core::PacketId, SimTime)>,
        ip_pkt: Ipv4Packet,
        created_at: SimTime,
    ) -> Result<(), NetError> {
        let route = self
            .routing_tables
            .get(&device_id)
            .and_then(|rt| rt.longest_prefix_match(ip_pkt.header.dst_ip))
            .cloned();
        let Some(route) = route else {
            let pid = match existing {
                Some((id, _)) => id,
                None => self.engine.create_packet(device_id, None)?,
            };
            self.engine
                .record_packet_dropped(pid, None, Some(device_id), DropReason::NoRoute)?;
            return Ok(());
        };
        let next_hop_ip = route.next_hop.unwrap_or(ip_pkt.header.dst_ip);
        let ip_bytes = ip_pkt.encode()?;
        self.send_eth_via_arp(
            device_id,
            route.out_iface,
            next_hop_ip,
            EtherType::Ipv4,
            ip_bytes,
            existing.or(None).map(|(id, _)| (id, created_at)),
        )
    }

    fn send_eth_via_arp(
        &mut self,
        device_id: DeviceId,
        iface_id: InterfaceId,
        next_hop_ip: Ipv4Addr,
        ethertype: EtherType,
        payload: Vec<u8>,
        existing: Option<(imperium_core::PacketId, SimTime)>,
    ) -> Result<(), NetError> {
        let Some((local_mac, local_cidr)) = self.iface_mac_and_cidr(device_id, iface_id) else {
            return Ok(());
        };
        let Some(link_id) = self
            .engine
            .topology()
            .link_for_interface(device_id, iface_id)
        else {
            return Ok(());
        };
        let now = self.engine.clock().now();
        let (packet_id, created_at) = match existing {
            Some((id, ts)) => (id, ts),
            None => (self.engine.create_packet(device_id, Some(link_id))?, now),
        };

        if !self.engine.link_is_up(link_id) {
            self.engine.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(device_id),
                DropReason::LinkDown,
            )?;
            return Ok(());
        }

        let cached = self
            .arp_tables
            .entry(device_id)
            .or_default()
            .entry(iface_id)
            .or_insert_with(|| ArpTable::new(self.arp_config.clone()))
            .lookup(next_hop_ip, now);

        if let Some(dst_mac) = cached {
            let wire = EthernetFrame {
                header: EthernetHeader {
                    dst_mac,
                    src_mac: local_mac,
                    ethertype,
                },
                payload,
            }
            .encode()?;
            let wire_len = wire.len() as u64;
            if existing.is_some() {
                self.engine.forward_packet_on_link(
                    device_id,
                    link_id,
                    SimPacket {
                        id: packet_id,
                        src_device: device_id,
                        dst_device: None,
                        size_bytes: wire_len,
                        ttl: 64,
                        state: imperium_core::PacketState::Forwarded,
                        payload: wire,
                    },
                    created_at,
                )?;
            } else {
                self.engine.enqueue_created_packet(
                    packet_id, device_id, None, link_id, wire_len, 64, created_at, wire,
                )?;
            }
            return Ok(());
        }

        let outcome = self
            .arp_tables
            .entry(device_id)
            .or_default()
            .entry(iface_id)
            .or_insert_with(|| ArpTable::new(self.arp_config.clone()))
            .enqueue_pending(
                next_hop_ip,
                HeldFrame {
                    packet_id,
                    ethertype,
                    payload,
                    created_at,
                },
            );

        match outcome {
            ArpEnqueueOutcome::StartResolution { generation } => {
                let req = ArpPacket {
                    op: ArpOperation::Request,
                    sender_mac: local_mac,
                    sender_ip: local_cidr.addr(),
                    target_mac: MacAddr::ZERO,
                    target_ip: next_hop_ip,
                };
                let _ = self.send_raw_eth(
                    device_id,
                    iface_id,
                    MacAddr::BROADCAST,
                    EtherType::Arp,
                    req.encode().to_vec(),
                )?;
                self.arp_requests_sent += 1;
                let at = now
                    .checked_add_ns(self.arp_config.retry_interval_ns)
                    .map_err(NetError::Core)?;
                let _ = self.engine.schedule_control_timer(
                    at,
                    device_id,
                    format!("arp-retry:{}:{next_hop_ip}:{generation}", iface_id.0),
                )?;
            }
            ArpEnqueueOutcome::JoinedPending => {}
            ArpEnqueueOutcome::HoldQueueFull => {
                self.engine.record_packet_dropped(
                    packet_id,
                    Some(link_id),
                    Some(device_id),
                    DropReason::QueueFull,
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
                .get_mut(&device_id)
                .and_then(|m| m.get_mut(&iface_id))
                .map(|t| t.on_retry_timeout(target_ip, generation))
                .unwrap_or(ArpRetryOutcome::Stale);
            match outcome {
                ArpRetryOutcome::Stale => {}
                ArpRetryOutcome::Retry { generation } => {
                    if let Some((mac, cidr)) = self.iface_mac_and_cidr(device_id, iface_id) {
                        let req = ArpPacket {
                            op: ArpOperation::Request,
                            sender_mac: mac,
                            sender_ip: cidr.addr(),
                            target_mac: MacAddr::ZERO,
                            target_ip,
                        };
                        let _ = self.send_raw_eth(
                            device_id,
                            iface_id,
                            MacAddr::BROADCAST,
                            EtherType::Arp,
                            req.encode().to_vec(),
                        )?;
                        self.arp_requests_sent += 1;
                        let at = now
                            .checked_add_ns(self.arp_config.retry_interval_ns)
                            .map_err(NetError::Core)?;
                        let _ = self.engine.schedule_control_timer(
                            at,
                            device_id,
                            format!("arp-retry:{}:{target_ip}:{generation}", iface_id.0),
                        )?;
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
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("cli-ping-tick:") {
            if let Ok(sid) = rest.parse::<u64>() {
                self.send_next_ping_probe(sid)?;
            }
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("cli-ping-timeout:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 2
                && let (Ok(sid), Ok(seq)) = (parts[0].parse::<u64>(), parts[1].parse::<u16>())
            {
                let timed_out = self
                    .ping_sessions
                    .get_mut(&sid)
                    .is_some_and(|s| s.in_flight.remove(&seq).is_some());
                if timed_out {
                    self.append_cli(device_id, format!("Request timeout for icmp_seq {seq}"));
                    self.finish_ping_if_done(sid);
                }
            }
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("cli-trace-timeout:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 2
                && let (Ok(sid), Ok(seq)) = (parts[0].parse::<u64>(), parts[1].parse::<u16>())
            {
                self.advance_traceroute(sid, seq, "*".to_string(), None, false, false)?;
            }
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("tcp-rto:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 2
                && let (Ok(cid), Ok(generation)) =
                    (parts[0].parse::<u64>(), parts[1].parse::<u64>())
            {
                self.on_tcp_rto_timer(cid, generation)?;
            }
            return Ok(());
        }
        if let Some(rest) = tag.strip_prefix("tcp-tw:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 2
                && let (Ok(cid), Ok(generation)) =
                    (parts[0].parse::<u64>(), parts[1].parse::<u64>())
            {
                self.on_tcp_time_wait_timer(cid, generation);
            }
            return Ok(());
        }
        if tag.starts_with("dhcp-") {
            self.on_dhcp_timer(device_id, tag);
        }
        Ok(())
    }

    fn forward_l2_ports(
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

    pub(crate) fn send_raw_eth(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        dst_mac: MacAddr,
        ethertype: EtherType,
        payload: Vec<u8>,
    ) -> Result<imperium_core::PacketId, NetError> {
        let Some(src_mac) = self
            .engine
            .topology()
            .device(src_device)
            .and_then(|d| d.interfaces.get(&src_iface))
            .map(|i| i.mac)
        else {
            return Err(NetError::Core(imperium_core::CoreError::UnknownInterface {
                device: src_device,
                interface: src_iface,
            }));
        };
        let link_id = self
            .engine
            .topology()
            .link_for_interface(src_device, src_iface)
            .ok_or(NetError::InterfaceUnlinked {
                device: src_device,
                interface: src_iface,
            })?;
        let wire = EthernetFrame {
            header: EthernetHeader {
                dst_mac,
                src_mac,
                ethertype,
            },
            payload,
        }
        .encode()?;
        let wire_len = wire.len() as u64;
        let id = self
            .engine
            .inject_packet(src_device, None, link_id, wire_len, 64, wire)?;
        Ok(id)
    }

    fn sync_mutation_state(&mut self, mutation: &TopologyMutation) {
        match mutation {
            TopologyMutation::AddDevice { device } => {
                if device.kind == DeviceKind::Switch {
                    self.switches
                        .insert(device.id, SwitchState::new(self.switch_config.clone()));
                }
                let dev_arp = self.arp_tables.entry(device.id).or_default();
                let rt = self.routing_tables.entry(device.id).or_default();
                for (&iface_id, iface) in &device.interfaces {
                    dev_arp.insert(iface_id, ArpTable::new(self.arp_config.clone()));
                    if let Some(cidr) = iface.ipv4 {
                        rt.add(cidr, None, iface_id, 0, RouteOrigin::Connected);
                        if let Some(gw) = iface.default_gateway
                            && let Ok(def) = "0.0.0.0/0".parse::<Ipv4Cidr>()
                        {
                            rt.add(def, Some(gw), iface_id, 1, RouteOrigin::Static);
                        }
                    }
                }
            }
            TopologyMutation::RemoveDevice { device_id } => {
                self.switches.remove(device_id);
                self.arp_tables.remove(device_id);
                self.routing_tables.remove(device_id);
            }
            _ => {}
        }
    }

    pub(crate) fn primary_ip(&self, device_id: DeviceId) -> Option<Ipv4Addr> {
        if let Some(cidr) = self
            .l4
            .assigned_leases
            .get(&device_id)
            .and_then(|m| m.values().next())
            .map(|(c, _)| c)
        {
            return Some(cidr.addr());
        }
        self.engine
            .topology()
            .device(device_id)?
            .interfaces
            .values()
            .find_map(|i| i.ipv4.map(Ipv4Cidr::addr))
    }

    pub(crate) fn iface_mac_and_cidr(
        &self,
        device_id: DeviceId,
        iface_id: InterfaceId,
    ) -> Option<(MacAddr, Ipv4Cidr)> {
        let iface = self
            .engine
            .topology()
            .device(device_id)?
            .interfaces
            .get(&iface_id)?;
        let cidr = self
            .l4
            .assigned_leases
            .get(&device_id)
            .and_then(|m| m.get(&iface_id))
            .map(|(c, _)| *c)
            .or(iface.ipv4)?;
        Some((iface.mac, cidr))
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

    pub(crate) fn append_cli(&mut self, device_id: DeviceId, line: String) {
        let buf = self.cli_output.entry(device_id).or_default();
        if buf.len() >= MAX_CLI_LINES_PER_DEVICE {
            buf.pop_front();
        }
        buf.push_back(line);
    }

    fn format_interfaces(&self, device_id: DeviceId) -> Vec<String> {
        let Some(dev) = self.engine.topology().device(device_id) else {
            return Vec::new();
        };
        dev.interfaces
            .values()
            .map(|i| {
                let ip = i
                    .ipv4
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "unassigned".to_string());
                let state = if i.admin_up { "UP" } else { "DOWN" };
                format!(
                    "{} ({}) state={state} mac={} ipv4={ip}",
                    i.name, i.id, i.mac
                )
            })
            .collect()
    }

    fn format_routing_table(&self, device_id: DeviceId) -> Vec<String> {
        let Some(rt) = self.routing_tables.get(&device_id) else {
            return vec!["(empty routing table)".to_string()];
        };
        if rt.entries().is_empty() {
            return vec!["(empty routing table)".to_string()];
        }
        rt.entries()
            .iter()
            .map(|e| {
                let nh = e
                    .next_hop
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "connected".to_string());
                format!(
                    "{} via {nh} dev {} metric {} ({:?})",
                    e.prefix, e.out_iface, e.metric, e.origin
                )
            })
            .collect()
    }

    fn format_arp(&self, device_id: DeviceId) -> Vec<String> {
        let Some(tables) = self.arp_tables.get(&device_id) else {
            return vec!["(empty ARP cache)".to_string()];
        };
        let mut lines = Vec::new();
        for (&iface_id, table) in tables {
            for (ip, entry) in table.entries() {
                lines.push(format!(
                    "{ip} -> {} dev {iface_id} expires={}",
                    entry.mac, entry.expires_at
                ));
            }
        }
        if lines.is_empty() {
            lines.push("(empty ARP cache)".to_string());
        }
        lines
    }

    fn format_mac_table(&self, device_id: DeviceId) -> Vec<String> {
        let Some(sw) = self.switches.get(&device_id) else {
            return vec!["(not a switch)".to_string()];
        };
        if sw.mac_table().is_empty() {
            return vec!["(empty MAC table)".to_string()];
        }
        sw.mac_table()
            .iter()
            .map(|(mac, entry)| {
                format!(
                    "{mac} -> {} expires={}",
                    entry.interface_id, entry.expires_at
                )
            })
            .collect()
    }
}
