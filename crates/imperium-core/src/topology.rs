//! Validated network topology graph backed by `petgraph::stable_graph::StableUnGraph`
//! and deterministic `BTreeMap` indices.

use crate::{
    CoreError, DeviceId, InterfaceId, Ipv4Cidr, LinkId, MAX_LOSS_PPM, MacAddr, ResourceLimits,
};
use petgraph::stable_graph::{EdgeIndex, NodeIndex, StableUnGraph};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

/// Current JSON topology schema version.
pub const TOPOLOGY_SCHEMA_VERSION: u32 = 1;

/// Supported virtual device roles in the topology schema.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    /// End-user client host.
    Client,
    /// General-purpose server host.
    Server,
    /// Layer 1 repeater hub.
    Hub,
    /// Layer 2 learning switch.
    Switch,
    /// Layer 3 router.
    Router,
    /// Virtual DNS server.
    DnsServer,
    /// Virtual DHCP server.
    DhcpServer,
    /// Virtual firewall appliance.
    Firewall,
    /// Virtual NAT/PAT gateway.
    NatGateway,
    /// Virtual Layer 4 load balancer.
    LoadBalancer,
}

/// Configuration for a single device network interface.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct InterfaceConfig {
    /// Interface ID scoped to its owning device.
    pub id: InterfaceId,
    /// Human-readable interface label (e.g. `eth0`).
    pub name: String,
    /// Unicast MAC address assigned to this interface.
    pub mac: MacAddr,
    /// Optional IPv4 address and subnet prefix.
    pub ipv4: Option<Ipv4Cidr>,
    /// Optional default gateway IPv4 address.
    pub default_gateway: Option<Ipv4Addr>,
    /// Administrative interface state.
    pub admin_up: bool,
}

/// Configuration for a virtual device in the topology.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeviceConfig {
    /// Unique device identifier.
    pub id: DeviceId,
    /// Human-readable device name.
    pub name: String,
    /// Device role.
    pub kind: DeviceKind,
    /// Internal forwarding/processing delay in virtual nanoseconds.
    pub processing_delay_ns: u64,
    /// Internal buffer capacity in packets.
    pub buffer_capacity_packets: usize,
    /// Internal buffer capacity in bytes.
    pub buffer_capacity_bytes: u64,
    /// Administrative device state.
    pub admin_up: bool,
    /// Deterministic map of interfaces keyed by `InterfaceId`.
    pub interfaces: BTreeMap<InterfaceId, InterfaceConfig>,
}

/// One endpoint of a virtual point-to-point link.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct LinkEndpoint {
    /// Device owning the interface.
    pub device_id: DeviceId,
    /// Attached interface ID.
    pub interface_id: InterfaceId,
}

/// Configuration for a full-duplex virtual link connecting two device interfaces.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkConfig {
    /// Unique link identifier.
    pub id: LinkId,
    /// First endpoint (`AToB` direction originates here).
    pub a: LinkEndpoint,
    /// Second endpoint (`BToA` direction originates here).
    pub b: LinkEndpoint,
    /// Link transmission rate in bits per second (`> 0`).
    pub bandwidth_bps: u64,
    /// One-way propagation delay in virtual nanoseconds.
    pub propagation_delay_ns: u64,
    /// Maximum random non-negative jitter added per frame in virtual nanoseconds.
    pub max_jitter_ns: u64,
    /// Stochastic packet loss rate in parts-per-million (`0..=1_000_000`).
    pub loss_ppm: u32,
    /// Directional TX queue packet cap (`> 0`).
    pub queue_capacity_packets: usize,
    /// Directional TX queue byte cap (`> 0`).
    pub queue_capacity_bytes: u64,
    /// Administrative link state.
    pub admin_up: bool,
}

/// Deterministic neighbor descriptor returned by [`Topology::neighbors_of`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct NeighborRef {
    /// Attached link identifier.
    pub link_id: LinkId,
    /// Local interface connected to the link.
    pub local_interface: InterfaceId,
    /// Remote device at the opposite endpoint.
    pub peer_device: DeviceId,
    /// Remote interface at the opposite endpoint.
    pub peer_interface: InterfaceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TopologyDto {
    schema_version: u32,
    limits: ResourceLimits,
    devices: Vec<DeviceConfig>,
    links: Vec<LinkConfig>,
}

/// Validated network topology graph with deterministic `BTreeMap` indices.
#[derive(Debug, Clone)]
pub struct Topology {
    limits: ResourceLimits,
    graph: StableUnGraph<DeviceId, LinkId>,
    devices: BTreeMap<DeviceId, DeviceConfig>,
    links: BTreeMap<LinkId, LinkConfig>,
    device_nodes: BTreeMap<DeviceId, NodeIndex>,
    link_edges: BTreeMap<LinkId, EdgeIndex>,
    interface_links: BTreeMap<(DeviceId, InterfaceId), LinkId>,
    mac_owners: BTreeMap<MacAddr, (DeviceId, InterfaceId)>,
    ip_owners: BTreeMap<Ipv4Addr, (DeviceId, InterfaceId)>,
}

impl Topology {
    /// Create an empty topology governed by validated `limits`.
    pub fn new(limits: ResourceLimits) -> Result<Self, CoreError> {
        limits.validate()?;
        Ok(Self {
            limits,
            graph: StableUnGraph::default(),
            devices: BTreeMap::new(),
            links: BTreeMap::new(),
            device_nodes: BTreeMap::new(),
            link_edges: BTreeMap::new(),
            interface_links: BTreeMap::new(),
            mac_owners: BTreeMap::new(),
            ip_owners: BTreeMap::new(),
        })
    }

    /// Return the configured resource limits.
    pub fn limits(&self) -> &ResourceLimits {
        &self.limits
    }

    /// Return the number of devices in the topology.
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// Return the number of links in the topology.
    pub fn link_count(&self) -> usize {
        self.links.len()
    }

    /// Return a reference to a device configuration.
    pub fn device(&self, id: DeviceId) -> Option<&DeviceConfig> {
        self.devices.get(&id)
    }

    /// Return a reference to a link configuration.
    pub fn link(&self, id: LinkId) -> Option<&LinkConfig> {
        self.links.get(&id)
    }

    /// Iterate over devices in ascending `DeviceId` order.
    pub fn devices(&self) -> impl Iterator<Item = &DeviceConfig> {
        self.devices.values()
    }

    /// Iterate over links in ascending `LinkId` order.
    pub fn links(&self) -> impl Iterator<Item = &LinkConfig> {
        self.links.values()
    }

    /// Look up the link currently attached to `(device_id, interface_id)`.
    pub fn link_for_interface(
        &self,
        device_id: DeviceId,
        interface_id: InterfaceId,
    ) -> Option<LinkId> {
        self.interface_links
            .get(&(device_id, interface_id))
            .copied()
    }

    /// Return all neighbors of `device_id` sorted deterministically by `LinkId`.
    pub fn neighbors_of(&self, device_id: DeviceId) -> Vec<NeighborRef> {
        let Some(&node_idx) = self.device_nodes.get(&device_id) else {
            return Vec::new();
        };
        let mut neighbors = Vec::new();
        for edge in self.graph.edges(node_idx) {
            let link_id = *edge.weight();
            if let Some(link) = self.links.get(&link_id) {
                let (local_interface, peer_device, peer_interface) =
                    if link.a.device_id == device_id {
                        (link.a.interface_id, link.b.device_id, link.b.interface_id)
                    } else {
                        (link.b.interface_id, link.a.device_id, link.a.interface_id)
                    };
                neighbors.push(NeighborRef {
                    link_id,
                    local_interface,
                    peer_device,
                    peer_interface,
                });
            }
        }
        neighbors.sort_by_key(|n| n.link_id);
        neighbors
    }

    /// Access the underlying immutable `petgraph` topology graph for graph algorithms.
    pub fn graph(&self) -> &StableUnGraph<DeviceId, LinkId> {
        &self.graph
    }

    /// Look up the `petgraph` node index for a device ID.
    pub fn node_index(&self, device_id: DeviceId) -> Option<NodeIndex> {
        self.device_nodes.get(&device_id).copied()
    }

    /// Validate and insert a new virtual device.
    pub fn add_device(&mut self, device: DeviceConfig) -> Result<(), CoreError> {
        if self.devices.contains_key(&device.id) {
            return Err(CoreError::DuplicateDevice(device.id));
        }
        if self.devices.len() >= self.limits.max_devices {
            return Err(CoreError::LimitExceeded {
                resource: "devices",
                max: self.limits.max_devices,
            });
        }
        self.validate_new_device(&device)?;

        let id = device.id;
        for (&iface_id, iface) in &device.interfaces {
            self.mac_owners.insert(iface.mac, (id, iface_id));
            if let Some(cidr) = iface.ipv4 {
                self.ip_owners.insert(cidr.addr(), (id, iface_id));
            }
        }
        let node_idx = self.graph.add_node(id);
        self.device_nodes.insert(id, node_idx);
        self.devices.insert(id, device);
        Ok(())
    }

    /// Remove a device and cascade-remove all links attached to it.
    ///
    /// Returns the removed link IDs in ascending order.
    pub fn remove_device(&mut self, id: DeviceId) -> Result<Vec<LinkId>, CoreError> {
        let Some(device) = self.devices.remove(&id) else {
            return Err(CoreError::UnknownDevice(id));
        };
        let attached_links: Vec<LinkId> = self
            .neighbors_of(id)
            .into_iter()
            .map(|n| n.link_id)
            .collect();
        for link_id in &attached_links {
            let _ = self.remove_link(*link_id)?;
        }
        for (iface_id, iface) in device.interfaces {
            self.mac_owners.remove(&iface.mac);
            if let Some(cidr) = iface.ipv4 {
                self.ip_owners.remove(&cidr.addr());
            }
            self.interface_links.remove(&(id, iface_id));
        }
        if let Some(node_idx) = self.device_nodes.remove(&id) {
            self.graph.remove_node(node_idx);
        }
        Ok(attached_links)
    }

    /// Validate and insert a new virtual link connecting two interfaces.
    pub fn add_link(&mut self, link: LinkConfig) -> Result<(), CoreError> {
        if self.links.contains_key(&link.id) {
            return Err(CoreError::DuplicateLink(link.id));
        }
        if self.links.len() >= self.limits.max_links {
            return Err(CoreError::LimitExceeded {
                resource: "links",
                max: self.limits.max_links,
            });
        }
        self.validate_link_params(&link)?;
        if link.a.device_id == link.b.device_id {
            return Err(CoreError::SelfLoopLink(link.id));
        }
        self.ensure_interface_exists(link.a)?;
        self.ensure_interface_exists(link.b)?;
        for endpoint in [link.a, link.b] {
            if let Some(&existing_link) = self
                .interface_links
                .get(&(endpoint.device_id, endpoint.interface_id))
            {
                return Err(CoreError::InterfaceAlreadyLinked {
                    device: endpoint.device_id,
                    interface: endpoint.interface_id,
                    existing_link,
                });
            }
        }
        let (Some(&idx_a), Some(&idx_b)) = (
            self.device_nodes.get(&link.a.device_id),
            self.device_nodes.get(&link.b.device_id),
        ) else {
            return Err(CoreError::UnknownDevice(link.a.device_id));
        };

        let id = link.id;
        let edge_idx = self.graph.add_edge(idx_a, idx_b, id);
        self.link_edges.insert(id, edge_idx);
        self.interface_links
            .insert((link.a.device_id, link.a.interface_id), id);
        self.interface_links
            .insert((link.b.device_id, link.b.interface_id), id);
        self.links.insert(id, link);
        Ok(())
    }

    /// Remove a link and detach both endpoint interfaces.
    pub fn remove_link(&mut self, id: LinkId) -> Result<LinkConfig, CoreError> {
        let Some(link) = self.links.remove(&id) else {
            return Err(CoreError::UnknownLink(id));
        };
        if let Some(edge_idx) = self.link_edges.remove(&id) {
            self.graph.remove_edge(edge_idx);
        }
        self.interface_links
            .remove(&(link.a.device_id, link.a.interface_id));
        self.interface_links
            .remove(&(link.b.device_id, link.b.interface_id));
        Ok(link)
    }

    /// Update parameters of an existing link without changing its endpoints.
    pub fn update_link_config(&mut self, updated: LinkConfig) -> Result<(), CoreError> {
        let Some(existing) = self.links.get(&updated.id) else {
            return Err(CoreError::UnknownLink(updated.id));
        };
        if existing.a != updated.a || existing.b != updated.b {
            return Err(CoreError::LinkEndpointsImmutable(updated.id));
        }
        self.validate_link_params(&updated)?;
        self.links.insert(updated.id, updated);
        Ok(())
    }

    /// Update the administrative up/down state of a link.
    pub fn set_link_admin_up(&mut self, id: LinkId, admin_up: bool) -> Result<(), CoreError> {
        let Some(link) = self.links.get_mut(&id) else {
            return Err(CoreError::UnknownLink(id));
        };
        link.admin_up = admin_up;
        Ok(())
    }

    /// Update the administrative up/down state of a device.
    pub fn set_device_admin_up(&mut self, id: DeviceId, admin_up: bool) -> Result<(), CoreError> {
        let Some(device) = self.devices.get_mut(&id) else {
            return Err(CoreError::UnknownDevice(id));
        };
        device.admin_up = admin_up;
        Ok(())
    }

    /// Re-validate every global invariant across the topology.
    pub fn validate(&self) -> Result<(), CoreError> {
        self.limits.validate()?;
        if self.devices.len() > self.limits.max_devices {
            return Err(CoreError::LimitExceeded {
                resource: "devices",
                max: self.limits.max_devices,
            });
        }
        if self.links.len() > self.limits.max_links {
            return Err(CoreError::LimitExceeded {
                resource: "links",
                max: self.limits.max_links,
            });
        }
        let mut seen_macs = BTreeMap::new();
        let mut seen_ips = BTreeMap::new();
        for device in self.devices.values() {
            Self::validate_device_fields(device, &self.limits)?;
            for (&iface_id, iface) in &device.interfaces {
                if let Some(&(ed, ei)) = seen_macs.get(&iface.mac) {
                    return Err(CoreError::DuplicateMac {
                        mac: iface.mac,
                        existing_device: ed,
                        existing_interface: ei,
                    });
                }
                seen_macs.insert(iface.mac, (device.id, iface_id));
                if let Some(cidr) = iface.ipv4 {
                    if let Some(&(ed, ei)) = seen_ips.get(&cidr.addr()) {
                        return Err(CoreError::DuplicateIp {
                            ip: cidr.addr(),
                            existing_device: ed,
                            existing_interface: ei,
                        });
                    }
                    seen_ips.insert(cidr.addr(), (device.id, iface_id));
                }
            }
        }
        let mut linked_ifaces = BTreeMap::new();
        for link in self.links.values() {
            self.validate_link_params(link)?;
            if link.a.device_id == link.b.device_id {
                return Err(CoreError::SelfLoopLink(link.id));
            }
            self.ensure_interface_exists(link.a)?;
            self.ensure_interface_exists(link.b)?;
            for ep in [link.a, link.b] {
                if let Some(&existing_link) = linked_ifaces.get(&(ep.device_id, ep.interface_id)) {
                    return Err(CoreError::InterfaceAlreadyLinked {
                        device: ep.device_id,
                        interface: ep.interface_id,
                        existing_link,
                    });
                }
                linked_ifaces.insert((ep.device_id, ep.interface_id), link.id);
            }
        }
        Ok(())
    }

    /// Export topology as deterministic pretty-printed JSON.
    pub fn to_json_pretty(&self) -> Result<String, CoreError> {
        let dto = TopologyDto {
            schema_version: TOPOLOGY_SCHEMA_VERSION,
            limits: self.limits.clone(),
            devices: self.devices.values().cloned().collect(),
            links: self.links.values().cloned().collect(),
        };
        serde_json::to_string_pretty(&dto).map_err(|e| CoreError::Serialization(e.to_string()))
    }

    /// Parse and validate a topology from JSON.
    pub fn from_json_str(raw: &str) -> Result<Self, CoreError> {
        let dto: TopologyDto =
            serde_json::from_str(raw).map_err(|e| CoreError::Serialization(e.to_string()))?;
        if dto.schema_version != TOPOLOGY_SCHEMA_VERSION {
            return Err(CoreError::UnsupportedSchemaVersion(dto.schema_version));
        }
        let mut topo = Self::new(dto.limits)?;
        for device in dto.devices {
            topo.add_device(device)?;
        }
        for link in dto.links {
            topo.add_link(link)?;
        }
        topo.validate()?;
        Ok(topo)
    }

    fn validate_new_device(&self, device: &DeviceConfig) -> Result<(), CoreError> {
        Self::validate_device_fields(device, &self.limits)?;
        for (&iface_id, iface) in &device.interfaces {
            if let Some(&(existing_device, existing_interface)) = self.mac_owners.get(&iface.mac) {
                return Err(CoreError::DuplicateMac {
                    mac: iface.mac,
                    existing_device,
                    existing_interface,
                });
            }
            if let Some(cidr) = iface.ipv4
                && let Some(&(existing_device, existing_interface)) =
                    self.ip_owners.get(&cidr.addr())
            {
                return Err(CoreError::DuplicateIp {
                    ip: cidr.addr(),
                    existing_device,
                    existing_interface,
                });
            }
            let _ = iface_id;
        }
        Ok(())
    }

    fn validate_device_fields(
        device: &DeviceConfig,
        limits: &ResourceLimits,
    ) -> Result<(), CoreError> {
        if device.name.trim().is_empty() {
            return Err(CoreError::EmptyName {
                entity: format!("device {}", device.id),
            });
        }
        if device.interfaces.len() > limits.max_interfaces_per_device {
            return Err(CoreError::LimitExceeded {
                resource: "interfaces_per_device",
                max: limits.max_interfaces_per_device,
            });
        }
        let mut local_macs = BTreeSet::new();
        let mut local_ips = BTreeSet::new();
        let local_subnets: Vec<Ipv4Cidr> =
            device.interfaces.values().filter_map(|i| i.ipv4).collect();

        for (&key, iface) in &device.interfaces {
            if key != iface.id {
                return Err(CoreError::MismatchedInterfaceId {
                    device: device.id,
                    key,
                    config_id: iface.id,
                });
            }
            if iface.name.trim().is_empty() {
                return Err(CoreError::EmptyName {
                    entity: format!("interface {} on device {}", iface.id, device.id),
                });
            }
            if !iface.mac.is_unicast() {
                return Err(CoreError::InvalidInterfaceMac {
                    device: device.id,
                    interface: iface.id,
                    mac: iface.mac,
                });
            }
            if !local_macs.insert(iface.mac) {
                return Err(CoreError::DuplicateMac {
                    mac: iface.mac,
                    existing_device: device.id,
                    existing_interface: iface.id,
                });
            }
            if let Some(cidr) = iface.ipv4
                && !local_ips.insert(cidr.addr())
            {
                return Err(CoreError::DuplicateIp {
                    ip: cidr.addr(),
                    existing_device: device.id,
                    existing_interface: iface.id,
                });
            }
            if let Some(gateway) = iface.default_gateway {
                let is_self = iface.ipv4.is_some_and(|c| c.addr() == gateway);
                let in_local_subnet = local_subnets.iter().any(|c| c.contains(gateway));
                if is_self || !in_local_subnet {
                    return Err(CoreError::InvalidGateway {
                        device: device.id,
                        interface: iface.id,
                        gateway,
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_link_params(&self, link: &LinkConfig) -> Result<(), CoreError> {
        if link.bandwidth_bps == 0 {
            return Err(CoreError::InvalidBandwidth {
                link: link.id,
                bandwidth_bps: link.bandwidth_bps,
            });
        }
        if link.loss_ppm > MAX_LOSS_PPM {
            return Err(CoreError::InvalidLossPpm {
                link: link.id,
                loss_ppm: link.loss_ppm,
            });
        }
        if link.queue_capacity_packets == 0
            || link.queue_capacity_bytes == 0
            || link.queue_capacity_packets > self.limits.max_tx_queue_packets
            || link.queue_capacity_bytes > self.limits.max_tx_queue_bytes
        {
            return Err(CoreError::InvalidQueueCapacity {
                link: link.id,
                packets: link.queue_capacity_packets,
                bytes: link.queue_capacity_bytes,
            });
        }
        Ok(())
    }

    fn ensure_interface_exists(&self, endpoint: LinkEndpoint) -> Result<(), CoreError> {
        let Some(device) = self.devices.get(&endpoint.device_id) else {
            return Err(CoreError::UnknownDevice(endpoint.device_id));
        };
        if !device.interfaces.contains_key(&endpoint.interface_id) {
            return Err(CoreError::UnknownInterface {
                device: endpoint.device_id,
                interface: endpoint.interface_id,
            });
        }
        Ok(())
    }
}

impl PartialEq for Topology {
    fn eq(&self, other: &Self) -> bool {
        self.limits == other.limits && self.devices == other.devices && self.links == other.links
    }
}

impl Eq for Topology {}

impl Serialize for Topology {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let dto = TopologyDto {
            schema_version: TOPOLOGY_SCHEMA_VERSION,
            limits: self.limits.clone(),
            devices: self.devices.values().cloned().collect(),
            links: self.links.values().cloned().collect(),
        };
        dto.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Topology {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let dto = TopologyDto::deserialize(deserializer)?;
        if dto.schema_version != TOPOLOGY_SCHEMA_VERSION {
            return Err(serde::de::Error::custom(
                CoreError::UnsupportedSchemaVersion(dto.schema_version),
            ));
        }
        let mut topo = Self::new(dto.limits).map_err(serde::de::Error::custom)?;
        for device in dto.devices {
            topo.add_device(device).map_err(serde::de::Error::custom)?;
        }
        for link in dto.links {
            topo.add_link(link).map_err(serde::de::Error::custom)?;
        }
        topo.validate().map_err(serde::de::Error::custom)?;
        Ok(topo)
    }
}
