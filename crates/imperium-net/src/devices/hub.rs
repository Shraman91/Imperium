//! Stateless Layer 1 repeater hub behavior.
//!
//! # Educational Simplifications
//! - Floods every arriving frame to all other administratively up ports in deterministic
//!   ascending `InterfaceId` order.
//! - Does not model CSMA/CD collisions or half-duplex contention domains.

use imperium_core::InterfaceId;

/// Compute all egress ports for a repeater hub given `ingress` and up port list.
pub fn flood_ports(ingress: InterfaceId, up_ports: &[InterfaceId]) -> Vec<InterfaceId> {
    let mut out: Vec<InterfaceId> = up_ports
        .iter()
        .copied()
        .filter(|&port| port != ingress)
        .collect();
    out.sort();
    out
}
