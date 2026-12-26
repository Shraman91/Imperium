//! Educational simplified DHCP DORA codec, pool allocation, and lease expiration.
//!
//! # Simulated Behavior
//! - Runs over simulated UDP ports 67 (server) and 68 (client) using local L2 broadcast.
//! - Full 4-message DORA exchange (`Discover`, `Offer`, `Request`, `Ack` / `Nak`),
//!   deterministic lowest-free-IP allocation, duplicate lease avoidance, and `SimTime` expiry.
//!
//! # Educational Simplifications (Not Full RFC 2131)
//! - Compact binary encoding instead of BOOTP + magic cookie + TLV options.
//! - No relay agents, ARP conflict probing (`DECLINE`), or T1/T2 unicast renewal timer
//!   negotiation beyond explicit lease expiry/manual re-discovery.

use crate::NetError;
use imperium_core::{Ipv4Cidr, MacAddr, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Well-known UDP port for DHCP servers.
pub const DHCP_SERVER_PORT: u16 = 67;
/// Well-known UDP port for DHCP clients.
pub const DHCP_CLIENT_PORT: u16 = 68;
/// Fixed wire length of IMPERIUM's simplified DHCP packet.
pub const DHCP_WIRE_LEN: usize = 33;

/// DHCP message types modeled in Phase 4.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum DhcpMessageType {
    /// Client broadcast locating available servers (`1`).
    Discover,
    /// Server address lease proposal (`2`).
    Offer,
    /// Client acceptance/renewal request (`3`).
    Request,
    /// Server confirmation granting lease (`5`).
    Ack,
    /// Server rejection (`6`).
    Nak,
}

impl DhcpMessageType {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Discover => 1,
            Self::Offer => 2,
            Self::Request => 3,
            Self::Ack => 5,
            Self::Nak => 6,
        }
    }

    const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Discover),
            2 => Some(Self::Offer),
            3 => Some(Self::Request),
            5 => Some(Self::Ack),
            6 => Some(Self::Nak),
            _ => None,
        }
    }
}

/// Simplified DHCP packet carrying core lease fields.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DhcpPacket {
    /// Message type (`Discover`, `Offer`, `Request`, `Ack`, `Nak`).
    pub msg_type: DhcpMessageType,
    /// Transaction identifier matching client session.
    pub xid: u32,
    /// Client hardware MAC address.
    pub client_mac: MacAddr,
    /// Offered/requested/assigned IPv4 address.
    pub offered_ip: Option<Ipv4Addr>,
    /// DHCP server identifier IPv4 address.
    pub server_ip: Option<Ipv4Addr>,
    /// Subnet prefix length (`0..=32`).
    pub prefix_len: u8,
    /// Optional default gateway advertised to client.
    pub gateway: Option<Ipv4Addr>,
    /// Optional DNS server advertised to client.
    pub dns_server: Option<Ipv4Addr>,
    /// Lease duration in virtual seconds.
    pub lease_secs: u32,
}

impl DhcpPacket {
    /// Encode to fixed 33-byte big-endian wire representation.
    pub fn encode(&self) -> Result<[u8; DHCP_WIRE_LEN], NetError> {
        if self.prefix_len > 32 {
            return Err(NetError::InvalidDhcpPacket(format!(
                "invalid prefix_len {}",
                self.prefix_len
            )));
        }
        let mut out = [0u8; DHCP_WIRE_LEN];
        out[0] = self.msg_type.to_u8();
        out[1..5].copy_from_slice(&self.xid.to_be_bytes());
        out[5..11].copy_from_slice(&self.client_mac.octets());
        let mut flags = 0u8;
        if self.offered_ip.is_some() {
            flags |= 0x01;
        }
        if self.server_ip.is_some() {
            flags |= 0x02;
        }
        if self.gateway.is_some() {
            flags |= 0x04;
        }
        if self.dns_server.is_some() {
            flags |= 0x08;
        }
        out[11] = flags;
        out[12..16].copy_from_slice(&self.offered_ip.unwrap_or(Ipv4Addr::UNSPECIFIED).octets());
        out[16..20].copy_from_slice(&self.server_ip.unwrap_or(Ipv4Addr::UNSPECIFIED).octets());
        out[20] = self.prefix_len;
        out[21..25].copy_from_slice(&self.gateway.unwrap_or(Ipv4Addr::UNSPECIFIED).octets());
        out[25..29].copy_from_slice(&self.dns_server.unwrap_or(Ipv4Addr::UNSPECIFIED).octets());
        out[29..33].copy_from_slice(&self.lease_secs.to_be_bytes());
        Ok(out)
    }

    /// Decode and validate a 33-byte DHCP packet.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() != DHCP_WIRE_LEN {
            return Err(NetError::InvalidDhcpPacket(format!(
                "expected {DHCP_WIRE_LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let msg_type = DhcpMessageType::from_u8(bytes[0])
            .ok_or_else(|| NetError::InvalidDhcpPacket(format!("invalid msg_type {}", bytes[0])))?;
        let xid = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let client_mac =
            MacAddr::new([bytes[5], bytes[6], bytes[7], bytes[8], bytes[9], bytes[10]]);
        let flags = bytes[11];
        let offered_ip = ((flags & 0x01) != 0)
            .then(|| Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]));
        let server_ip = ((flags & 0x02) != 0)
            .then(|| Ipv4Addr::new(bytes[16], bytes[17], bytes[18], bytes[19]));
        let prefix_len = bytes[20];
        if prefix_len > 32 {
            return Err(NetError::InvalidDhcpPacket(format!(
                "invalid prefix_len {prefix_len}"
            )));
        }
        let gateway = ((flags & 0x04) != 0)
            .then(|| Ipv4Addr::new(bytes[21], bytes[22], bytes[23], bytes[24]));
        let dns_server = ((flags & 0x08) != 0)
            .then(|| Ipv4Addr::new(bytes[25], bytes[26], bytes[27], bytes[28]));
        let lease_secs = u32::from_be_bytes([bytes[29], bytes[30], bytes[31], bytes[32]]);
        Ok(Self {
            msg_type,
            xid,
            client_mac,
            offered_ip,
            server_ip,
            prefix_len,
            gateway,
            dns_server,
            lease_secs,
        })
    }
}

/// Address pool configuration for a virtual DHCP server.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DhcpPoolConfig {
    /// Subnet assigned to leased clients.
    pub subnet: Ipv4Cidr,
    /// Inclusive starting IPv4 address in pool.
    pub range_start: Ipv4Addr,
    /// Inclusive ending IPv4 address in pool.
    pub range_end: Ipv4Addr,
    /// Optional default gateway advertised in Offer/Ack.
    pub gateway: Option<Ipv4Addr>,
    /// Optional DNS server advertised in Offer/Ack.
    pub dns_server: Option<Ipv4Addr>,
    /// Lease duration in virtual seconds (`> 0`).
    pub lease_secs: u32,
}

/// Active DHCP lease recorded by a server.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DhcpLease {
    /// Assigned IPv4 address.
    pub ip: Ipv4Addr,
    /// Owning client MAC address.
    pub client_mac: MacAddr,
    /// Last transaction ID associated with this lease.
    pub xid: u32,
    /// Virtual expiration timestamp (`now >= expires_at` is expired).
    pub expires_at: SimTime,
}

/// Deterministic DHCP server lease pool state.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DhcpServerState {
    /// Configured pool.
    pub pool: DhcpPoolConfig,
    /// Active leases keyed by assigned IPv4 address.
    pub leases: BTreeMap<Ipv4Addr, DhcpLease>,
    /// Short-lived offer reservations preventing concurrent DISCOVER collisions.
    pub pending_offers: BTreeMap<Ipv4Addr, (MacAddr, SimTime)>,
}

impl DhcpServerState {
    /// Construct a new DHCP server pool state after basic bounds validation.
    pub fn new(pool: DhcpPoolConfig) -> Result<Self, NetError> {
        if pool.range_start.to_bits() > pool.range_end.to_bits() {
            return Err(NetError::InvalidDhcpPacket(
                "range_start must be <= range_end".to_string(),
            ));
        }
        if !pool.subnet.contains(pool.range_start) || !pool.subnet.contains(pool.range_end) {
            return Err(NetError::InvalidDhcpPacket(
                "DHCP range must fall within configured subnet".to_string(),
            ));
        }
        if pool.lease_secs == 0 {
            return Err(NetError::InvalidDhcpPacket(
                "lease_secs must be > 0".to_string(),
            ));
        }
        Ok(Self {
            pool,
            leases: BTreeMap::new(),
            pending_offers: BTreeMap::new(),
        })
    }

    /// Evict expired leases and expired offer reservations at virtual timestamp `now`.
    pub fn evict_expired(&mut self, now: SimTime) {
        self.leases.retain(|_, lease| now < lease.expires_at);
        self.pending_offers.retain(|_, (_, exp)| now < *exp);
    }

    /// Choose an offer IP deterministically for `client_mac` (existing lease/offer or lowest free IP).
    pub fn allocate_offer(&mut self, client_mac: MacAddr, now: SimTime) -> Option<Ipv4Addr> {
        self.evict_expired(now);
        if let Some((&ip, _)) = self.leases.iter().find(|(_, l)| l.client_mac == client_mac) {
            return Some(ip);
        }
        if let Some((&ip, _)) = self
            .pending_offers
            .iter()
            .find(|(_, (mac, _))| *mac == client_mac)
        {
            return Some(ip);
        }
        let start = self.pool.range_start.to_bits();
        let end = self.pool.range_end.to_bits();
        let offer_expiry = SimTime(
            now.as_nanos()
                .saturating_add(SimTime::from_secs(10).as_nanos()),
        );
        for bits in start..=end {
            let candidate = Ipv4Addr::from_bits(bits);
            if !self.leases.contains_key(&candidate)
                && !self.pending_offers.contains_key(&candidate)
            {
                self.pending_offers
                    .insert(candidate, (client_mac, offer_expiry));
                return Some(candidate);
            }
        }
        None
    }

    /// Confirm a client DHCP `Request`, avoiding duplicate leases across different MACs.
    pub fn commit_lease(
        &mut self,
        requested_ip: Ipv4Addr,
        client_mac: MacAddr,
        xid: u32,
        now: SimTime,
    ) -> Option<DhcpLease> {
        self.evict_expired(now);
        let bits = requested_ip.to_bits();
        if bits < self.pool.range_start.to_bits() || bits > self.pool.range_end.to_bits() {
            return None;
        }
        if let Some(existing) = self.leases.get(&requested_ip)
            && existing.client_mac != client_mac
        {
            return None;
        }
        if let Some((reserved_mac, _)) = self.pending_offers.get(&requested_ip)
            && *reserved_mac != client_mac
        {
            return None;
        }
        self.pending_offers.remove(&requested_ip);
        // Release any older IP held by the same MAC before committing the new one.
        self.leases
            .retain(|ip, l| l.client_mac != client_mac || *ip == requested_ip);
        let expires_at = SimTime(
            now.as_nanos()
                .saturating_add(SimTime::from_secs(self.pool.lease_secs as u64).as_nanos()),
        );
        let lease = DhcpLease {
            ip: requested_ip,
            client_mac,
            xid,
            expires_at,
        };
        self.leases.insert(requested_ip, lease);
        Some(lease)
    }
}
