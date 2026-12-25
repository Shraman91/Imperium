//! Dynamic Address Resolution Protocol (ARP) packet model, cache, aging, and bounded hold queue.
//!
//! # Simulated Behavior
//! - 28-byte Ethernet/IPv4 ARP Request and Reply wire encoding/decoding with validation.
//! - Per-interface `BTreeMap` ARP cache with `SimTime` TTL expiration and deterministic eviction.
//! - Bounded per-IP hold queue for frames awaiting ARP resolution; flushes FIFO on Reply/Request
//!   learning, retries up to `max_retries` on virtual-clock timers, and reports `QueueFull` or
//!   `ArpTimeout` drops explicitly.
//!
//! # Educational Simplifications (Not Full RFC 826)
//! - Does not implement gratuitous ARP, proxy ARP, ARP probe conflict detection (RFC 5227),
//!   or ARP spoofing defenses.

use crate::NetError;
use crate::protocols::ethernet::EtherType;
use imperium_core::{MacAddr, PacketId, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

/// Fixed wire length of an Ethernet/IPv4 ARP packet in bytes.
pub const ARP_WIRE_LEN: usize = 28;
const HTYPE_ETHERNET: u16 = 1;
const PTYPE_IPV4: u16 = 0x0800;
const HLEN_MAC: u8 = 6;
const PLEN_IPV4: u8 = 4;

/// ARP operation code.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum ArpOperation {
    /// ARP Request (`oper = 1`).
    Request,
    /// ARP Reply (`oper = 2`).
    Reply,
}

impl ArpOperation {
    /// Wire opcode value.
    pub const fn to_u16(self) -> u16 {
        match self {
            Self::Request => 1,
            Self::Reply => 2,
        }
    }

    /// Decode wire opcode value.
    pub const fn from_u16(val: u16) -> Option<Self> {
        match val {
            1 => Some(Self::Request),
            2 => Some(Self::Reply),
            _ => None,
        }
    }
}

/// Ethernet/IPv4 ARP payload (28 bytes on wire).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArpPacket {
    /// Request or Reply operation.
    pub op: ArpOperation,
    /// Sender hardware (MAC) address.
    pub sender_mac: MacAddr,
    /// Sender protocol (IPv4) address.
    pub sender_ip: Ipv4Addr,
    /// Target hardware (MAC) address (`00:00:00:00:00:00` in Requests).
    pub target_mac: MacAddr,
    /// Target protocol (IPv4) address.
    pub target_ip: Ipv4Addr,
}

impl ArpPacket {
    /// Encode to canonical 28-byte big-endian ARP wire format.
    pub fn encode(&self) -> [u8; ARP_WIRE_LEN] {
        let mut out = [0u8; ARP_WIRE_LEN];
        out[0..2].copy_from_slice(&HTYPE_ETHERNET.to_be_bytes());
        out[2..4].copy_from_slice(&PTYPE_IPV4.to_be_bytes());
        out[4] = HLEN_MAC;
        out[5] = PLEN_IPV4;
        out[6..8].copy_from_slice(&self.op.to_u16().to_be_bytes());
        out[8..14].copy_from_slice(&self.sender_mac.octets());
        out[14..18].copy_from_slice(&self.sender_ip.octets());
        out[18..24].copy_from_slice(&self.target_mac.octets());
        out[24..28].copy_from_slice(&self.target_ip.octets());
        out
    }

    /// Decode and strictly validate a 28-byte Ethernet/IPv4 ARP payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() != ARP_WIRE_LEN {
            return Err(NetError::InvalidArpPacket(format!(
                "expected {ARP_WIRE_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let htype = u16::from_be_bytes([bytes[0], bytes[1]]);
        let ptype = u16::from_be_bytes([bytes[2], bytes[3]]);
        if htype != HTYPE_ETHERNET || ptype != PTYPE_IPV4 {
            return Err(NetError::InvalidArpPacket(format!(
                "unsupported htype={htype:#x} ptype={ptype:#x}"
            )));
        }
        if bytes[4] != HLEN_MAC || bytes[5] != PLEN_IPV4 {
            return Err(NetError::InvalidArpPacket(format!(
                "unsupported hlen={} plen={}",
                bytes[4], bytes[5]
            )));
        }
        let op_raw = u16::from_be_bytes([bytes[6], bytes[7]]);
        let op = ArpOperation::from_u16(op_raw)
            .ok_or_else(|| NetError::InvalidArpPacket(format!("invalid opcode {op_raw}")))?;
        let sender_mac = MacAddr::new([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13],
        ]);
        let sender_ip = Ipv4Addr::new(bytes[14], bytes[15], bytes[16], bytes[17]);
        let target_mac = MacAddr::new([
            bytes[18], bytes[19], bytes[20], bytes[21], bytes[22], bytes[23],
        ]);
        let target_ip = Ipv4Addr::new(bytes[24], bytes[25], bytes[26], bytes[27]);
        Ok(Self {
            op,
            sender_mac,
            sender_ip,
            target_mac,
            target_ip,
        })
    }
}

/// Configuration governing per-interface ARP caching, retries, and hold queues.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArpConfig {
    /// Entry lifetime in virtual nanoseconds before expiration.
    pub cache_ttl_ns: u64,
    /// Interval between ARP Request retries in virtual nanoseconds.
    pub retry_interval_ns: u64,
    /// Maximum retries after the initial ARP Request before timing out held frames.
    pub max_retries: u8,
    /// Hard cap on learned ARP cache entries per interface.
    pub max_cache_entries: usize,
    /// Hard cap on frames buffered per unresolved target IP.
    pub max_hold_per_ip: usize,
}

impl Default for ArpConfig {
    fn default() -> Self {
        Self {
            cache_ttl_ns: SimTime::from_secs(60).as_nanos(),
            retry_interval_ns: SimTime::from_secs(1).as_nanos(),
            max_retries: 3,
            max_cache_entries: 256,
            max_hold_per_ip: 8,
        }
    }
}

/// Learned ARP mapping with virtual-time timestamps.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArpEntry {
    /// Resolved station MAC address.
    pub mac: MacAddr,
    /// Timestamp when entry was last learned or refreshed.
    pub learned_at: SimTime,
    /// Expiration virtual timestamp (`now >= expires_at` is expired).
    pub expires_at: SimTime,
}

/// Frame buffered while awaiting ARP resolution for `target_ip`.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldFrame {
    /// Already-allocated tracking ID for lifecycle/drop events.
    pub packet_id: PacketId,
    /// Encapsulated protocol EtherType.
    pub ethertype: EtherType,
    /// Payload bytes (e.g. IPv4 packet bytes).
    pub payload: Vec<u8>,
    /// Original virtual creation timestamp.
    pub created_at: SimTime,
}

/// Pending resolution state for a single unresolved target IP.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct PendingResolution {
    /// Monotonic generation token invalidating stale retry timers.
    pub generation: u64,
    /// Number of retries already sent (excluding initial request).
    pub retries_sent: u8,
    /// FIFO queue of frames waiting on this IP.
    pub queue: VecDeque<HeldFrame>,
}

/// Result of queueing a frame when ARP misses.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ArpEnqueueOutcome {
    /// Frame queued and caller must emit the initial ARP Request + retry timer.
    StartResolution {
        /// Generation ID to embed in retry timer tag.
        generation: u64,
    },
    /// Frame appended to an existing in-flight resolution.
    JoinedPending,
    /// Per-IP hold queue was already at capacity.
    HoldQueueFull,
}

/// Result of handling a scheduled ARP retry timer.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ArpRetryOutcome {
    /// Timer belonged to a completed or superseded generation.
    Stale,
    /// Caller should re-broadcast ARP Request and reschedule timer.
    Retry {
        /// Generation ID for the next timer.
        generation: u64,
    },
    /// Retries exhausted; caller must record `DropReason::ArpTimeout` for each frame.
    TimedOut(Vec<HeldFrame>),
}

/// Per-interface deterministic ARP cache and hold-queue manager.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArpTable {
    config: ArpConfig,
    entries: BTreeMap<Ipv4Addr, ArpEntry>,
    pending: BTreeMap<Ipv4Addr, PendingResolution>,
    next_generation: u64,
}

impl ArpTable {
    /// Create an empty ARP table using `config`.
    pub fn new(config: ArpConfig) -> Self {
        Self {
            config,
            entries: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_generation: 1,
        }
    }

    /// Borrow all currently stored cache entries (ascending IPv4 order).
    pub const fn entries(&self) -> &BTreeMap<Ipv4Addr, ArpEntry> {
        &self.entries
    }

    /// Borrow active configuration.
    pub const fn config(&self) -> &ArpConfig {
        &self.config
    }

    /// Number of currently held frames across all unresolved target IPs.
    pub fn held_count(&self) -> usize {
        self.pending.values().map(|p| p.queue.len()).sum()
    }

    /// Evict all cache entries expired at virtual timestamp `now`.
    pub fn evict_expired(&mut self, now: SimTime) {
        self.entries.retain(|_, entry| now < entry.expires_at);
    }

    /// Look up a live (non-expired) MAC mapping for `ip`, evicting if expired.
    pub fn lookup(&mut self, ip: Ipv4Addr, now: SimTime) -> Option<MacAddr> {
        self.evict_expired(now);
        self.entries.get(&ip).map(|e| e.mac)
    }

    /// Insert or refresh a learned `(ip -> mac)` mapping and flush any held frames FIFO.
    pub fn insert_learned(&mut self, ip: Ipv4Addr, mac: MacAddr, now: SimTime) -> Vec<HeldFrame> {
        self.evict_expired(now);
        if !self.entries.contains_key(&ip)
            && self.entries.len() >= self.config.max_cache_entries
            && let Some(evict_ip) = self
                .entries
                .iter()
                .min_by_key(|(addr, entry)| (entry.learned_at, **addr))
                .map(|(addr, _)| *addr)
        {
            self.entries.remove(&evict_ip);
        }
        let expires_at = SimTime(now.as_nanos().saturating_add(self.config.cache_ttl_ns));
        self.entries.insert(
            ip,
            ArpEntry {
                mac,
                learned_at: now,
                expires_at,
            },
        );
        self.pending
            .remove(&ip)
            .map(|p| p.queue.into_iter().collect())
            .unwrap_or_default()
    }

    /// Enqueue a frame while awaiting ARP resolution for `target_ip`.
    pub fn enqueue_pending(&mut self, target_ip: Ipv4Addr, frame: HeldFrame) -> ArpEnqueueOutcome {
        if let Some(res) = self.pending.get_mut(&target_ip) {
            if res.queue.len() >= self.config.max_hold_per_ip {
                return ArpEnqueueOutcome::HoldQueueFull;
            }
            res.queue.push_back(frame);
            return ArpEnqueueOutcome::JoinedPending;
        }
        if self.config.max_hold_per_ip == 0 {
            return ArpEnqueueOutcome::HoldQueueFull;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let mut queue = VecDeque::with_capacity(self.config.max_hold_per_ip.min(8));
        queue.push_back(frame);
        self.pending.insert(
            target_ip,
            PendingResolution {
                generation,
                retries_sent: 0,
                queue,
            },
        );
        ArpEnqueueOutcome::StartResolution { generation }
    }

    /// Process a scheduled retry timer for `(target_ip, generation)`.
    pub fn on_retry_timeout(&mut self, target_ip: Ipv4Addr, generation: u64) -> ArpRetryOutcome {
        let Some(res) = self.pending.get_mut(&target_ip) else {
            return ArpRetryOutcome::Stale;
        };
        if res.generation != generation {
            return ArpRetryOutcome::Stale;
        }
        if res.retries_sent < self.config.max_retries {
            res.retries_sent += 1;
            return ArpRetryOutcome::Retry { generation };
        }
        self.pending
            .remove(&target_ip)
            .map(|p| ArpRetryOutcome::TimedOut(p.queue.into_iter().collect()))
            .unwrap_or(ArpRetryOutcome::Stale)
    }
}
