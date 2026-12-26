//! Educational virtual DNS message codec, server records, and client TTL cache.
//!
//! # Simulated Behavior
//! - Runs strictly over simulated UDP port 53 (`DNS_PORT`).
//! - Supports `A` record lookups with case-insensitive domain normalization, TTL caching,
//!   virtual-clock expiration, `NXDOMAIN`, and `ServerFailure` (when disabled).
//!
//! # Educational Simplifications (Not Full RFC 1035)
//! - Uses a compact deterministic binary framing rather than DNS name compression pointers.
//! - Supports `A` records only; omits DNSSEC, iterative root referrals, zone transfers,
//!   CNAME chains, and EDNS0. Never queries host OS DNS.

use crate::NetError;
use imperium_core::SimTime;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Well-known UDP port for virtual DNS servers.
pub const DNS_PORT: u16 = 53;
/// Maximum permitted DNS query name length.
pub const MAX_DOMAIN_LEN: usize = 253;

/// DNS response codes modeled in Phase 4.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum DnsRcode {
    /// Successful lookup (`0`).
    NoError,
    /// Authoritative server failure / disabled (`2`).
    ServerFailure,
    /// Domain does not exist (`3`).
    NxDomain,
}

impl DnsRcode {
    const fn to_u8(self) -> u8 {
        match self {
            Self::NoError => 0,
            Self::ServerFailure => 2,
            Self::NxDomain => 3,
        }
    }

    const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::NoError),
            2 => Some(Self::ServerFailure),
            3 => Some(Self::NxDomain),
            _ => None,
        }
    }
}

/// Validate and lowercase a virtual domain name (never allows shell metacharacters).
pub fn normalize_domain(raw: &str) -> Result<String, NetError> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > MAX_DOMAIN_LEN {
        return Err(NetError::InvalidDnsPacket(format!(
            "invalid domain length '{}'",
            raw
        )));
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(NetError::InvalidDnsPacket(format!(
                "invalid domain label in '{raw}'"
            )));
        }
        let valid = label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !label.starts_with('-')
            && !label.ends_with('-');
        if !valid {
            return Err(NetError::InvalidDnsPacket(format!(
                "disallowed character in domain '{raw}'"
            )));
        }
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Simplified DNS query/response message supporting IPv4 `A` records.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DnsMessage {
    /// Transaction identifier correlating response to request.
    pub id: u16,
    /// True for responses, false for queries.
    pub is_response: bool,
    /// Normalized query domain name.
    pub query_name: String,
    /// Response code (`NoError` for queries).
    pub rcode: DnsRcode,
    /// Resolved IPv4 address when `rcode == NoError` on response.
    pub answer_ip: Option<Ipv4Addr>,
    /// Answer TTL in virtual seconds.
    pub ttl_secs: u32,
}

impl DnsMessage {
    /// Encode to compact binary DNS wire format.
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        let name = normalize_domain(&self.query_name)?;
        let name_bytes = name.as_bytes();
        let mut out = Vec::with_capacity(14 + name_bytes.len());
        out.extend_from_slice(&self.id.to_be_bytes());
        out.push(u8::from(self.is_response));
        out.push(self.rcode.to_u8());
        out.extend_from_slice(&self.ttl_secs.to_be_bytes());
        match self.answer_ip {
            Some(ip) => {
                out.push(1);
                out.extend_from_slice(&ip.octets());
            }
            None => {
                out.push(0);
                out.extend_from_slice(&[0; 4]);
            }
        }
        out.push(name_bytes.len() as u8);
        out.extend_from_slice(name_bytes);
        Ok(out)
    }

    /// Decode and strictly validate a binary virtual DNS message.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < 14 {
            return Err(NetError::InvalidDnsPacket(format!(
                "truncated DNS message: {} bytes",
                bytes.len()
            )));
        }
        let id = u16::from_be_bytes([bytes[0], bytes[1]]);
        let is_response = match bytes[2] {
            0 => false,
            1 => true,
            other => {
                return Err(NetError::InvalidDnsPacket(format!(
                    "invalid response flag {other}"
                )));
            }
        };
        let rcode = DnsRcode::from_u8(bytes[3])
            .ok_or_else(|| NetError::InvalidDnsPacket(format!("invalid rcode {}", bytes[3])))?;
        let ttl_secs = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let answer_ip = match bytes[8] {
            0 => None,
            1 => Some(Ipv4Addr::new(bytes[9], bytes[10], bytes[11], bytes[12])),
            other => {
                return Err(NetError::InvalidDnsPacket(format!(
                    "invalid answer flag {other}"
                )));
            }
        };
        let name_len = bytes[13] as usize;
        if bytes.len() != 14 + name_len {
            return Err(NetError::InvalidDnsPacket(format!(
                "length mismatch: expected {}, got {}",
                14 + name_len,
                bytes.len()
            )));
        }
        let raw_name = std::str::from_utf8(&bytes[14..])
            .map_err(|_| NetError::InvalidDnsPacket("non-utf8 query name".to_string()))?;
        let query_name = normalize_domain(raw_name)?;
        Ok(Self {
            id,
            is_response,
            query_name,
            rcode,
            answer_ip,
            ttl_secs,
        })
    }
}

/// Authoritative virtual DNS server zone table (`A` records).
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DnsServerState {
    /// Whether the server answers queries (false simulates DNS failure / outage).
    pub enabled: bool,
    /// Map of lowercase domain name -> `(ipv4, ttl_secs)`.
    pub records: BTreeMap<String, (Ipv4Addr, u32)>,
}

impl DnsServerState {
    /// Create a DNS server state.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            records: BTreeMap::new(),
        }
    }

    /// Resolve a query deterministically against configured `A` records.
    pub fn resolve(&self, query: &DnsMessage) -> DnsMessage {
        if !self.enabled {
            return DnsMessage {
                id: query.id,
                is_response: true,
                query_name: query.query_name.clone(),
                rcode: DnsRcode::ServerFailure,
                answer_ip: None,
                ttl_secs: 0,
            };
        }
        let key = query.query_name.to_ascii_lowercase();
        match self.records.get(&key) {
            Some(&(ip, ttl_secs)) => DnsMessage {
                id: query.id,
                is_response: true,
                query_name: key,
                rcode: DnsRcode::NoError,
                answer_ip: Some(ip),
                ttl_secs,
            },
            None => DnsMessage {
                id: query.id,
                is_response: true,
                query_name: key,
                rcode: DnsRcode::NxDomain,
                answer_ip: None,
                ttl_secs: 0,
            },
        }
    }
}

/// Cached DNS `A` record with virtual expiration time.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DnsCacheEntry {
    /// Cached IPv4 address.
    pub ip: Ipv4Addr,
    /// Expiration timestamp (`now >= expires_at` is expired).
    pub expires_at: SimTime,
}

/// Bounded deterministic DNS client cache.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DnsClientCache {
    max_entries: usize,
    entries: BTreeMap<String, DnsCacheEntry>,
}

impl Default for DnsClientCache {
    fn default() -> Self {
        Self {
            max_entries: 256,
            entries: BTreeMap::new(),
        }
    }
}

impl DnsClientCache {
    /// Look up a non-expired cached domain mapping, evicting expired entries.
    pub fn lookup(&mut self, domain: &str, now: SimTime) -> Option<Ipv4Addr> {
        self.evict_expired(now);
        self.entries.get(&domain.to_ascii_lowercase()).map(|e| e.ip)
    }

    /// Insert or refresh a cached domain entry respecting `max_entries`.
    pub fn insert(&mut self, domain: &str, ip: Ipv4Addr, ttl_secs: u32, now: SimTime) {
        self.evict_expired(now);
        if ttl_secs == 0 {
            return;
        }
        let key = domain.to_ascii_lowercase();
        if !self.entries.contains_key(&key)
            && self.entries.len() >= self.max_entries
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(k, v)| (v.expires_at, (*k).as_str()))
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        let expires_at = SimTime(
            now.as_nanos()
                .saturating_add(SimTime::from_secs(ttl_secs as u64).as_nanos()),
        );
        self.entries.insert(key, DnsCacheEntry { ip, expires_at });
    }

    /// Evict expired entries at virtual timestamp `now`.
    pub fn evict_expired(&mut self, now: SimTime) {
        self.entries.retain(|_, entry| now < entry.expires_at);
    }

    /// Borrow all cache entries.
    pub const fn entries(&self) -> &BTreeMap<String, DnsCacheEntry> {
        &self.entries
    }
}
