//! Layer 4 (`UDP`, `TCP`) and application-layer (`DNS`, `DHCP`) handlers for [`NetworkSim`].

use crate::NetError;
use crate::network::{CliExecResult, NetworkSim};
use crate::protocols::dhcp::{
    DHCP_CLIENT_PORT, DHCP_SERVER_PORT, DhcpLease, DhcpMessageType, DhcpPacket, DhcpPoolConfig,
    DhcpServerState,
};
use crate::protocols::dns::{
    DNS_PORT, DnsClientCache, DnsMessage, DnsRcode, DnsServerState, normalize_domain,
};
use crate::protocols::ethernet::EtherType;
use crate::protocols::ipv4::{IpProtocol, Ipv4Header, Ipv4Packet};
use crate::protocols::tcp::{
    TcpConfig, TcpConnection, TcpFlags, TcpSegment, TcpState, UnackedSegment,
};
use crate::protocols::udp::UdpDatagram;
use crate::routing::table::RouteOrigin;
use imperium_core::{DeviceId, DropReason, InterfaceId, Ipv4Cidr, LinkId, MacAddr, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

const MAX_UDP_DELIVERED_PER_DEVICE: usize = 256;

/// Delivered UDP datagram retained for inspection.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReceivedUdpDatagram {
    /// Arrival virtual timestamp.
    pub received_at: SimTime,
    /// Sender IPv4 address.
    pub src_ip: Ipv4Addr,
    /// Sender UDP port.
    pub src_port: u16,
    /// Destination UDP port.
    pub dst_port: u16,
    /// Raw payload bytes.
    pub payload: Vec<u8>,
}

/// Active client DHCP transaction tracking.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PendingDhcpClient {
    pub(crate) device_id: DeviceId,
    pub(crate) iface_id: InterfaceId,
    pub(crate) xid: u32,
    pub(crate) client_mac: MacAddr,
}

/// Active DNS client query waiting for a UDP response.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct PendingDnsQuery {
    pub(crate) device_id: DeviceId,
    pub(crate) domain: String,
    pub(crate) server_ip: Ipv4Addr,
    pub(crate) verbose: bool,
}

/// Snapshot-safe container for all Phase 4 L4/App state attached to [`NetworkSim`].
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct L4State {
    pub(crate) udp_listeners: BTreeMap<DeviceId, BTreeMap<u16, bool>>,
    pub(crate) udp_received: BTreeMap<DeviceId, VecDeque<ReceivedUdpDatagram>>,
    pub(crate) tcp_listeners: BTreeMap<DeviceId, BTreeMap<u16, TcpConfig>>,
    pub(crate) tcp_connections: BTreeMap<u64, TcpConnection>,
    pub(crate) next_conn_id: u64,
    pub(crate) dns_servers: BTreeMap<DeviceId, DnsServerState>,
    pub(crate) client_dns_server: BTreeMap<DeviceId, Ipv4Addr>,
    pub(crate) dns_caches: BTreeMap<DeviceId, DnsClientCache>,
    pub(crate) pending_dns: BTreeMap<u16, PendingDnsQuery>,
    pub(crate) dns_queries_sent: u64,
    pub(crate) dhcp_servers: BTreeMap<DeviceId, DhcpServerState>,
    pub(crate) pending_dhcp: BTreeMap<u32, PendingDhcpClient>,
    pub(crate) assigned_leases: BTreeMap<DeviceId, BTreeMap<InterfaceId, (Ipv4Cidr, u32)>>,
}

impl L4State {
    pub(crate) fn new() -> Self {
        Self {
            next_conn_id: 1,
            ..Self::default()
        }
    }
}

impl NetworkSim {
    // -------------------------------------------------------------------------
    // UDP APIs
    // -------------------------------------------------------------------------

    /// Bind a virtual UDP listener on `(device_id, port)`.
    pub fn udp_bind(&mut self, device_id: DeviceId, port: u16) -> Result<(), NetError> {
        self.ensure_device_exists(device_id)?;
        self.l4
            .udp_listeners
            .entry(device_id)
            .or_default()
            .insert(port, true);
        Ok(())
    }

    /// Transmit a UDP datagram over simulated IPv4/ARP/Ethernet.
    pub fn send_udp(
        &mut self,
        src_device: DeviceId,
        src_port: u16,
        dst_ip: Ipv4Addr,
        dst_port: u16,
        payload: Vec<u8>,
    ) -> Result<(), NetError> {
        let src_ip = self
            .primary_ip(src_device)
            .ok_or(NetError::NoLocalIpv4Address(src_device))?;
        let dgram = UdpDatagram {
            src_port,
            dst_port,
            payload,
        };
        let ip_pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl: 64,
                protocol: IpProtocol::Udp,
                src_ip,
                dst_ip,
            },
            payload: dgram.encode()?,
        };
        self.send_ipv4_from_device(src_device, None, ip_pkt, self.engine.clock().now())
    }

    /// Borrow received UDP datagrams delivered to bound ports on `device_id`.
    pub fn received_udp(&self, device_id: DeviceId) -> Vec<ReceivedUdpDatagram> {
        self.l4
            .udp_received
            .get(&device_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn deliver_udp(
        &mut self,
        link_id: LinkId,
        device_id: DeviceId,
        iface_id: InterfaceId,
        packet_id: imperium_core::PacketId,
        src_ip: Ipv4Addr,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(dgram) = UdpDatagram::decode(payload) else {
            self.engine.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(device_id),
                DropReason::InvalidFrame,
            )?;
            return Ok(());
        };

        // Well-known virtual services: DHCP (67/68) and DNS (53).
        if dgram.dst_port == DHCP_SERVER_PORT && self.l4.dhcp_servers.contains_key(&device_id) {
            self.handle_dhcp_server_packet(device_id, iface_id, &dgram.payload)?;
            return Ok(());
        }
        if dgram.dst_port == DHCP_CLIENT_PORT {
            self.handle_dhcp_client_packet(device_id, iface_id, &dgram.payload)?;
            return Ok(());
        }
        if dgram.dst_port == DNS_PORT && self.l4.dns_servers.contains_key(&device_id) {
            self.handle_dns_server_query(device_id, src_ip, dgram.src_port, &dgram.payload)?;
            return Ok(());
        }
        if dgram.src_port == DNS_PORT {
            self.handle_dns_client_response(device_id, &dgram.payload);
            return Ok(());
        }

        let is_bound = self
            .l4
            .udp_listeners
            .get(&device_id)
            .is_some_and(|m| m.contains_key(&dgram.dst_port));
        if !is_bound {
            self.engine.record_packet_dropped(
                packet_id,
                Some(link_id),
                Some(device_id),
                DropReason::UnsupportedProtocol,
            )?;
            return Ok(());
        }

        let buf = self.l4.udp_received.entry(device_id).or_default();
        if buf.len() >= MAX_UDP_DELIVERED_PER_DEVICE {
            buf.pop_front();
        }
        buf.push_back(ReceivedUdpDatagram {
            received_at: self.engine.clock().now(),
            src_ip,
            src_port: dgram.src_port,
            dst_port: dgram.dst_port,
            payload: dgram.payload,
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // TCP APIs
    // -------------------------------------------------------------------------

    /// Open a passive TCP listener on `(device_id, port)`.
    pub fn tcp_listen(
        &mut self,
        device_id: DeviceId,
        port: u16,
        config: TcpConfig,
    ) -> Result<(), NetError> {
        self.ensure_device_exists(device_id)?;
        self.l4
            .tcp_listeners
            .entry(device_id)
            .or_default()
            .insert(port, config);
        Ok(())
    }

    /// Initiate a TCP 3-way handshake from `src_device` to `(remote_ip, remote_port)`.
    pub fn tcp_connect(
        &mut self,
        src_device: DeviceId,
        remote_ip: Ipv4Addr,
        remote_port: u16,
        config: TcpConfig,
    ) -> Result<u64, NetError> {
        let local_ip = self
            .primary_ip(src_device)
            .ok_or(NetError::NoLocalIpv4Address(src_device))?;
        let local_port = self.alloc_ephemeral_port(src_device);
        let iss = (self.engine.next_u64() & 0xffff_ffff) as u32;
        let conn_id = self.l4.next_conn_id;
        self.l4.next_conn_id += 1;

        let syn = TcpSegment {
            src_port: local_port,
            dst_port: remote_port,
            seq: iss,
            ack: 0,
            flags: TcpFlags {
                syn: true,
                ack: false,
                fin: false,
                rst: false,
            },
            window: config.rcv_window_bytes,
            payload: Vec::new(),
        };
        let rto_ns = config.initial_rto_ns;
        let init_cwnd = config.init_cwnd_bytes;
        let init_ssthresh = config.init_ssthresh_bytes;
        let init_win = config.rcv_window_bytes;

        self.l4.tcp_connections.insert(
            conn_id,
            TcpConnection {
                conn_id,
                device_id: src_device,
                local_ip,
                local_port,
                remote_ip,
                remote_port,
                state: TcpState::SynSent,
                config,
                snd_una: iss,
                snd_nxt: iss.wrapping_add(1),
                rcv_nxt: 0,
                peer_window: init_win,
                cwnd: init_cwnd,
                ssthresh: init_ssthresh,
                rto_ns,
                rto_generation: 1,
                time_wait_generation: 0,
                send_queue: VecDeque::new(),
                close_requested: false,
                unacked: VecDeque::from([UnackedSegment {
                    seg: syn.clone(),
                    seq_end: iss.wrapping_add(1),
                    retransmits: 0,
                }]),
                recv_buf: Vec::new(),
                retransmit_count: 0,
            },
        );
        self.send_tcp_segment(src_device, local_ip, remote_ip, syn)?;
        self.schedule_tcp_rto(src_device, conn_id, 1, rto_ns)?;
        Ok(conn_id)
    }

    /// Enqueue stream bytes for transmission on a TCP connection (may be called during `SynSent` or `Established`).
    pub fn tcp_send(&mut self, conn_id: u64, data: Vec<u8>) -> Result<(), NetError> {
        let state = {
            let conn = self
                .l4
                .tcp_connections
                .get_mut(&conn_id)
                .ok_or(NetError::UnknownTcpConnection(conn_id))?;
            if matches!(
                conn.state,
                TcpState::Closed
                    | TcpState::FinWait1
                    | TcpState::FinWait2
                    | TcpState::Closing
                    | TcpState::LastAck
                    | TcpState::TimeWait
            ) || conn.close_requested
            {
                return Err(NetError::InvalidTcpState(format!(
                    "cannot send in state {:?}",
                    conn.state
                )));
            }
            conn.send_queue.extend(data);
            conn.state
        };
        if matches!(state, TcpState::Established | TcpState::CloseWait) {
            self.tcp_flush_send(conn_id)?;
        }
        Ok(())
    }

    /// Initiate graceful FIN close on a TCP connection.
    pub fn tcp_close(&mut self, conn_id: u64) -> Result<(), NetError> {
        let Some(conn) = self.l4.tcp_connections.get_mut(&conn_id) else {
            return Err(NetError::UnknownTcpConnection(conn_id));
        };
        conn.close_requested = true;
        let state = conn.state;
        if matches!(state, TcpState::Established | TcpState::CloseWait) {
            self.tcp_flush_send(conn_id)?;
        } else if state == TcpState::SynSent {
            conn.state = TcpState::Closed;
            conn.unacked.clear();
            conn.send_queue.clear();
        }
        Ok(())
    }

    /// Borrow a TCP connection control block by ID.
    pub fn tcp_connection(&self, conn_id: u64) -> Option<&TcpConnection> {
        self.l4.tcp_connections.get(&conn_id)
    }

    /// Find a TCP connection bound to `(device_id, local_port)`.
    pub fn find_tcp_connection_on_port(
        &self,
        device_id: DeviceId,
        local_port: u16,
    ) -> Option<&TcpConnection> {
        self.l4
            .tcp_connections
            .values()
            .find(|c| c.device_id == device_id && c.local_port == local_port)
    }

    pub(crate) fn deliver_tcp(
        &mut self,
        device_id: DeviceId,
        dst_ip: Ipv4Addr,
        src_ip: Ipv4Addr,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(seg) = TcpSegment::decode(payload) else {
            return Ok(());
        };

        // Match existing connection 4-tuple first.
        let existing_id = self
            .l4
            .tcp_connections
            .iter()
            .find(|(_, c)| {
                c.device_id == device_id
                    && c.local_port == seg.dst_port
                    && c.remote_ip == src_ip
                    && c.remote_port == seg.src_port
                    && c.state != TcpState::Closed
            })
            .map(|(&id, _)| id);

        if let Some(cid) = existing_id {
            self.on_tcp_segment(cid, seg)?;
            return Ok(());
        }

        // Check passive listener for incoming SYN.
        if seg.flags.syn
            && !seg.flags.ack
            && !seg.flags.rst
            && let Some(cfg) = self
                .l4
                .tcp_listeners
                .get(&device_id)
                .and_then(|m| m.get(&seg.dst_port))
                .cloned()
        {
            let iss = (self.engine.next_u64() & 0xffff_ffff) as u32;
            let cid = self.l4.next_conn_id;
            self.l4.next_conn_id += 1;
            let rcv_nxt = seg.seq.wrapping_add(1);
            let syn_ack = TcpSegment {
                src_port: seg.dst_port,
                dst_port: seg.src_port,
                seq: iss,
                ack: rcv_nxt,
                flags: TcpFlags {
                    syn: true,
                    ack: true,
                    fin: false,
                    rst: false,
                },
                window: cfg.rcv_window_bytes,
                payload: Vec::new(),
            };
            let rto_ns = cfg.initial_rto_ns;
            let init_cwnd = cfg.init_cwnd_bytes;
            let init_ssthresh = cfg.init_ssthresh_bytes;
            self.l4.tcp_connections.insert(
                cid,
                TcpConnection {
                    conn_id: cid,
                    device_id,
                    local_ip: dst_ip,
                    local_port: seg.dst_port,
                    remote_ip: src_ip,
                    remote_port: seg.src_port,
                    state: TcpState::SynReceived,
                    config: cfg,
                    snd_una: iss,
                    snd_nxt: iss.wrapping_add(1),
                    rcv_nxt,
                    peer_window: seg.window,
                    cwnd: init_cwnd,
                    ssthresh: init_ssthresh,
                    rto_ns,
                    rto_generation: 1,
                    time_wait_generation: 0,
                    send_queue: VecDeque::new(),
                    close_requested: false,
                    unacked: VecDeque::from([UnackedSegment {
                        seg: syn_ack.clone(),
                        seq_end: iss.wrapping_add(1),
                        retransmits: 0,
                    }]),
                    recv_buf: Vec::new(),
                    retransmit_count: 0,
                },
            );
            self.send_tcp_segment(device_id, dst_ip, src_ip, syn_ack)?;
            self.schedule_tcp_rto(device_id, cid, 1, rto_ns)?;
            return Ok(());
        }

        // Closed port -> respond with RST unless incoming segment is already RST.
        if !seg.flags.rst {
            let rst = TcpSegment {
                src_port: seg.dst_port,
                dst_port: seg.src_port,
                seq: if seg.flags.ack { seg.ack } else { 0 },
                ack: seg.seq.wrapping_add(1),
                flags: TcpFlags {
                    syn: false,
                    ack: true,
                    fin: false,
                    rst: true,
                },
                window: 0,
                payload: Vec::new(),
            };
            self.send_tcp_segment(device_id, dst_ip, src_ip, rst)?;
        }
        Ok(())
    }

    fn on_tcp_segment(&mut self, cid: u64, seg: TcpSegment) -> Result<(), NetError> {
        let mut to_send: Vec<TcpSegment> = Vec::new();
        let mut need_flush = false;
        let mut schedule_rto: Option<(DeviceId, u64, u64)> = None;
        let mut schedule_tw: Option<(DeviceId, u64, u64)> = None;

        let meta = {
            let Some(conn) = self.l4.tcp_connections.get_mut(&cid) else {
                return Ok(());
            };
            if seg.flags.rst {
                conn.state = TcpState::Closed;
                conn.unacked.clear();
                conn.send_queue.clear();
                return Ok(());
            }

            conn.peer_window = seg.window;

            match conn.state {
                TcpState::SynSent => {
                    if seg.flags.syn && seg.flags.ack && seg.ack == conn.snd_nxt {
                        conn.snd_una = seg.ack;
                        conn.rcv_nxt = seg.seq.wrapping_add(1);
                        conn.unacked.clear();
                        conn.rto_generation += 1;
                        conn.rto_ns = conn.config.initial_rto_ns;
                        conn.state = TcpState::Established;
                        to_send.push(TcpSegment {
                            src_port: conn.local_port,
                            dst_port: conn.remote_port,
                            seq: conn.snd_nxt,
                            ack: conn.rcv_nxt,
                            flags: TcpFlags {
                                syn: false,
                                ack: true,
                                fin: false,
                                rst: false,
                            },
                            window: conn.config.rcv_window_bytes,
                            payload: Vec::new(),
                        });
                        need_flush = true;
                    }
                }
                TcpState::SynReceived => {
                    if seg.flags.syn && !seg.flags.ack {
                        // Duplicate SYN; re-send SYN+ACK if still buffered.
                        if let Some(first) = conn.unacked.front() {
                            to_send.push(first.seg.clone());
                        }
                    } else if seg.flags.ack && seg.ack == conn.snd_nxt {
                        conn.snd_una = seg.ack;
                        conn.unacked.clear();
                        conn.rto_generation += 1;
                        conn.rto_ns = conn.config.initial_rto_ns;
                        conn.state = TcpState::Established;
                        need_flush = true;
                        // Handle data piggybacked or arriving after a lost handshake ACK.
                        if !seg.payload.is_empty() && seg.seq == conn.rcv_nxt {
                            conn.recv_buf.extend_from_slice(&seg.payload);
                            conn.rcv_nxt = conn.rcv_nxt.wrapping_add(seg.payload.len() as u32);
                            to_send.push(Self::make_ack(conn));
                        }
                    }
                }
                TcpState::Established
                | TcpState::FinWait1
                | TcpState::FinWait2
                | TcpState::CloseWait
                | TcpState::Closing
                | TcpState::LastAck => {
                    if seg.flags.ack {
                        let prev_una = conn.snd_una;
                        let ack_val = seg.ack;
                        if seq_gt(ack_val, prev_una) && seq_le(ack_val, conn.snd_nxt) {
                            let acked_bytes = ack_val.wrapping_sub(prev_una);
                            conn.snd_una = ack_val;
                            while let Some(front) = conn.unacked.front() {
                                if seq_le(front.seq_end, ack_val) {
                                    conn.unacked.pop_front();
                                } else {
                                    break;
                                }
                            }
                            conn.rto_ns = conn.config.initial_rto_ns;
                            conn.rto_generation += 1;
                            if !conn.unacked.is_empty() {
                                schedule_rto =
                                    Some((conn.device_id, conn.rto_generation, conn.rto_ns));
                            }
                            if acked_bytes > 0 && conn.state == TcpState::Established {
                                let mss = conn.config.mss as u32;
                                if conn.cwnd < conn.ssthresh {
                                    conn.cwnd =
                                        conn.cwnd.saturating_add(mss).min(mss.saturating_mul(64));
                                } else {
                                    let inc = ((mss.saturating_mul(mss)) / conn.cwnd.max(1)).max(1);
                                    conn.cwnd =
                                        conn.cwnd.saturating_add(inc).min(mss.saturating_mul(64));
                                }
                            }
                            if conn.state == TcpState::FinWait1 && conn.unacked.is_empty() {
                                conn.state = TcpState::FinWait2;
                            } else if (conn.state == TcpState::LastAck
                                || conn.state == TcpState::Closing)
                                && conn.unacked.is_empty()
                            {
                                conn.state = TcpState::Closed;
                            }
                            need_flush = true;
                        }
                    }

                    // Duplicate SYN+ACK arrives when client's final handshake ACK was lost.
                    if seg.flags.syn && seg.flags.ack && conn.state == TcpState::Established {
                        to_send.push(Self::make_ack(conn));
                    }

                    // In-order payload delivery (out-of-order discarded & cumulatively re-ACKed).
                    if !seg.payload.is_empty() {
                        if seg.seq == conn.rcv_nxt {
                            conn.recv_buf.extend_from_slice(&seg.payload);
                            conn.rcv_nxt = conn.rcv_nxt.wrapping_add(seg.payload.len() as u32);
                        }
                        to_send.push(Self::make_ack(conn));
                    }

                    // FIN handling.
                    if seg.flags.fin {
                        let fin_seq = seg.seq.wrapping_add(seg.payload.len() as u32);
                        if fin_seq == conn.rcv_nxt {
                            conn.rcv_nxt = conn.rcv_nxt.wrapping_add(1);
                            to_send.push(Self::make_ack(conn));
                            match conn.state {
                                TcpState::Established => {
                                    conn.state = TcpState::CloseWait;
                                    // Simplified passive auto-close when server has no queued output.
                                    if conn.send_queue.is_empty() && conn.unacked.is_empty() {
                                        conn.close_requested = true;
                                        need_flush = true;
                                    }
                                }
                                TcpState::FinWait1 => {
                                    conn.state = TcpState::Closing;
                                }
                                TcpState::FinWait2 => {
                                    conn.state = TcpState::TimeWait;
                                    conn.time_wait_generation += 1;
                                    schedule_tw = Some((
                                        conn.device_id,
                                        conn.time_wait_generation,
                                        conn.config.time_wait_ns,
                                    ));
                                }
                                _ => {}
                            }
                        } else {
                            to_send.push(Self::make_ack(conn));
                        }
                    }
                }
                TcpState::TimeWait => {
                    if seg.flags.fin {
                        to_send.push(Self::make_ack(conn));
                    }
                }
                TcpState::Closed | TcpState::Listen => {}
            }

            (conn.device_id, conn.local_ip, conn.remote_ip)
        };

        for out in to_send {
            self.send_tcp_segment(meta.0, meta.1, meta.2, out)?;
        }
        if let Some((dev, generation, delay)) = schedule_rto {
            self.schedule_tcp_rto(dev, cid, generation, delay)?;
        }
        if let Some((dev, generation, delay)) = schedule_tw {
            self.schedule_tcp_time_wait(dev, cid, generation, delay)?;
        }
        if need_flush {
            self.tcp_flush_send(cid)?;
        }
        Ok(())
    }

    fn tcp_flush_send(&mut self, cid: u64) -> Result<(), NetError> {
        let mut to_send = Vec::new();
        let mut schedule_rto = None;
        let meta = {
            let Some(conn) = self.l4.tcp_connections.get_mut(&cid) else {
                return Ok(());
            };
            if !matches!(conn.state, TcpState::Established | TcpState::CloseWait) {
                return Ok(());
            }
            let mss = conn.config.mss.max(1);
            let was_empty = conn.unacked.is_empty();

            while !conn.send_queue.is_empty() {
                let effective = conn.effective_window();
                let flight = conn.bytes_in_flight();
                if flight >= effective {
                    break;
                }
                let avail = (effective - flight) as usize;
                let chunk_len = avail.min(mss).min(conn.send_queue.len());
                if chunk_len == 0 {
                    break;
                }
                let payload: Vec<u8> = conn.send_queue.drain(..chunk_len).collect();
                let seq = conn.snd_nxt;
                let seq_end = seq.wrapping_add(payload.len() as u32);
                conn.snd_nxt = seq_end;
                let seg = TcpSegment {
                    src_port: conn.local_port,
                    dst_port: conn.remote_port,
                    seq,
                    ack: conn.rcv_nxt,
                    flags: TcpFlags {
                        syn: false,
                        ack: true,
                        fin: false,
                        rst: false,
                    },
                    window: conn.config.rcv_window_bytes,
                    payload,
                };
                conn.unacked.push_back(UnackedSegment {
                    seg: seg.clone(),
                    seq_end,
                    retransmits: 0,
                });
                to_send.push(seg);
            }

            if conn.close_requested && conn.send_queue.is_empty() && conn.unacked.is_empty() {
                let seq = conn.snd_nxt;
                let seq_end = seq.wrapping_add(1);
                conn.snd_nxt = seq_end;
                let fin = TcpSegment {
                    src_port: conn.local_port,
                    dst_port: conn.remote_port,
                    seq,
                    ack: conn.rcv_nxt,
                    flags: TcpFlags {
                        syn: false,
                        ack: true,
                        fin: true,
                        rst: false,
                    },
                    window: conn.config.rcv_window_bytes,
                    payload: Vec::new(),
                };
                conn.unacked.push_back(UnackedSegment {
                    seg: fin.clone(),
                    seq_end,
                    retransmits: 0,
                });
                conn.state = if conn.state == TcpState::CloseWait {
                    TcpState::LastAck
                } else {
                    TcpState::FinWait1
                };
                to_send.push(fin);
            }

            if was_empty && !conn.unacked.is_empty() {
                conn.rto_generation += 1;
                schedule_rto = Some((conn.device_id, conn.rto_generation, conn.rto_ns));
            }
            (conn.device_id, conn.local_ip, conn.remote_ip)
        };

        for seg in to_send {
            self.send_tcp_segment(meta.0, meta.1, meta.2, seg)?;
        }
        if let Some((dev, generation, delay)) = schedule_rto {
            self.schedule_tcp_rto(dev, cid, generation, delay)?;
        }
        Ok(())
    }

    pub(crate) fn on_tcp_rto_timer(&mut self, cid: u64, generation: u64) -> Result<(), NetError> {
        let retransmit = {
            let Some(conn) = self.l4.tcp_connections.get_mut(&cid) else {
                return Ok(());
            };
            if conn.state == TcpState::Closed
                || conn.rto_generation != generation
                || conn.unacked.is_empty()
            {
                return Ok(());
            }
            let flight = conn.bytes_in_flight();
            let mss = conn.config.mss as u32;
            conn.ssthresh = (flight / 2).max(mss.saturating_mul(2));
            conn.cwnd = mss;
            conn.rto_ns = conn.rto_ns.saturating_mul(2).min(conn.config.max_rto_ns);

            let Some(oldest) = conn.unacked.front_mut() else {
                return Ok(());
            };
            if oldest.retransmits >= conn.config.max_retransmits {
                conn.state = TcpState::Closed;
                conn.unacked.clear();
                conn.send_queue.clear();
                return Ok(());
            }
            oldest.retransmits += 1;
            conn.retransmit_count += 1;
            conn.rto_generation += 1;
            (
                conn.device_id,
                conn.local_ip,
                conn.remote_ip,
                oldest.seg.clone(),
                conn.rto_generation,
                conn.rto_ns,
            )
        };
        self.send_tcp_segment(retransmit.0, retransmit.1, retransmit.2, retransmit.3)?;
        self.schedule_tcp_rto(retransmit.0, cid, retransmit.4, retransmit.5)?;
        Ok(())
    }

    pub(crate) fn on_tcp_time_wait_timer(&mut self, cid: u64, generation: u64) {
        if let Some(conn) = self.l4.tcp_connections.get_mut(&cid)
            && conn.state == TcpState::TimeWait
            && conn.time_wait_generation == generation
        {
            conn.state = TcpState::Closed;
        }
    }

    fn make_ack(conn: &TcpConnection) -> TcpSegment {
        TcpSegment {
            src_port: conn.local_port,
            dst_port: conn.remote_port,
            seq: conn.snd_nxt,
            ack: conn.rcv_nxt,
            flags: TcpFlags {
                syn: false,
                ack: true,
                fin: false,
                rst: false,
            },
            window: conn.config.rcv_window_bytes,
            payload: Vec::new(),
        }
    }

    fn send_tcp_segment(
        &mut self,
        device_id: DeviceId,
        src_ip: Ipv4Addr,
        dst_ip: Ipv4Addr,
        seg: TcpSegment,
    ) -> Result<(), NetError> {
        let pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl: 64,
                protocol: IpProtocol::Tcp,
                src_ip,
                dst_ip,
            },
            payload: seg.encode()?,
        };
        self.send_ipv4_from_device(device_id, None, pkt, self.engine.clock().now())
    }

    fn schedule_tcp_rto(
        &mut self,
        device_id: DeviceId,
        cid: u64,
        generation: u64,
        delay_ns: u64,
    ) -> Result<(), NetError> {
        let at = self
            .engine
            .clock()
            .now()
            .checked_add_ns(delay_ns)
            .map_err(NetError::Core)?;
        let _ = self.engine.schedule_control_timer(
            at,
            device_id,
            format!("tcp-rto:{cid}:{generation}"),
        )?;
        Ok(())
    }

    fn schedule_tcp_time_wait(
        &mut self,
        device_id: DeviceId,
        cid: u64,
        generation: u64,
        delay_ns: u64,
    ) -> Result<(), NetError> {
        let at = self
            .engine
            .clock()
            .now()
            .checked_add_ns(delay_ns)
            .map_err(NetError::Core)?;
        let _ = self.engine.schedule_control_timer(
            at,
            device_id,
            format!("tcp-tw:{cid}:{generation}"),
        )?;
        Ok(())
    }

    fn alloc_ephemeral_port(&mut self, device_id: DeviceId) -> u16 {
        let base = 49_152u16;
        let span = 16_384u64;
        for _ in 0..64 {
            let candidate = base + (self.engine.next_u64() % span) as u16;
            let used = self.l4.tcp_connections.values().any(|c| {
                c.device_id == device_id && c.local_port == candidate && c.state != TcpState::Closed
            });
            if !used {
                return candidate;
            }
        }
        base
    }

    // -------------------------------------------------------------------------
    // DNS APIs
    // -------------------------------------------------------------------------

    /// Enable or disable a virtual DNS server on `device_id`.
    pub fn configure_dns_server(
        &mut self,
        device_id: DeviceId,
        enabled: bool,
    ) -> Result<(), NetError> {
        self.ensure_device_exists(device_id)?;
        let entry = self
            .l4
            .dns_servers
            .entry(device_id)
            .or_insert_with(|| DnsServerState::new(enabled));
        entry.enabled = enabled;
        Ok(())
    }

    /// Add an `A` record to a virtual DNS server.
    pub fn add_dns_record(
        &mut self,
        server_device: DeviceId,
        domain: &str,
        ip: Ipv4Addr,
        ttl_secs: u32,
    ) -> Result<(), NetError> {
        self.ensure_device_exists(server_device)?;
        let normalized = normalize_domain(domain)?;
        self.l4
            .dns_servers
            .entry(server_device)
            .or_insert_with(|| DnsServerState::new(true))
            .records
            .insert(normalized, (ip, ttl_secs));
        Ok(())
    }

    /// Configure a client device's default virtual DNS server IPv4 address.
    pub fn set_client_dns_server(
        &mut self,
        device_id: DeviceId,
        server_ip: Ipv4Addr,
    ) -> Result<(), NetError> {
        self.ensure_device_exists(device_id)?;
        self.l4.client_dns_server.insert(device_id, server_ip);
        Ok(())
    }

    /// Total DNS queries transmitted over the simulated wire.
    pub const fn dns_queries_sent(&self) -> u64 {
        self.l4.dns_queries_sent
    }

    /// Total TCP RTO retransmissions recorded across all tracked connections.
    pub fn total_tcp_retransmits(&self) -> u64 {
        self.l4
            .tcp_connections
            .values()
            .map(TcpConnection::retransmit_count)
            .sum()
    }

    pub(crate) fn exec_dns_cli(
        &mut self,
        device_id: DeviceId,
        domain: String,
        server: Option<Ipv4Addr>,
        verbose: bool,
    ) -> Result<CliExecResult, NetError> {
        let now = self.engine.clock().now();
        let norm = normalize_domain(&domain)?;
        if let Some(ip) = self
            .l4
            .dns_caches
            .entry(device_id)
            .or_default()
            .lookup(&norm, now)
        {
            let line = if verbose {
                format!(";; ANSWER SECTION (cached): {norm} IN A {ip}")
            } else {
                format!("Name: {norm} Address: {ip} (cached)")
            };
            self.append_cli(device_id, line.clone());
            return Ok(CliExecResult {
                lines: vec![line],
                pending: false,
            });
        }
        let server_ip = server
            .or_else(|| self.l4.client_dns_server.get(&device_id).copied())
            .ok_or(NetError::NoDnsServer(device_id))?;
        let txid = (self.engine.next_u64() & 0xffff) as u16;
        let query = DnsMessage {
            id: txid,
            is_response: false,
            query_name: norm.clone(),
            rcode: DnsRcode::NoError,
            answer_ip: None,
            ttl_secs: 0,
        };
        let wire = query.encode()?;
        self.l4.pending_dns.insert(
            txid,
            PendingDnsQuery {
                device_id,
                domain: norm.clone(),
                server_ip,
                verbose,
            },
        );
        self.l4.dns_queries_sent += 1;
        let src_port = 53_000 + (self.engine.next_u64() % 1_000) as u16;
        self.send_udp(device_id, src_port, server_ip, DNS_PORT, wire)?;
        let line = format!("Querying virtual DNS {server_ip} for {norm}...");
        self.append_cli(device_id, line.clone());
        Ok(CliExecResult {
            lines: vec![line],
            pending: true,
        })
    }

    fn handle_dns_server_query(
        &mut self,
        server_device: DeviceId,
        src_ip: Ipv4Addr,
        src_port: u16,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(query) = DnsMessage::decode(payload) else {
            return Ok(());
        };
        if query.is_response {
            return Ok(());
        }
        let Some(server) = self.l4.dns_servers.get(&server_device) else {
            return Ok(());
        };
        let resp = server.resolve(&query);
        self.send_udp(server_device, DNS_PORT, src_ip, src_port, resp.encode()?)
    }

    fn handle_dns_client_response(&mut self, device_id: DeviceId, payload: &[u8]) {
        let Ok(resp) = DnsMessage::decode(payload) else {
            return;
        };
        if !resp.is_response {
            return;
        }
        let Some(pending) = self.l4.pending_dns.remove(&resp.id) else {
            return;
        };
        if pending.device_id != device_id {
            return;
        }
        let now = self.engine.clock().now();
        let line = match (resp.rcode, resp.answer_ip) {
            (DnsRcode::NoError, Some(ip)) => {
                self.l4.dns_caches.entry(device_id).or_default().insert(
                    &pending.domain,
                    ip,
                    resp.ttl_secs,
                    now,
                );
                if pending.verbose {
                    format!(
                        ";; ANSWER SECTION (@{}): {} {} IN A {ip}",
                        pending.server_ip, pending.domain, resp.ttl_secs
                    )
                } else {
                    format!(
                        "Name: {} Address: {ip} (ttl={}s)",
                        pending.domain, resp.ttl_secs
                    )
                }
            }
            (DnsRcode::NxDomain, _) => format!("** server can't find {}: NXDOMAIN", pending.domain),
            _ => format!("** server failure resolving {}", pending.domain),
        };
        self.append_cli(device_id, line);
    }

    // -------------------------------------------------------------------------
    // DHCP APIs
    // -------------------------------------------------------------------------

    /// Configure a virtual DHCP server pool on `device_id`.
    pub fn configure_dhcp_server(
        &mut self,
        device_id: DeviceId,
        pool: DhcpPoolConfig,
    ) -> Result<(), NetError> {
        self.ensure_device_exists(device_id)?;
        let state = DhcpServerState::new(pool)?;
        self.l4.dhcp_servers.insert(device_id, state);
        Ok(())
    }

    /// Trigger a DHCP DORA discovery exchange from `(device_id, iface_id)`.
    pub fn dhcp_discover(
        &mut self,
        device_id: DeviceId,
        iface_id: InterfaceId,
    ) -> Result<(), NetError> {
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
        let client_mac = iface.mac;
        let xid = (self.engine.next_u64() & 0xffff_ffff) as u32;
        self.l4.pending_dhcp.insert(
            xid,
            PendingDhcpClient {
                device_id,
                iface_id,
                xid,
                client_mac,
            },
        );
        let discover = DhcpPacket {
            msg_type: DhcpMessageType::Discover,
            xid,
            client_mac,
            offered_ip: None,
            server_ip: None,
            prefix_len: 0,
            gateway: None,
            dns_server: None,
            lease_secs: 0,
        };
        self.send_dhcp_broadcast(
            device_id,
            iface_id,
            client_mac,
            Ipv4Addr::UNSPECIFIED,
            DHCP_CLIENT_PORT,
            DHCP_SERVER_PORT,
            discover,
        )
    }

    /// Return the active DHCP-assigned IPv4 address for `(device_id, iface_id)`, if any.
    pub fn assigned_ipv4(&self, device_id: DeviceId, iface_id: InterfaceId) -> Option<Ipv4Addr> {
        if let Some((cidr, _)) = self
            .l4
            .assigned_leases
            .get(&device_id)
            .and_then(|m| m.get(&iface_id))
        {
            return Some(cidr.addr());
        }
        self.engine
            .topology()
            .device(device_id)
            .and_then(|d| d.interfaces.get(&iface_id))
            .and_then(|i| i.ipv4.map(Ipv4Cidr::addr))
    }

    /// Return active (non-expired) DHCP leases held by `server_device`.
    pub fn dhcp_leases(&self, server_device: DeviceId) -> Vec<DhcpLease> {
        let now = self.engine.clock().now();
        self.l4
            .dhcp_servers
            .get(&server_device)
            .map(|s| {
                s.leases
                    .values()
                    .filter(|l| now < l.expires_at)
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn handle_dhcp_server_packet(
        &mut self,
        server_device: DeviceId,
        iface_id: InterfaceId,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(pkt) = DhcpPacket::decode(payload) else {
            return Ok(());
        };
        let Some((server_mac, server_cidr)) = self.iface_mac_and_cidr(server_device, iface_id)
        else {
            return Ok(());
        };
        let server_ip = server_cidr.addr();
        let now = self.engine.clock().now();

        match pkt.msg_type {
            DhcpMessageType::Discover => {
                let offer = {
                    let Some(srv) = self.l4.dhcp_servers.get_mut(&server_device) else {
                        return Ok(());
                    };
                    srv.allocate_offer(pkt.client_mac, now)
                        .map(|ip| DhcpPacket {
                            msg_type: DhcpMessageType::Offer,
                            xid: pkt.xid,
                            client_mac: pkt.client_mac,
                            offered_ip: Some(ip),
                            server_ip: Some(server_ip),
                            prefix_len: srv.pool.subnet.prefix_len(),
                            gateway: srv.pool.gateway,
                            dns_server: srv.pool.dns_server,
                            lease_secs: srv.pool.lease_secs,
                        })
                };
                if let Some(offer_pkt) = offer {
                    self.send_dhcp_broadcast(
                        server_device,
                        iface_id,
                        server_mac,
                        server_ip,
                        DHCP_SERVER_PORT,
                        DHCP_CLIENT_PORT,
                        offer_pkt,
                    )?;
                }
            }
            DhcpMessageType::Request => {
                let Some(req_ip) = pkt.offered_ip else {
                    return Ok(());
                };
                let (reply, expire_at) = {
                    let Some(srv) = self.l4.dhcp_servers.get_mut(&server_device) else {
                        return Ok(());
                    };
                    match srv.commit_lease(req_ip, pkt.client_mac, pkt.xid, now) {
                        Some(lease) => (
                            DhcpPacket {
                                msg_type: DhcpMessageType::Ack,
                                xid: pkt.xid,
                                client_mac: pkt.client_mac,
                                offered_ip: Some(lease.ip),
                                server_ip: Some(server_ip),
                                prefix_len: srv.pool.subnet.prefix_len(),
                                gateway: srv.pool.gateway,
                                dns_server: srv.pool.dns_server,
                                lease_secs: srv.pool.lease_secs,
                            },
                            Some(lease.expires_at),
                        ),
                        None => (
                            DhcpPacket {
                                msg_type: DhcpMessageType::Nak,
                                xid: pkt.xid,
                                client_mac: pkt.client_mac,
                                offered_ip: None,
                                server_ip: Some(server_ip),
                                prefix_len: 0,
                                gateway: None,
                                dns_server: None,
                                lease_secs: 0,
                            },
                            None,
                        ),
                    }
                };
                self.send_dhcp_broadcast(
                    server_device,
                    iface_id,
                    server_mac,
                    server_ip,
                    DHCP_SERVER_PORT,
                    DHCP_CLIENT_PORT,
                    reply,
                )?;
                if let Some(at) = expire_at {
                    let _ = self.engine.schedule_control_timer(
                        at,
                        server_device,
                        format!("dhcp-srv-expire:{req_ip}:{}", pkt.xid),
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_dhcp_client_packet(
        &mut self,
        device_id: DeviceId,
        iface_id: InterfaceId,
        payload: &[u8],
    ) -> Result<(), NetError> {
        let Ok(pkt) = DhcpPacket::decode(payload) else {
            return Ok(());
        };
        let Some(pending) = self.l4.pending_dhcp.get(&pkt.xid).cloned() else {
            return Ok(());
        };
        if pending.device_id != device_id
            || pending.iface_id != iface_id
            || pending.client_mac != pkt.client_mac
        {
            return Ok(());
        }
        match pkt.msg_type {
            DhcpMessageType::Offer => {
                let req = DhcpPacket {
                    msg_type: DhcpMessageType::Request,
                    xid: pkt.xid,
                    client_mac: pending.client_mac,
                    offered_ip: pkt.offered_ip,
                    server_ip: pkt.server_ip,
                    prefix_len: pkt.prefix_len,
                    gateway: pkt.gateway,
                    dns_server: pkt.dns_server,
                    lease_secs: pkt.lease_secs,
                };
                self.send_dhcp_broadcast(
                    device_id,
                    iface_id,
                    pending.client_mac,
                    Ipv4Addr::UNSPECIFIED,
                    DHCP_CLIENT_PORT,
                    DHCP_SERVER_PORT,
                    req,
                )?;
            }
            DhcpMessageType::Ack => {
                self.l4.pending_dhcp.remove(&pkt.xid);
                if let Some(ip) = pkt.offered_ip
                    && let Ok(cidr) = Ipv4Cidr::new(ip, pkt.prefix_len)
                {
                    self.l4
                        .assigned_leases
                        .entry(device_id)
                        .or_default()
                        .insert(iface_id, (cidr, pkt.xid));
                    let rt = self.routing_tables.entry(device_id).or_default();
                    rt.add(cidr, None, iface_id, 0, RouteOrigin::Connected);
                    if let Some(gw) = pkt.gateway
                        && let Ok(def) = "0.0.0.0/0".parse::<Ipv4Cidr>()
                    {
                        rt.add(def, Some(gw), iface_id, 1, RouteOrigin::Static);
                    }
                    if let Some(dns) = pkt.dns_server {
                        self.l4.client_dns_server.insert(device_id, dns);
                    }
                    let exp = self
                        .engine
                        .clock()
                        .now()
                        .checked_add_ns(SimTime::from_secs(pkt.lease_secs as u64).as_nanos())
                        .map_err(NetError::Core)?;
                    let _ = self.engine.schedule_control_timer(
                        exp,
                        device_id,
                        format!("dhcp-cli-expire:{}:{}", iface_id.0, pkt.xid),
                    )?;
                }
            }
            DhcpMessageType::Nak => {
                self.l4.pending_dhcp.remove(&pkt.xid);
            }
            _ => {}
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn send_dhcp_broadcast(
        &mut self,
        src_device: DeviceId,
        src_iface: InterfaceId,
        _src_mac: MacAddr,
        src_ip: Ipv4Addr,
        src_port: u16,
        dst_port: u16,
        dhcp: DhcpPacket,
    ) -> Result<(), NetError> {
        let udp = UdpDatagram {
            src_port,
            dst_port,
            payload: dhcp.encode()?.to_vec(),
        };
        let ip_pkt = Ipv4Packet {
            header: Ipv4Header {
                ttl: 64,
                protocol: IpProtocol::Udp,
                src_ip,
                dst_ip: Ipv4Addr::BROADCAST,
            },
            payload: udp.encode()?,
        };
        let _ = self.send_raw_eth(
            src_device,
            src_iface,
            MacAddr::BROADCAST,
            EtherType::Ipv4,
            ip_pkt.encode()?,
        )?;
        Ok(())
    }

    pub(crate) fn on_dhcp_timer(&mut self, device_id: DeviceId, tag: &str) {
        let now = self.engine.clock().now();
        if tag.starts_with("dhcp-srv-expire:") {
            if let Some(srv) = self.l4.dhcp_servers.get_mut(&device_id) {
                srv.evict_expired(now);
            }
        } else if let Some(rest) = tag.strip_prefix("dhcp-cli-expire:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 2
                && let (Ok(if_raw), Ok(xid)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
            {
                let iface_id = InterfaceId(if_raw);
                let match_xid = self
                    .l4
                    .assigned_leases
                    .get(&device_id)
                    .and_then(|m| m.get(&iface_id))
                    .is_some_and(|(_, active_xid)| *active_xid == xid);
                if match_xid && let Some(m) = self.l4.assigned_leases.get_mut(&device_id) {
                    m.remove(&iface_id);
                }
            }
        }
    }

    pub(crate) fn format_netstat(&self, device_id: DeviceId) -> Vec<String> {
        let mut lines =
            vec!["Proto  Local                    Remote                   State".to_string()];
        if let Some(ports) = self.l4.udp_listeners.get(&device_id) {
            for &port in ports.keys() {
                lines.push(format!(
                    "UDP    *:{port:<22} *:*                      LISTEN"
                ));
            }
        }
        if let Some(ports) = self.l4.tcp_listeners.get(&device_id) {
            for &port in ports.keys() {
                lines.push(format!(
                    "TCP    *:{port:<22} *:*                      LISTEN"
                ));
            }
        }
        for conn in self
            .l4
            .tcp_connections
            .values()
            .filter(|c| c.device_id == device_id)
        {
            let local = format!("{}:{}", conn.local_ip, conn.local_port);
            let remote = format!("{}:{}", conn.remote_ip, conn.remote_port);
            lines.push(format!("TCP    {local:<24} {remote:<24} {:?}", conn.state));
        }
        lines
    }

    fn ensure_device_exists(&self, device_id: DeviceId) -> Result<(), NetError> {
        if self.engine.topology().device(device_id).is_none() {
            return Err(NetError::Core(imperium_core::CoreError::UnknownDevice(
                device_id,
            )));
        }
        Ok(())
    }
}

fn seq_gt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

fn seq_le(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) <= 0
}
