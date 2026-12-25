//! Per-device IPv4 Longest-Prefix Match (LPM) routing table.

use imperium_core::{InterfaceId, Ipv4Cidr};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Source that installed a routing entry.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum RouteOrigin {
    /// Directly connected interface subnet.
    Connected,
    /// Manually configured static route or default gateway.
    Static,
    /// Route learned via Bellman-Ford distance-vector convergence.
    DistanceVector,
}

/// Single IPv4 forwarding entry.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct RouteEntry {
    /// Destination network prefix (normalized to network base address).
    pub prefix: Ipv4Cidr,
    /// Next-hop router IPv4 address (`None` when directly connected).
    pub next_hop: Option<Ipv4Addr>,
    /// Egress interface ID.
    pub out_iface: InterfaceId,
    /// Route cost / metric (lower is preferred).
    pub metric: u32,
    /// Origin of this entry.
    pub origin: RouteOrigin,
}

/// Deterministic IPv4 forwarding table supporting Longest-Prefix Match.
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutingTable {
    entries: Vec<RouteEntry>,
}

impl RoutingTable {
    /// Create an empty routing table.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Insert or replace an identical `(prefix, out_iface, next_hop, origin)` entry,
    /// keeping entries sorted deterministically.
    pub fn add(
        &mut self,
        prefix: Ipv4Cidr,
        next_hop: Option<Ipv4Addr>,
        out_iface: InterfaceId,
        metric: u32,
        origin: RouteOrigin,
    ) {
        let normalized = Ipv4Cidr::new(prefix.network(), prefix.prefix_len()).unwrap_or(prefix);
        self.entries.retain(|e| {
            !(e.prefix == normalized
                && e.next_hop == next_hop
                && e.out_iface == out_iface
                && e.origin == origin)
        });
        self.entries.push(RouteEntry {
            prefix: normalized,
            next_hop,
            out_iface,
            metric,
            origin,
        });
        self.entries.sort_by_key(|e| {
            (
                std::cmp::Reverse(e.prefix.prefix_len()),
                e.prefix.network(),
                e.metric,
                e.out_iface,
                e.next_hop,
            )
        });
    }

    /// Remove all entries originating from `origin`.
    pub fn remove_by_origin(&mut self, origin: RouteOrigin) {
        self.entries.retain(|e| e.origin != origin);
    }

    /// Borrow all entries in deterministic display order.
    pub fn entries(&self) -> &[RouteEntry] {
        &self.entries
    }

    /// Perform Longest-Prefix Match with deterministic tie-breaking:
    /// 1) highest `prefix_len`, 2) lowest `metric`, 3) lowest `out_iface`, 4) lowest `next_hop`.
    pub fn longest_prefix_match(&self, dst: Ipv4Addr) -> Option<&RouteEntry> {
        self.entries
            .iter()
            .filter(|e| e.prefix.contains(dst))
            .max_by(|a, b| {
                a.prefix
                    .prefix_len()
                    .cmp(&b.prefix.prefix_len())
                    .then_with(|| b.metric.cmp(&a.metric))
                    .then_with(|| b.out_iface.cmp(&a.out_iface))
                    .then_with(|| b.next_hop.cmp(&a.next_hop))
            })
    }
}
