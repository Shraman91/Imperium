//! Integration tests for Phase 2 Layer 2 protocols, switching, hubs, and dynamic ARP.

use imperium_core::{
    DeviceConfig, DeviceId, DeviceKind, DropReason, InterfaceConfig, InterfaceId, LinkConfig,
    LinkEndpoint, LinkId, MacAddr, ResourceLimits, SimTime, Topology,
};
use imperium_engine::TopologyMutation;
use imperium_net::{
    ARP_WIRE_LEN, ArpConfig, ArpOperation, ArpPacket, ETHERNET_HEADER_LEN, EtherType,
    EthernetFrame, EthernetHeader, L2Network, L2SendOutcome, MAX_ETHERNET_PAYLOAD, NetError,
    SwitchConfig, SwitchState,
};
use std::collections::BTreeMap;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_iface(
    id: u32,
    name: &str,
    mac: &str,
    ipv4: Option<&str>,
) -> Result<InterfaceConfig, Box<dyn std::error::Error>> {
    Ok(InterfaceConfig {
        id: InterfaceId(id),
        name: name.to_string(),
        mac: mac.parse()?,
        ipv4: ipv4.map(str::parse).transpose()?,
        default_gateway: None,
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
        processing_delay_ns: 0,
        buffer_capacity_packets: 64,
        buffer_capacity_bytes: 65_536,
        admin_up: true,
        interfaces,
    }
}

fn make_link(id: u32, a_dev: u32, a_if: u32, b_dev: u32, b_if: u32) -> LinkConfig {
    LinkConfig {
        id: LinkId(id),
        a: LinkEndpoint {
            device_id: DeviceId(a_dev),
            interface_id: InterfaceId(a_if),
        },
        b: LinkEndpoint {
            device_id: DeviceId(b_dev),
            interface_id: InterfaceId(b_if),
        },
        bandwidth_bps: 100_000_000,
        propagation_delay_ns: 1_000_000,
        max_jitter_ns: 0,
        loss_ppm: 0,
        queue_capacity_packets: 64,
        queue_capacity_bytes: 131_072,
        admin_up: true,
    }
}

/// Build `h1(1) -- sw(10) -- h2(2)` and `sw(10) -- h3(3)` all in `10.0.1.0/24`.
fn build_single_switch_lan(
    center_kind: DeviceKind,
) -> Result<Topology, Box<dyn std::error::Error>> {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "host-a",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.0.1.10/24"),
        )?],
    ))?;
    topo.add_device(make_device(
        2,
        "host-b",
        DeviceKind::Server,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.1.20/24"),
        )?],
    ))?;
    topo.add_device(make_device(
        3,
        "host-c",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:03:01",
            Some("10.0.1.30/24"),
        )?],
    ))?;
    topo.add_device(make_device(
        10,
        "core-l2",
        center_kind,
        vec![
            make_iface(1, "p1", "02:00:00:00:10:01", None)?,
            make_iface(2, "p2", "02:00:00:00:10:02", None)?,
            make_iface(3, "p3", "02:00:00:00:10:03", None)?,
        ],
    ))?;
    topo.add_link(make_link(1, 1, 1, 10, 1))?;
    topo.add_link(make_link(2, 2, 1, 10, 2))?;
    topo.add_link(make_link(3, 3, 1, 10, 3))?;
    Ok(topo)
}

#[test]
fn ethernet_frame_encode_decode_and_bounds() -> TestResult {
    let frame = EthernetFrame {
        header: EthernetHeader {
            dst_mac: "02:00:00:00:02:01".parse()?,
            src_mac: "02:00:00:00:01:01".parse()?,
            ethertype: EtherType::Ipv4,
        },
        payload: b"hello-l2".to_vec(),
    };
    let wire = frame.encode()?;
    assert_eq!(wire.len(), ETHERNET_HEADER_LEN + 8);
    let decoded = EthernetFrame::decode(&wire)?;
    assert_eq!(decoded, frame);

    assert!(matches!(
        EthernetFrame::decode(&[0u8; ETHERNET_HEADER_LEN - 1]),
        Err(NetError::TruncatedFrame { .. })
    ));

    let huge = EthernetFrame {
        header: frame.header,
        payload: vec![0xaa; MAX_ETHERNET_PAYLOAD + 1],
    };
    assert!(matches!(
        huge.encode(),
        Err(NetError::PayloadTooLarge { .. })
    ));
    Ok(())
}

#[test]
fn arp_packet_encode_decode_and_validation() -> TestResult {
    let arp = ArpPacket {
        op: ArpOperation::Request,
        sender_mac: "02:00:00:00:01:01".parse()?,
        sender_ip: "10.0.1.10".parse()?,
        target_mac: MacAddr::ZERO,
        target_ip: "10.0.1.20".parse()?,
    };
    let wire = arp.encode();
    assert_eq!(wire.len(), ARP_WIRE_LEN);
    let decoded = ArpPacket::decode(&wire)?;
    assert_eq!(decoded, arp);

    let mut bad_op = wire;
    bad_op[7] = 9;
    assert!(matches!(
        ArpPacket::decode(&bad_op),
        Err(NetError::InvalidArpPacket(_))
    ));
    assert!(matches!(
        ArpPacket::decode(&[0u8; 10]),
        Err(NetError::InvalidArpPacket(_))
    ));
    Ok(())
}

#[test]
fn hub_floods_all_other_ports_without_learning() -> TestResult {
    let topo = build_single_switch_lan(DeviceKind::Hub)?;
    let mut net = L2Network::new(topo, 1, SwitchConfig::default(), ArpConfig::default())?;

    net.send_raw_ethernet(
        DeviceId(1),
        InterfaceId(1),
        "02:00:00:00:02:01".parse()?,
        EtherType::Ipv4,
        b"ping".to_vec(),
    )?;
    net.run_to_idle(1_000)?;

    // Host B accepts its matching unicast frame; Host C drops the non-matching unicast copy
    // received because the hub repeats blindly onto every other port.
    assert_eq!(net.delivered_frames().len(), 1);
    assert_eq!(net.delivered_frames()[0].device_id, DeviceId(2));
    assert!(net.engine().stats().packets_received >= 3); // hub + host-b + host-c
    assert!(net.switch_mac_table(DeviceId(10)).is_none());
    Ok(())
}

#[test]
fn switch_learns_macs_isolates_known_unicast_and_handles_move_and_aging() -> TestResult {
    let topo = build_single_switch_lan(DeviceKind::Switch)?;
    let sw_cfg = SwitchConfig {
        mac_aging_ns: SimTime::from_secs(10).as_nanos(),
        max_mac_entries: 16,
    };
    let mut net = L2Network::new(topo, 7, sw_cfg, ArpConfig::default())?;

    let mac_a: MacAddr = "02:00:00:00:01:01".parse()?;
    let mac_b: MacAddr = "02:00:00:00:02:01".parse()?;

    // 1. Unknown unicast from A -> B floods both port 2 (B) and port 3 (C); switch learns A on p1.
    net.send_raw_ethernet(
        DeviceId(1),
        InterfaceId(1),
        mac_b,
        EtherType::Ipv4,
        b"m1".to_vec(),
    )?;
    net.run_to_idle(1_000)?;
    let rx_after_flood = net.engine().stats().packets_received;
    // A->sw (1), sw->B (2), sw->C (3)
    assert_eq!(rx_after_flood, 3);
    assert_eq!(
        net.switch_mac_table(DeviceId(10))
            .and_then(|t| t.get(&mac_a))
            .map(|e| e.interface_id),
        Some(InterfaceId(1))
    );

    // 2. Reply from B -> A uses learned port p1 ONLY; C receives 0 frames.
    net.send_raw_ethernet(
        DeviceId(2),
        InterfaceId(1),
        mac_a,
        EtherType::Ipv4,
        b"m2".to_vec(),
    )?;
    net.run_to_idle(1_000)?;
    // B->sw (4), sw->A (5) — only 2 arrivals!
    assert_eq!(net.engine().stats().packets_received, 5);
    assert_eq!(
        net.switch_mac_table(DeviceId(10))
            .and_then(|t| t.get(&mac_b))
            .map(|e| e.interface_id),
        Some(InterfaceId(2))
    );

    // 3. MAC move: unplug host-a from sw:p1 and host-c from sw:p3, then replug host-a into sw:p3
    // via deterministic topology mutations -> switch updates mapping for mac_a to p3.
    let move_at = net.engine().clock().now();
    net.schedule_mutation(move_at, TopologyMutation::RemoveLink { link_id: LinkId(1) })?;
    net.schedule_mutation(move_at, TopologyMutation::RemoveLink { link_id: LinkId(3) })?;
    net.schedule_mutation(
        move_at,
        TopologyMutation::AddLink {
            link: make_link(4, 1, 1, 10, 3),
        },
    )?;
    net.run_to_idle(100)?;
    net.send_raw_ethernet(
        DeviceId(1),
        InterfaceId(1),
        mac_b,
        EtherType::Ipv4,
        b"moved".to_vec(),
    )?;
    net.run_to_idle(1_000)?;
    assert_eq!(
        net.switch_mac_table(DeviceId(10))
            .and_then(|t| t.get(&mac_a))
            .map(|e| e.interface_id),
        Some(InterfaceId(3))
    );

    // 4. Advance beyond MAC aging (10s) via scheduled control timer; table expires.
    let later = net
        .engine()
        .clock()
        .now()
        .checked_add_ns(SimTime::from_secs(11).as_nanos())?;
    net.engine_mut()
        .schedule_control_timer(later, DeviceId(10), "mac-age".to_string())?;
    net.run_to_idle(1_000)?;
    assert!(
        net.switch_mac_table(DeviceId(10))
            .is_some_and(BTreeMap::is_empty),
        "expected MAC entries to expire after 10s virtual aging"
    );
    Ok(())
}

#[test]
fn arp_resolves_dynamically_flushes_hold_queue_caches_and_expires() -> TestResult {
    let topo = build_single_switch_lan(DeviceKind::Switch)?;
    let arp_cfg = ArpConfig {
        cache_ttl_ns: SimTime::from_secs(5).as_nanos(),
        retry_interval_ns: SimTime::from_millis(500).as_nanos(),
        max_retries: 2,
        max_cache_entries: 64,
        max_hold_per_ip: 8,
    };
    let mut net = L2Network::new(topo, 42, SwitchConfig::default(), arp_cfg)?;

    let ip_b = "10.0.1.20".parse()?;
    let outcome1 = net.send_l2_payload_to_ip(
        DeviceId(1),
        InterfaceId(1),
        ip_b,
        EtherType::Ipv4,
        b"first".to_vec(),
    )?;
    let outcome2 = net.send_l2_payload_to_ip(
        DeviceId(1),
        InterfaceId(1),
        ip_b,
        EtherType::Ipv4,
        b"second".to_vec(),
    )?;
    assert!(matches!(outcome1, L2SendOutcome::QueuedForArp { .. }));
    assert!(matches!(outcome2, L2SendOutcome::QueuedForArp { .. }));

    net.run_to_idle(1_000)?;

    // Both held frames must flush in exact FIFO order after ARP reply.
    let payloads: Vec<&[u8]> = net
        .delivered_frames()
        .iter()
        .filter(|f| f.device_id == DeviceId(2) && f.ethertype == EtherType::Ipv4)
        .map(|f| f.payload.as_slice())
        .collect();
    assert_eq!(payloads, vec![b"first".as_slice(), b"second".as_slice()]);
    assert_eq!(net.arp_requests_sent(), 1);

    // Subsequent send hits ARP cache directly with no extra ARP request.
    let outcome3 = net.send_l2_payload_to_ip(
        DeviceId(1),
        InterfaceId(1),
        ip_b,
        EtherType::Ipv4,
        b"cached".to_vec(),
    )?;
    assert!(matches!(outcome3, L2SendOutcome::Transmitted { .. }));
    net.run_to_idle(1_000)?;
    assert_eq!(net.arp_requests_sent(), 1);

    // Advance clock past 5s ARP TTL using a control timer, then send again -> must re-ARP.
    let expire_at = net
        .engine()
        .clock()
        .now()
        .checked_add_ns(SimTime::from_secs(6).as_nanos())?;
    net.engine_mut()
        .schedule_control_timer(expire_at, DeviceId(1), "tick".to_string())?;
    net.run_to_idle(100)?;
    let outcome4 = net.send_l2_payload_to_ip(
        DeviceId(1),
        InterfaceId(1),
        ip_b,
        EtherType::Ipv4,
        b"after-expiry".to_vec(),
    )?;
    assert!(matches!(outcome4, L2SendOutcome::QueuedForArp { .. }));
    net.run_to_idle(1_000)?;
    assert_eq!(net.arp_requests_sent(), 2);
    Ok(())
}

#[test]
fn arp_timeout_and_hold_queue_overflow_drop_explicitly() -> TestResult {
    let topo = build_single_switch_lan(DeviceKind::Switch)?;
    let arp_cfg = ArpConfig {
        cache_ttl_ns: SimTime::from_secs(60).as_nanos(),
        retry_interval_ns: SimTime::from_millis(100).as_nanos(),
        max_retries: 2,
        max_cache_entries: 64,
        max_hold_per_ip: 2,
    };
    let mut net = L2Network::new(topo, 19, SwitchConfig::default(), arp_cfg)?;

    let missing_ip = "10.0.1.99".parse()?;
    for i in 0..3u8 {
        let _ = net.send_l2_payload_to_ip(
            DeviceId(1),
            InterfaceId(1),
            missing_ip,
            EtherType::Ipv4,
            vec![i],
        )?;
    }
    net.run_to_idle(1_000)?;

    // 1 dropped on hold-queue overflow (QueueFull), 2 dropped after max_retries (ArpTimeout).
    assert_eq!(
        net.engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::QueueFull),
        Some(&1)
    );
    assert_eq!(
        net.engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::ArpTimeout),
        Some(&2)
    );
    // Initial request + 2 retries = 3 ARP requests total.
    assert_eq!(net.arp_requests_sent(), 3);
    Ok(())
}

#[test]
fn non_local_destination_ip_rejected_without_phase3_routing() -> TestResult {
    let topo = build_single_switch_lan(DeviceKind::Switch)?;
    let mut net = L2Network::new(topo, 1, SwitchConfig::default(), ArpConfig::default())?;
    let err = net.send_l2_payload_to_ip(
        DeviceId(1),
        InterfaceId(1),
        "192.168.50.1".parse()?,
        EtherType::Ipv4,
        b"remote".to_vec(),
    );
    assert!(matches!(err, Err(NetError::NonLocalDestination { .. })));
    Ok(())
}

#[test]
fn multi_switch_topology_replay_and_snapshot_are_deterministic() -> TestResult {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "h1",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.2.0.1/24"),
        )?],
    ))?;
    topo.add_device(make_device(
        2,
        "h2",
        DeviceKind::Server,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.2.0.2/24"),
        )?],
    ))?;
    topo.add_device(make_device(
        10,
        "sw1",
        DeviceKind::Switch,
        vec![
            make_iface(1, "p1", "02:00:00:00:10:01", None)?,
            make_iface(2, "p2", "02:00:00:00:10:02", None)?,
        ],
    ))?;
    topo.add_device(make_device(
        11,
        "sw2",
        DeviceKind::Switch,
        vec![
            make_iface(1, "p1", "02:00:00:00:11:01", None)?,
            make_iface(2, "p2", "02:00:00:00:11:02", None)?,
        ],
    ))?;
    topo.add_link(make_link(1, 1, 1, 10, 1))?;
    topo.add_link(make_link(2, 10, 2, 11, 1))?;
    topo.add_link(make_link(3, 11, 2, 2, 1))?;

    let run = |split: bool| -> Result<String, Box<dyn std::error::Error>> {
        let mut net = L2Network::new(
            topo.clone(),
            2026,
            SwitchConfig::default(),
            ArpConfig::default(),
        )?;
        net.send_l2_payload_to_ip(
            DeviceId(1),
            InterfaceId(1),
            "10.2.0.2".parse()?,
            EtherType::Ipv4,
            b"multi-sw".to_vec(),
        )?;
        net.schedule_mutation(
            SimTime::from_millis(50),
            TopologyMutation::SetLinkAdminUp {
                link_id: LinkId(2),
                admin_up: false,
            },
        )?;
        if split {
            for _ in 0..5 {
                assert!(net.step()?);
            }
            let snap_json = serde_json::to_string(&net.snapshot())?;
            let restored = serde_json::from_str(&snap_json)?;
            net = L2Network::restore(restored)?;
        }
        net.run_to_idle(1_000)?;
        Ok(net.state_hash()?)
    };

    let h1 = run(false)?;
    let h2 = run(false)?;
    let h_split = run(true)?;
    assert_eq!(h1, h2);
    assert_eq!(h1, h_split);
    Ok(())
}

#[test]
fn switch_mac_table_evicts_oldest_deterministically() -> TestResult {
    let mut sw = SwitchState::new(SwitchConfig {
        mac_aging_ns: SimTime::from_secs(300).as_nanos(),
        max_mac_entries: 2,
    });
    let up = [InterfaceId(1), InterfaceId(2), InterfaceId(3)];
    let m1: MacAddr = "02:00:00:00:00:01".parse()?;
    let m2: MacAddr = "02:00:00:00:00:02".parse()?;
    let m3: MacAddr = "02:00:00:00:00:03".parse()?;

    let _ = sw.process_frame(
        InterfaceId(1),
        m1,
        MacAddr::BROADCAST,
        &up,
        SimTime::from_secs(1),
    );
    let _ = sw.process_frame(
        InterfaceId(2),
        m2,
        MacAddr::BROADCAST,
        &up,
        SimTime::from_secs(2),
    );
    let _ = sw.process_frame(
        InterfaceId(3),
        m3,
        MacAddr::BROADCAST,
        &up,
        SimTime::from_secs(3),
    );

    assert_eq!(sw.mac_table().len(), 2);
    assert!(!sw.mac_table().contains_key(&m1));
    assert!(sw.mac_table().contains_key(&m2));
    assert!(sw.mac_table().contains_key(&m3));
    Ok(())
}
