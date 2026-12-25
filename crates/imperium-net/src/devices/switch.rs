//! Layer 2 learning switch with MAC table aging, MAC moves, and bounded eviction.
//!
//! # Simulated Behavior
//! - Learns unicast source MAC addresses per ingress port (ignoring zero/multicast/broadcast
//!   sources per IEEE 802.1D).
//! - Handles MAC moves when a known source MAC arrives on a different port.
//! - Ages entries deterministically against `SimTime`.
//! - Forwards known unicast directly out the learned port, filters same-port hairpin traffic,
//!   and floods broadcast/multicast/unknown-unicast out all other up ports in ascending order.
//! - Evicts oldest `(learned_at, mac)` entry deterministically when `max_mac_entries` is hit.
//!
//! # Educational Simplifications
//! - Does not implement Spanning Tree Protocol (STP/RSTP) in Phase 2; physical L2 loops are
//!   bounded by engine event/queue limits instead.
//! - Does not implement 802.1Q VLAN tagging (planned for Phase 8).

use imperium_core::{InterfaceId, MacAddr, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Configuration for a virtual Layer 2 learning switch.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SwitchConfig {
    /// Entry lifetime in virtual nanoseconds before aging out.
    pub mac_aging_ns: u64,
    /// Hard cap on entries retained in the forwarding table.
    pub max_mac_entries: usize,
}

impl Default for SwitchConfig {
    fn default() -> Self {
        Self {
            mac_aging_ns: SimTime::from_secs(300).as_nanos(),
            max_mac_entries: 1_024,
        }
    }
}

/// Learned MAC forwarding table entry.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct MacTableEntry {
    /// Port on which this MAC was most recently observed.
    pub interface_id: InterfaceId,
    /// Virtual timestamp when learned or refreshed.
    pub learned_at: SimTime,
    /// Virtual expiration timestamp (`now >= expires_at` is expired).
    pub expires_at: SimTime,
}

/// Forwarding decision returned by [`SwitchState::process_frame`].
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum SwitchAction {
    /// Known unicast destination lives on a distinct port.
    ForwardUnicast {
        /// Target egress port.
        egress_interface: InterfaceId,
    },
    /// Known unicast destination resides on the ingress port; do not retransmit.
    FilterSamePort,
    /// Broadcast, multicast, or unknown unicast; flood out these sorted ports.
    Flood {
        /// Egress ports excluding ingress and down ports.
        egress_interfaces: Vec<InterfaceId>,
    },
}

/// Per-switch deterministic MAC learning and forwarding state.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SwitchState {
    config: SwitchConfig,
    mac_table: BTreeMap<MacAddr, MacTableEntry>,
}

impl SwitchState {
    /// Create an empty switch forwarding table.
    pub fn new(config: SwitchConfig) -> Self {
        Self {
            config,
            mac_table: BTreeMap::new(),
        }
    }

    /// Borrow the MAC forwarding table (ascending MAC order).
    pub const fn mac_table(&self) -> &BTreeMap<MacAddr, MacTableEntry> {
        &self.mac_table
    }

    /// Borrow switch configuration.
    pub const fn config(&self) -> &SwitchConfig {
        &self.config
    }

    /// Remove all MAC entries expired at virtual time `now`.
    pub fn age_expired(&mut self, now: SimTime) {
        self.mac_table.retain(|_, entry| now < entry.expires_at);
    }

    /// Learn source MAC (when unicast) and decide how to forward a frame arriving on `ingress`.
    pub fn process_frame(
        &mut self,
        ingress: InterfaceId,
        src_mac: MacAddr,
        dst_mac: MacAddr,
        up_ports: &[InterfaceId],
        now: SimTime,
    ) -> SwitchAction {
        self.age_expired(now);

        if src_mac.is_unicast() && self.config.max_mac_entries > 0 {
            if !self.mac_table.contains_key(&src_mac)
                && self.mac_table.len() >= self.config.max_mac_entries
                && let Some(evict_mac) = self
                    .mac_table
                    .iter()
                    .min_by_key(|(mac, entry)| (entry.learned_at, **mac))
                    .map(|(mac, _)| *mac)
            {
                self.mac_table.remove(&evict_mac);
            }
            let expires_at = SimTime(now.as_nanos().saturating_add(self.config.mac_aging_ns));
            self.mac_table.insert(
                src_mac,
                MacTableEntry {
                    interface_id: ingress,
                    learned_at: now,
                    expires_at,
                },
            );
        }

        if dst_mac.is_unicast()
            && let Some(entry) = self.mac_table.get(&dst_mac)
        {
            if entry.interface_id == ingress {
                return SwitchAction::FilterSamePort;
            }
            if up_ports.contains(&entry.interface_id) {
                return SwitchAction::ForwardUnicast {
                    egress_interface: entry.interface_id,
                };
            }
        }

        let mut egress_interfaces: Vec<InterfaceId> = up_ports
            .iter()
            .copied()
            .filter(|&port| port != ingress)
            .collect();
        egress_interfaces.sort();
        SwitchAction::Flood { egress_interfaces }
    }
}
