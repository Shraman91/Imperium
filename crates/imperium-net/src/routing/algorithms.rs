//! Observable routing algorithms (`BFS`, `Dijkstra`, `Bellman-Ford` distance-vector).
//!
//! These algorithms inspect the topology graph and compute routing tables or convergence
//! reports; they are **never** invoked as per-packet forwarding oracles.

use crate::routing::table::{RouteOrigin, RoutingTable};
use imperium_core::{DeviceId, DeviceKind, Ipv4Cidr, LinkConfig, LinkId, Topology};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

/// Deterministic shortest-path output computed by [`dijkstra_shortest_paths`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct PathResult {
    /// Total path cost from source to target.
    pub cost: u64,
    /// Full sequence of devices from source to target inclusive.
    pub path: Vec<DeviceId>,
    /// First-hop link leaving the source (`None` when target == source).
    pub first_link: Option<LinkId>,
}

/// Configuration for synchronous Bellman-Ford distance-vector convergence.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct BellmanFordConfig {
    /// Metric representing infinity/unreachable (e.g. `16`, RIP-style).
    pub max_metric: u32,
    /// Enable split horizon to reduce two-node count-to-infinity loops.
    pub split_horizon: bool,
}

impl Default for BellmanFordConfig {
    fn default() -> Self {
        Self {
            max_metric: 16,
            split_horizon: true,
        }
    }
}

/// Observable convergence result returned by [`bellman_ford_converge`].
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DvResult {
    /// Converged per-router forwarding tables keyed by `DeviceId`.
    pub tables: BTreeMap<DeviceId, RoutingTable>,
    /// Number of synchronous update rounds executed.
    pub rounds: usize,
    /// True if no route changed on the final round.
    pub converged: bool,
    /// True if `max_rounds` was exhausted before convergence.
    pub loop_detected: bool,
    /// Total route-update advertisements exchanged across all rounds.
    pub updates_sent: u64,
}

/// Breadth-first reachability from `src`, returning minimum hop counts over up devices/links.
pub fn bfs_reachability(topology: &Topology, src: DeviceId) -> BTreeMap<DeviceId, usize> {
    let mut distances = BTreeMap::new();
    let Some(src_dev) = topology.device(src) else {
        return distances;
    };
    if !src_dev.admin_up {
        return distances;
    }

    let mut queue = VecDeque::new();
    distances.insert(src, 0);
    queue.push_back(src);

    while let Some(current) = queue.pop_front() {
        let Some(&cur_dist) = distances.get(&current) else {
            continue;
        };
        for neighbor in topology.neighbors_of(current) {
            let Some(link) = topology.link(neighbor.link_id) else {
                continue;
            };
            let Some(peer) = topology.device(neighbor.peer_device) else {
                continue;
            };
            if !link.admin_up || !peer.admin_up {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = distances.entry(peer.id) {
                entry.insert(cur_dist + 1);
                queue.push_back(peer.id);
            }
        }
    }
    distances
}

/// Deterministic Dijkstra shortest-path computation over active devices and links.
pub fn dijkstra_shortest_paths(
    topology: &Topology,
    src: DeviceId,
    cost_fn: impl Fn(&LinkConfig) -> u64,
) -> BTreeMap<DeviceId, PathResult> {
    let mut best_cost: BTreeMap<DeviceId, u64> = BTreeMap::new();
    let mut prev: BTreeMap<DeviceId, (DeviceId, LinkId)> = BTreeMap::new();
    let mut heap: BinaryHeap<Reverse<(u64, DeviceId)>> = BinaryHeap::new();

    let Some(src_dev) = topology.device(src) else {
        return BTreeMap::new();
    };
    if !src_dev.admin_up {
        return BTreeMap::new();
    }

    best_cost.insert(src, 0);
    heap.push(Reverse((0, src)));

    while let Some(Reverse((cost, current))) = heap.pop() {
        if best_cost.get(&current).is_some_and(|&best| cost > best) {
            continue;
        }
        for neighbor in topology.neighbors_of(current) {
            let Some(link) = topology.link(neighbor.link_id) else {
                continue;
            };
            let Some(peer) = topology.device(neighbor.peer_device) else {
                continue;
            };
            if !link.admin_up || !peer.admin_up {
                continue;
            }
            let next_cost = cost.saturating_add(cost_fn(link));
            let is_better = match best_cost.get(&peer.id) {
                None => true,
                Some(&existing) => next_cost < existing,
            };
            if is_better {
                best_cost.insert(peer.id, next_cost);
                prev.insert(peer.id, (current, link.id));
                heap.push(Reverse((next_cost, peer.id)));
            }
        }
    }

    let mut results = BTreeMap::new();
    for (target, cost) in best_cost {
        let mut path = vec![target];
        let mut cur = target;
        let mut first_link = None;
        while cur != src {
            let Some(&(parent, link_id)) = prev.get(&cur) else {
                break;
            };
            if parent == src {
                first_link = Some(link_id);
            }
            path.push(parent);
            cur = parent;
        }
        path.reverse();
        results.insert(
            target,
            PathResult {
                cost,
                path,
                first_link,
            },
        );
    }
    results
}

/// Simulate synchronous Bellman-Ford distance-vector convergence across all up routers.
pub fn bellman_ford_converge(
    topology: &Topology,
    config: BellmanFordConfig,
    max_rounds: usize,
) -> DvResult {
    let mut tables: BTreeMap<DeviceId, RoutingTable> = BTreeMap::new();

    // Seed each active router with its directly connected IPv4 interface subnets (metric = 0).
    for dev in topology.devices() {
        if dev.kind != DeviceKind::Router || !dev.admin_up {
            continue;
        }
        let mut rt = RoutingTable::new();
        for (&iface_id, iface) in &dev.interfaces {
            if !iface.admin_up {
                continue;
            }
            if let Some(cidr) = iface.ipv4
                && let Ok(net_prefix) = Ipv4Cidr::new(cidr.network(), cidr.prefix_len())
            {
                rt.add(net_prefix, None, iface_id, 0, RouteOrigin::Connected);
            }
        }
        tables.insert(dev.id, rt);
    }

    let mut rounds = 0usize;
    let mut converged = false;
    let mut updates_sent = 0u64;

    while rounds < max_rounds {
        rounds += 1;
        let snapshot = tables.clone();
        let mut changed = false;

        for (&router_id, router_table) in &snapshot {
            for neighbor in topology.neighbors_of(router_id) {
                let Some(link) = topology.link(neighbor.link_id) else {
                    continue;
                };
                if !link.admin_up {
                    continue;
                }
                let Some(peer_dev) = topology.device(neighbor.peer_device) else {
                    continue;
                };
                if peer_dev.kind != DeviceKind::Router || !peer_dev.admin_up {
                    continue;
                }
                let Some(local_iface_ip) = topology
                    .device(router_id)
                    .and_then(|d| d.interfaces.get(&neighbor.local_interface))
                    .and_then(|i| i.ipv4)
                    .map(Ipv4Cidr::addr)
                else {
                    continue;
                };

                for entry in router_table.entries() {
                    if config.split_horizon
                        && entry.origin == RouteOrigin::DistanceVector
                        && entry.out_iface == neighbor.local_interface
                    {
                        continue;
                    }
                    let advertised_metric = entry.metric.saturating_add(1).min(config.max_metric);
                    updates_sent += 1;
                    if advertised_metric >= config.max_metric {
                        continue;
                    }
                    let Some(peer_table) = tables.get_mut(&peer_dev.id) else {
                        continue;
                    };
                    let existing = peer_table
                        .entries()
                        .iter()
                        .find(|e| e.prefix == entry.prefix);
                    let should_install = match existing {
                        None => true,
                        Some(cur) => {
                            cur.origin != RouteOrigin::Connected && advertised_metric < cur.metric
                        }
                    };
                    if should_install {
                        peer_table.add(
                            entry.prefix,
                            Some(local_iface_ip),
                            neighbor.peer_interface,
                            advertised_metric,
                            RouteOrigin::DistanceVector,
                        );
                        changed = true;
                    }
                }
            }
        }

        if !changed {
            converged = true;
            break;
        }
    }

    DvResult {
        tables,
        rounds,
        converged,
        loop_detected: !converged,
        updates_sent,
    }
}
