//! Integration and property-based tests for `imperium-core`.

use imperium_core::{
    CoreError, DeviceConfig, DeviceId, DeviceKind, InterfaceConfig, InterfaceId, Ipv4Cidr,
    LinkConfig, LinkEndpoint, LinkId, MAX_LOSS_PPM, MacAddr, ResourceLimits, SimTime, Topology,
};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_iface(
    id: u32,
    name: &str,
    mac: &str,
    ipv4: Option<&str>,
    gw: Option<&str>,
) -> Result<InterfaceConfig, Box<dyn std::error::Error>> {
    Ok(InterfaceConfig {
        id: InterfaceId(id),
        name: name.to_string(),
        mac: mac.parse()?,
        ipv4: ipv4.map(str::parse).transpose()?,
        default_gateway: gw.map(str::parse).transpose()?,
        admin_up: true,
    })
}

fn make_device(
    id: u32,
    name: &str,
    kind: DeviceKind,
    ifaces: Vec<InterfaceConfig>,
) -> DeviceConfig {
    let mut interfaces = BTreeMap::new();
    for iface in ifaces {
        interfaces.insert(iface.id, iface);
    }
    DeviceConfig {
        id: DeviceId(id),
        name: name.to_string(),
        kind,
        processing_delay_ns: 1_000,
        buffer_capacity_packets: 64,
        buffer_capacity_bytes: 65_536,
        admin_up: true,
        interfaces,
    }
}

fn make_link(id: u32, a_dev: u32, a_iface: u32, b_dev: u32, b_iface: u32) -> LinkConfig {
    LinkConfig {
        id: LinkId(id),
        a: LinkEndpoint {
            device_id: DeviceId(a_dev),
            interface_id: InterfaceId(a_iface),
        },
        b: LinkEndpoint {
            device_id: DeviceId(b_dev),
            interface_id: InterfaceId(b_iface),
        },
        bandwidth_bps: 100_000_000,
        propagation_delay_ns: 1_000_000,
        max_jitter_ns: 0,
        loss_ppm: 0,
        queue_capacity_packets: 32,
        queue_capacity_bytes: 65_536,
        admin_up: true,
    }
}

#[test]
fn sim_time_conversions_and_overflow() -> TestResult {
    assert_eq!(SimTime::ZERO.as_nanos(), 0);
    assert_eq!(SimTime::from_micros(5).as_nanos(), 5_000);
    assert_eq!(SimTime::from_millis(2).as_nanos(), 2_000_000);
    assert_eq!(SimTime::from_secs(3).as_nanos(), 3_000_000_000);

    let max = SimTime(u64::MAX);
    assert!(matches!(
        max.checked_add_ns(1),
        Err(CoreError::TimeOverflow)
    ));
    assert_eq!(SimTime(10).saturating_sub(SimTime(25)), SimTime::ZERO);
    Ok(())
}

#[test]
fn mac_addr_parsing_classification_and_serde() -> TestResult {
    let mac: MacAddr = "02:00:00:00:00:0a".parse()?;
    assert_eq!(mac.to_string(), "02:00:00:00:00:0a");
    assert!(mac.is_unicast());
    assert!(!mac.is_multicast());
    assert!(!mac.is_broadcast());

    assert!(MacAddr::BROADCAST.is_broadcast());
    assert!(MacAddr::BROADCAST.is_multicast());
    assert!(MacAddr::ZERO.is_zero());

    let json = serde_json::to_string(&mac)?;
    assert_eq!(json, "\"02:00:00:00:00:0a\"");
    let decoded: MacAddr = serde_json::from_str(&json)?;
    assert_eq!(decoded, mac);

    assert!("02:00:00:00:00".parse::<MacAddr>().is_err());
    assert!("02:zz:00:00:00:01".parse::<MacAddr>().is_err());
    Ok(())
}

#[test]
fn ipv4_cidr_validation_network_and_containment() -> TestResult {
    let cidr: Ipv4Cidr = "192.168.10.42/24".parse()?;
    assert_eq!(cidr.addr(), Ipv4Addr::new(192, 168, 10, 42));
    assert_eq!(cidr.prefix_len(), 24);
    assert_eq!(cidr.mask(), Ipv4Addr::new(255, 255, 255, 0));
    assert_eq!(cidr.network(), Ipv4Addr::new(192, 168, 10, 0));
    assert_eq!(cidr.broadcast(), Ipv4Addr::new(192, 168, 10, 255));
    assert!(cidr.contains(Ipv4Addr::new(192, 168, 10, 1)));
    assert!(!cidr.contains(Ipv4Addr::new(192, 168, 11, 1)));

    let peer: Ipv4Cidr = "192.168.10.99/24".parse()?;
    assert!(cidr.same_subnet(peer));

    let default_route: Ipv4Cidr = "0.0.0.0/0".parse()?;
    assert_eq!(default_route.mask(), Ipv4Addr::new(0, 0, 0, 0));
    assert!(default_route.contains(Ipv4Addr::new(8, 8, 8, 8)));

    let host_route: Ipv4Cidr = "10.0.0.5/32".parse()?;
    assert!(host_route.contains(Ipv4Addr::new(10, 0, 0, 5)));
    assert!(!host_route.contains(Ipv4Addr::new(10, 0, 0, 6)));

    assert!("10.0.0.1/33".parse::<Ipv4Cidr>().is_err());
    assert!("10.0.0.1".parse::<Ipv4Cidr>().is_err());

    let json = serde_json::to_string(&cidr)?;
    assert_eq!(json, "\"192.168.10.42/24\"");
    let decoded: Ipv4Cidr = serde_json::from_str(&json)?;
    assert_eq!(decoded, cidr);
    Ok(())
}

#[test]
fn topology_valid_round_trip_and_sorted_neighbors() -> TestResult {
    let mut topo = Topology::new(ResourceLimits::default())?;
    let r1 = make_device(
        1,
        "rtr-1",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:01:01", Some("10.0.1.1/24"), None)?,
            make_iface(2, "eth1", "02:00:00:00:01:02", Some("10.0.2.1/24"), None)?,
        ],
    );
    let c1 = make_device(
        2,
        "client-1",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.1.10/24"),
            Some("10.0.1.1"),
        )?],
    );
    let c2 = make_device(
        3,
        "client-2",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:03:01",
            Some("10.0.2.10/24"),
            Some("10.0.2.1"),
        )?],
    );

    topo.add_device(r1)?;
    topo.add_device(c1)?;
    topo.add_device(c2)?;

    // Add link 20 before link 10 to verify neighbor list is deterministically sorted by LinkId.
    topo.add_link(make_link(20, 1, 2, 3, 1))?;
    topo.add_link(make_link(10, 1, 1, 2, 1))?;
    topo.validate()?;

    let neighbors = topo.neighbors_of(DeviceId(1));
    assert_eq!(neighbors.len(), 2);
    assert_eq!(neighbors[0].link_id, LinkId(10));
    assert_eq!(neighbors[0].peer_device, DeviceId(2));
    assert_eq!(neighbors[1].link_id, LinkId(20));
    assert_eq!(neighbors[1].peer_device, DeviceId(3));

    let json = topo.to_json_pretty()?;
    let restored = Topology::from_json_str(&json)?;
    restored.validate()?;
    assert_eq!(restored.device_count(), 3);
    assert_eq!(restored.link_count(), 2);
    assert_eq!(restored.neighbors_of(DeviceId(1)), neighbors);
    Ok(())
}

#[test]
fn topology_rejects_invalid_configurations() -> TestResult {
    let limits = ResourceLimits {
        max_devices: 2,
        max_links: 2,
        ..ResourceLimits::default()
    };
    let mut topo = Topology::new(limits)?;

    // Empty name
    let bad_name = make_device(1, "   ", DeviceKind::Client, vec![]);
    assert!(matches!(
        topo.add_device(bad_name),
        Err(CoreError::EmptyName { .. })
    ));

    // Broadcast MAC on interface
    let bcast_mac = make_device(
        1,
        "bad-mac",
        DeviceKind::Client,
        vec![make_iface(1, "eth0", "ff:ff:ff:ff:ff:ff", None, None)?],
    );
    assert!(matches!(
        topo.add_device(bcast_mac),
        Err(CoreError::InvalidInterfaceMac { .. })
    ));

    // Valid device 1
    topo.add_device(make_device(
        1,
        "c1",
        DeviceKind::Client,
        vec![
            make_iface(1, "eth0", "02:00:00:00:01:01", Some("10.0.0.1/24"), None)?,
            make_iface(2, "eth1", "02:00:00:00:01:02", Some("10.0.1.1/24"), None)?,
        ],
    ))?;

    // Duplicate MAC across topology
    let dup_mac = make_device(
        2,
        "c2",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.0.0.2/24"),
            None,
        )?],
    );
    assert!(matches!(
        topo.add_device(dup_mac),
        Err(CoreError::DuplicateMac { .. })
    ));

    // Duplicate IPv4 across topology
    let dup_ip = make_device(
        2,
        "c2",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.0.1/24"),
            None,
        )?],
    );
    assert!(matches!(
        topo.add_device(dup_ip),
        Err(CoreError::DuplicateIp { .. })
    ));

    // Gateway not in any local subnet
    let bad_gw = make_device(
        2,
        "c2",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.0.2/24"),
            Some("192.168.1.1"),
        )?],
    );
    assert!(matches!(
        topo.add_device(bad_gw),
        Err(CoreError::InvalidGateway { .. })
    ));

    // Valid device 2
    topo.add_device(make_device(
        2,
        "c2",
        DeviceKind::Client,
        vec![
            make_iface(1, "eth0", "02:00:00:00:02:01", Some("10.0.0.2/24"), None)?,
            make_iface(2, "eth1", "02:00:00:00:02:02", Some("10.0.1.2/24"), None)?,
        ],
    ))?;

    // Exceeds max_devices
    let c3 = make_device(3, "c3", DeviceKind::Client, vec![]);
    assert!(matches!(
        topo.add_device(c3),
        Err(CoreError::LimitExceeded { .. })
    ));

    // Self-loop link
    assert!(matches!(
        topo.add_link(make_link(1, 1, 1, 1, 2)),
        Err(CoreError::SelfLoopLink(LinkId(1)))
    ));

    // Dangling endpoint
    assert!(matches!(
        topo.add_link(make_link(1, 1, 1, 99, 1)),
        Err(CoreError::UnknownDevice(DeviceId(99)))
    ));

    // Zero bandwidth
    let mut zero_bw = make_link(1, 1, 1, 2, 1);
    zero_bw.bandwidth_bps = 0;
    assert!(matches!(
        topo.add_link(zero_bw),
        Err(CoreError::InvalidBandwidth { .. })
    ));

    // loss_ppm > 1_000_000
    let mut bad_loss = make_link(1, 1, 1, 2, 1);
    bad_loss.loss_ppm = MAX_LOSS_PPM + 1;
    assert!(matches!(
        topo.add_link(bad_loss),
        Err(CoreError::InvalidLossPpm { .. })
    ));

    // Zero queue capacity
    let mut zero_q = make_link(1, 1, 1, 2, 1);
    zero_q.queue_capacity_packets = 0;
    assert!(matches!(
        topo.add_link(zero_q),
        Err(CoreError::InvalidQueueCapacity { .. })
    ));

    // Add valid link then try attaching a second link to the same interface
    topo.add_link(make_link(1, 1, 1, 2, 1))?;
    assert!(matches!(
        topo.add_link(make_link(2, 1, 1, 2, 2)),
        Err(CoreError::InterfaceAlreadyLinked { .. })
    ));

    Ok(())
}

#[test]
fn topology_remove_device_cascades_attached_links() -> TestResult {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "a",
        DeviceKind::Client,
        vec![make_iface(1, "eth0", "02:00:00:00:01:01", None, None)?],
    ))?;
    topo.add_device(make_device(
        2,
        "b",
        DeviceKind::Client,
        vec![make_iface(1, "eth0", "02:00:00:00:02:01", None, None)?],
    ))?;
    topo.add_link(make_link(7, 1, 1, 2, 1))?;

    let removed_links = topo.remove_device(DeviceId(1))?;
    assert_eq!(removed_links, vec![LinkId(7)]);
    assert_eq!(topo.device_count(), 1);
    assert_eq!(topo.link_count(), 0);
    assert!(topo.neighbors_of(DeviceId(2)).is_empty());
    Ok(())
}

proptest! {
    #[test]
    fn mac_round_trip(bytes in any::<[u8; 6]>()) {
        let mac = MacAddr::new(bytes);
        let parsed: Result<MacAddr, _> = mac.to_string().parse();
        prop_assert_eq!(parsed.ok(), Some(mac));
    }

    #[test]
    fn cidr_contains_network_and_broadcast(octets in any::<[u8; 4]>(), prefix in 0u8..=32) {
        let addr = Ipv4Addr::from(octets);
        if let Ok(cidr) = Ipv4Cidr::new(addr, prefix) {
            prop_assert!(cidr.contains(addr));
            prop_assert!(cidr.contains(cidr.network()));
            prop_assert!(cidr.contains(cidr.broadcast()));
            let parsed: Result<Ipv4Cidr, _> = cidr.to_string().parse();
            prop_assert_eq!(parsed.ok(), Some(cidr));
        } else {
            prop_assert!(false, "valid prefix 0..=32 should succeed");
        }
    }

    #[test]
    fn sim_time_add_never_wraps(a in any::<u64>(), b in any::<u64>()) {
        let ta = SimTime(a);
        match ta.checked_add_ns(b) {
            Ok(sum) => {
                prop_assert!(sum >= ta);
                prop_assert_eq!(sum.as_nanos(), a + b);
            }
            Err(CoreError::TimeOverflow) => {
                prop_assert!(a.checked_add(b).is_none());
            }
            Err(other) => prop_assert!(false, "unexpected error: {other}"),
        }
    }
}
