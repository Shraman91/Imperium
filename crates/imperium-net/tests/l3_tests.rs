//! Integration and property-based tests for Phase 3 IPv4, ICMP, routing, and virtual CLI.

use imperium_core::{
    DeviceConfig, DeviceId, DeviceKind, DropReason, InterfaceConfig, InterfaceId, Ipv4Cidr,
    LinkConfig, LinkEndpoint, LinkId, ResourceLimits, SimTime, Topology,
};
use imperium_engine::TopologyMutation;
use imperium_net::{
    ArpConfig, BellmanFordConfig, CliCommand, CliError, ICMP_HEADER_LEN, IPV4_HEADER_LEN,
    IcmpPacket, IpProtocol, Ipv4Header, Ipv4Packet, MAX_IPV4_PAYLOAD, NetError, NetworkSim,
    RouteOrigin, RoutingTable, SwitchConfig, bellman_ford_converge, bfs_reachability,
    dijkstra_shortest_paths, parse_cli_command,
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
        processing_delay_ns: 0,
        buffer_capacity_packets: 64,
        buffer_capacity_bytes: 65_536,
        admin_up: true,
        interfaces,
    }
}

fn make_link(id: u32, a_dev: u32, a_if: u32, b_dev: u32, b_if: u32, prop_ms: u64) -> LinkConfig {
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
        propagation_delay_ns: SimTime::from_millis(prop_ms).as_nanos(),
        max_jitter_ns: 0,
        loss_ppm: 0,
        queue_capacity_packets: 64,
        queue_capacity_bytes: 131_072,
        admin_up: true,
    }
}

/// Build `Client A(1) -- Switch(10) -- Router 1(2) -- Router 2(3) -- Server B(4)`.
fn build_two_router_topology() -> Result<Topology, Box<dyn std::error::Error>> {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "client-a",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.0.1.10/24"),
            Some("10.0.1.1"),
        )?],
    ))?;
    topo.add_device(make_device(
        10,
        "sw-1",
        DeviceKind::Switch,
        vec![
            make_iface(1, "p1", "02:00:00:00:10:01", None, None)?,
            make_iface(2, "p2", "02:00:00:00:10:02", None, None)?,
        ],
    ))?;
    topo.add_device(make_device(
        2,
        "rtr-1",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:02:01", Some("10.0.1.1/24"), None)?,
            make_iface(2, "eth1", "02:00:00:00:02:02", Some("10.0.2.1/30"), None)?,
        ],
    ))?;
    topo.add_device(make_device(
        3,
        "rtr-2",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:03:01", Some("10.0.2.2/30"), None)?,
            make_iface(2, "eth1", "02:00:00:00:03:02", Some("10.0.3.1/24"), None)?,
        ],
    ))?;
    topo.add_device(make_device(
        4,
        "server-b",
        DeviceKind::Server,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:04:01",
            Some("10.0.3.10/24"),
            Some("10.0.3.1"),
        )?],
    ))?;

    topo.add_link(make_link(1, 1, 1, 10, 1, 1))?;
    topo.add_link(make_link(2, 10, 2, 2, 1, 1))?;
    topo.add_link(make_link(3, 2, 2, 3, 1, 5))?;
    topo.add_link(make_link(4, 3, 2, 4, 1, 2))?;
    Ok(topo)
}

#[test]
fn ipv4_and_icmp_wire_codecs_validate_bounds() -> TestResult {
    let icmp = IcmpPacket::EchoRequest {
        id: 0x1234,
        seq: 7,
        payload: b"imp".to_vec(),
    };
    let icmp_bytes = icmp.encode();
    assert_eq!(icmp_bytes.len(), ICMP_HEADER_LEN + 3);
    assert_eq!(IcmpPacket::decode(&icmp_bytes)?, icmp);

    let pkt = Ipv4Packet {
        header: Ipv4Header {
            ttl: 64,
            protocol: IpProtocol::Icmp,
            src_ip: "10.0.1.10".parse()?,
            dst_ip: "10.0.3.10".parse()?,
        },
        payload: icmp_bytes,
    };
    let wire = pkt.encode()?;
    assert_eq!(wire.len(), IPV4_HEADER_LEN + ICMP_HEADER_LEN + 3);
    assert_eq!(Ipv4Packet::decode(&wire)?, pkt);

    let mut bad_ver = wire.clone();
    bad_ver[0] = 0x65; // version 6
    assert!(matches!(
        Ipv4Packet::decode(&bad_ver),
        Err(NetError::InvalidIpv4Packet(_))
    ));

    let huge = Ipv4Packet {
        header: pkt.header,
        payload: vec![0u8; MAX_IPV4_PAYLOAD + 1],
    };
    assert!(matches!(
        huge.encode(),
        Err(NetError::PayloadTooLarge { .. })
    ));

    let te = IcmpPacket::TimeExceeded {
        code: 0,
        original_src: "10.0.1.10".parse()?,
        original_dst: "10.0.3.10".parse()?,
        original_proto: 1,
        original_icmp_id: Some(9),
        original_icmp_seq: Some(2),
    };
    assert!(te.is_error());
    assert_eq!(IcmpPacket::decode(&te.encode())?, te);
    Ok(())
}

#[test]
fn lpm_routing_table_breaks_ties_deterministically() -> TestResult {
    let mut rt = RoutingTable::default();
    rt.add(
        "0.0.0.0/0".parse()?,
        Some("10.0.1.1".parse()?),
        InterfaceId(1),
        10,
        RouteOrigin::Static,
    );
    rt.add(
        "10.0.0.0/16".parse()?,
        Some("10.0.1.2".parse()?),
        InterfaceId(1),
        5,
        RouteOrigin::Static,
    );
    rt.add(
        "10.0.2.0/24".parse()?,
        Some("10.0.1.4".parse()?),
        InterfaceId(2),
        20,
        RouteOrigin::Static,
    );
    rt.add(
        "10.0.2.0/24".parse()?,
        Some("10.0.1.3".parse()?),
        InterfaceId(3),
        10,
        RouteOrigin::Static,
    );

    let hit = rt
        .longest_prefix_match("10.0.2.99".parse()?)
        .ok_or("expected route hit")?;
    assert_eq!(hit.prefix.prefix_len(), 24);
    assert_eq!(hit.metric, 10);
    assert_eq!(hit.next_hop, Some("10.0.1.3".parse()?));

    let fallback = rt
        .longest_prefix_match("8.8.8.8".parse()?)
        .ok_or("expected default route")?;
    assert_eq!(fallback.prefix.prefix_len(), 0);
    Ok(())
}

#[test]
fn cli_parser_rejects_shell_metacharacters_and_invalid_ranges() -> TestResult {
    assert_eq!(
        parse_cli_command("ping 10.0.3.10 -c 3 -t 16")?,
        CliCommand::Ping {
            target: "10.0.3.10".parse()?,
            count: 3,
            ttl: 16,
            interval_ms: 1_000,
            timeout_ms: 2_000,
        }
    );
    assert_eq!(
        parse_cli_command("traceroute 10.0.3.10 -m 10 -q 1")?,
        CliCommand::Traceroute {
            target: "10.0.3.10".parse()?,
            max_hops: 10,
            probes_per_hop: 1,
            timeout_ms: 2_000,
        }
    );
    assert_eq!(parse_cli_command("ip addr")?, CliCommand::IpAddr);
    assert_eq!(parse_cli_command("ip route")?, CliCommand::IpRoute);
    assert_eq!(parse_cli_command("arp")?, CliCommand::Arp);
    assert_eq!(
        parse_cli_command("show interfaces")?,
        CliCommand::ShowInterfaces
    );
    assert_eq!(
        parse_cli_command("show mac-table")?,
        CliCommand::ShowMacTable
    );
    assert_eq!(
        parse_cli_command("show routing-table")?,
        CliCommand::ShowRoutingTable
    );

    assert!(matches!(
        parse_cli_command("ping 10.0.3.10; rm -rf /"),
        Err(CliError::InvalidSyntax(_))
    ));
    assert!(matches!(
        parse_cli_command("ping 10.0.3.10 -c 999"),
        Err(CliError::OutOfRange { .. })
    ));
    assert!(matches!(
        parse_cli_command("bash -c id"),
        Err(CliError::UnknownCommand(_))
    ));
    Ok(())
}

#[test]
fn multi_subnet_ping_and_traceroute_traverse_dynamic_arp_and_routers() -> TestResult {
    let topo = build_two_router_topology()?;
    let mut sim = NetworkSim::new(topo, 2026, SwitchConfig::default(), ArpConfig::default())?;

    // Static routes on Router 1 and Router 2 (no oracle Dijkstra forwarding).
    sim.add_static_route(
        DeviceId(2),
        "10.0.3.0/24".parse()?,
        Some("10.0.2.2".parse()?),
        InterfaceId(2),
        10,
    )?;
    sim.add_static_route(
        DeviceId(3),
        "10.0.1.0/24".parse()?,
        Some("10.0.2.1".parse()?),
        InterfaceId(1),
        10,
    )?;

    let ping_res = sim.execute_cli(DeviceId(1), "ping 10.0.3.10 -c 2")?;
    assert!(ping_res.pending);
    sim.run_to_idle(5_000)?;

    let output = sim.cli_output(DeviceId(1)).join("\n");
    assert!(
        output.contains("from 10.0.3.10") && output.contains("ttl=62"),
        "unexpected ping output:\n{output}"
    );
    assert!(
        output.contains("2 packets transmitted, 2 received, 0% packet loss"),
        "unexpected ping stats:\n{output}"
    );
    // Dynamic ARP MUST have run across subnets!
    assert!(sim.arp_requests_sent() >= 3);

    // Traceroute reveals L3 hops ONLY (Switch is L2 and invisible).
    sim.execute_cli(DeviceId(1), "traceroute 10.0.3.10 -m 6 -q 1")?;
    sim.run_to_idle(5_000)?;
    let trace_out = sim.cli_output(DeviceId(1)).join("\n");
    assert!(
        trace_out.contains(" 1  10.0.1.1 "),
        "missing hop 1:\n{trace_out}"
    );
    assert!(
        trace_out.contains(" 2  10.0.2.2 "),
        "missing hop 2:\n{trace_out}"
    );
    assert!(
        trace_out.contains(" 3  10.0.3.10 "),
        "missing hop 3:\n{trace_out}"
    );

    // Inspection commands return virtual state only.
    let rt_out = sim
        .execute_cli(DeviceId(2), "show routing-table")?
        .lines
        .join("\n");
    assert!(rt_out.contains("10.0.3.0/24") && rt_out.contains("10.0.2.2"));
    Ok(())
}

#[test]
fn missing_route_emits_icmp_unreachable_and_bad_gateway_fails() -> TestResult {
    let topo = build_two_router_topology()?;
    let mut sim = NetworkSim::new(topo, 77, SwitchConfig::default(), ArpConfig::default())?;
    // Router 1 has NO static route to 10.0.3.0/24!
    sim.execute_cli(DeviceId(1), "ping 10.0.3.10 -c 1")?;
    sim.run_to_idle(2_000)?;
    let out = sim.cli_output(DeviceId(1)).join("\n");
    assert!(
        out.contains("Destination Unreachable") || out.contains("unreachable"),
        "expected ICMP Dest Unreachable, got:\n{out}"
    );
    assert!(
        sim.engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::NoRoute)
            .copied()
            .unwrap_or(0)
            >= 1
    );

    // Bad default gateway: client has wrong gateway 10.0.1.254 (no device answers ARP).
    let mut bad_topo = Topology::new(ResourceLimits::default())?;
    bad_topo.add_device(make_device(
        1,
        "client",
        DeviceKind::Client,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.0.1.10/24"),
            Some("10.0.1.254"),
        )?],
    ))?;
    bad_topo.add_device(make_device(
        2,
        "router",
        DeviceKind::Router,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.1.1/24"),
            None,
        )?],
    ))?;
    bad_topo.add_link(make_link(1, 1, 1, 2, 1, 1))?;
    let mut bad_sim = NetworkSim::new(
        bad_topo,
        77,
        SwitchConfig::default(),
        ArpConfig {
            retry_interval_ns: SimTime::from_millis(100).as_nanos(),
            max_retries: 1,
            ..ArpConfig::default()
        },
    )?;
    bad_sim.execute_cli(DeviceId(1), "ping 10.0.9.10 -c 1 -W 500")?;
    bad_sim.run_to_idle(2_000)?;
    assert_eq!(
        bad_sim
            .engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::ArpTimeout),
        Some(&1)
    );
    Ok(())
}

#[test]
fn routing_loop_terminates_via_ttl_expiry_and_icmp_time_exceeded() -> TestResult {
    let topo = build_two_router_topology()?;
    let mut sim = NetworkSim::new(topo, 33, SwitchConfig::default(), ArpConfig::default())?;

    // Intentional static routing loop between Router 1 and Router 2 for 10.99.0.0/24.
    sim.add_static_route(
        DeviceId(2),
        "10.99.0.0/24".parse()?,
        Some("10.0.2.2".parse()?),
        InterfaceId(2),
        10,
    )?;
    sim.add_static_route(
        DeviceId(3),
        "10.99.0.0/24".parse()?,
        Some("10.0.2.1".parse()?),
        InterfaceId(1),
        10,
    )?;
    // Return route so Router 2 can send ICMP Time Exceeded back to Client A.
    sim.add_static_route(
        DeviceId(3),
        "10.0.1.0/24".parse()?,
        Some("10.0.2.1".parse()?),
        InterfaceId(1),
        10,
    )?;

    sim.execute_cli(DeviceId(1), "ping 10.99.0.5 -c 1 -t 4")?;
    sim.run_to_idle(2_000)?;

    let out = sim.cli_output(DeviceId(1)).join("\n");
    assert!(
        out.contains("Time to live exceeded") || out.contains("TimeExceeded"),
        "expected Time Exceeded on routing loop, got:\n{out}"
    );
    assert_eq!(
        sim.engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::TtlExpired),
        Some(&1)
    );
    Ok(())
}

#[test]
fn bfs_dijkstra_and_bellman_ford_agree_and_converge_on_failure() -> TestResult {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "r1",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:01:01", Some("10.0.1.1/30"), None)?,
            make_iface(2, "eth1", "02:00:00:00:01:02", Some("10.0.3.1/30"), None)?,
        ],
    ))?;
    topo.add_device(make_device(
        2,
        "r2",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:02:01", Some("10.0.1.2/30"), None)?,
            make_iface(2, "eth1", "02:00:00:00:02:02", Some("10.0.2.1/30"), None)?,
        ],
    ))?;
    topo.add_device(make_device(
        3,
        "r3",
        DeviceKind::Router,
        vec![
            make_iface(1, "eth0", "02:00:00:00:03:01", Some("10.0.2.2/30"), None)?,
            make_iface(2, "eth1", "02:00:00:00:03:02", Some("10.0.3.2/30"), None)?,
            make_iface(3, "eth2", "02:00:00:00:03:03", Some("192.168.3.1/24"), None)?,
        ],
    ))?;
    topo.add_link(make_link(1, 1, 1, 2, 1, 1))?;
    topo.add_link(make_link(2, 2, 2, 3, 1, 1))?;
    topo.add_link(make_link(3, 1, 2, 3, 2, 1))?; // direct shortcut hop=1

    let bfs = bfs_reachability(&topo, DeviceId(1));
    assert_eq!(bfs.get(&DeviceId(3)), Some(&1));

    let spf = dijkstra_shortest_paths(&topo, DeviceId(1), |_| 1);
    assert_eq!(spf.get(&DeviceId(3)).map(|p| p.cost), Some(1));

    let dv = bellman_ford_converge(
        &topo,
        BellmanFordConfig {
            max_metric: 16,
            split_horizon: true,
        },
        20,
    );
    assert!(dv.converged);
    let lan_ip: Ipv4Addr = "192.168.3.50".parse()?;
    let r1_to_lan = dv
        .tables
        .get(&DeviceId(1))
        .and_then(|t| t.longest_prefix_match(lan_ip));
    assert_eq!(r1_to_lan.map(|e| e.metric), Some(1));

    // Cut direct link 3 -> both Dijkstra and Bellman-Ford reroute via r2 with cost 2!
    topo.set_link_admin_up(LinkId(3), false)?;
    let spf_after = dijkstra_shortest_paths(&topo, DeviceId(1), |_| 1);
    assert_eq!(spf_after.get(&DeviceId(3)).map(|p| p.cost), Some(2));
    assert_eq!(
        spf_after.get(&DeviceId(3)).map(|p| p.path.clone()),
        Some(vec![DeviceId(1), DeviceId(2), DeviceId(3)])
    );

    let dv_after = bellman_ford_converge(
        &topo,
        BellmanFordConfig {
            max_metric: 16,
            split_horizon: true,
        },
        20,
    );
    assert!(dv_after.converged);
    let rerouted = dv_after
        .tables
        .get(&DeviceId(1))
        .and_then(|t| t.longest_prefix_match(lan_ip));
    assert_eq!(rerouted.map(|e| e.metric), Some(2));
    assert_eq!(rerouted.map(|e| e.out_iface), Some(InterfaceId(1)));
    Ok(())
}

#[test]
fn l3_replay_and_snapshot_are_deterministic() -> TestResult {
    let topo = build_two_router_topology()?;
    let run = |split: bool| -> Result<String, Box<dyn std::error::Error>> {
        let mut sim = NetworkSim::new(
            topo.clone(),
            9999,
            SwitchConfig::default(),
            ArpConfig::default(),
        )?;
        sim.add_static_route(
            DeviceId(2),
            "10.0.3.0/24".parse()?,
            Some("10.0.2.2".parse()?),
            InterfaceId(2),
            10,
        )?;
        sim.add_static_route(
            DeviceId(3),
            "10.0.1.0/24".parse()?,
            Some("10.0.2.1".parse()?),
            InterfaceId(1),
            10,
        )?;
        sim.execute_cli(DeviceId(1), "ping 10.0.3.10 -c 2")?;
        sim.schedule_mutation(
            SimTime::from_millis(500),
            TopologyMutation::SetLinkAdminUp {
                link_id: LinkId(3),
                admin_up: false,
            },
        )?;
        if split {
            for _ in 0..8 {
                assert!(sim.step()?);
            }
            let json = serde_json::to_string(&sim.snapshot())?;
            let snap = serde_json::from_str(&json)?;
            sim = NetworkSim::restore(snap)?;
        }
        sim.run_to_idle(5_000)?;
        Ok(sim.state_hash()?)
    };

    let h1 = run(false)?;
    let h2 = run(false)?;
    let h_split = run(true)?;
    assert_eq!(h1, h2);
    assert_eq!(h1, h_split);
    Ok(())
}

proptest! {
    #[test]
    fn lpm_always_prefers_longer_matching_prefix(
        oct2 in 0u8..=255,
        oct3 in 0u8..=255,
    ) {
        let mut rt = RoutingTable::default();
        if let (Ok(p0), Ok(p8), Ok(p16)) = (
            "0.0.0.0/0".parse::<Ipv4Cidr>(),
            "10.0.0.0/8".parse::<Ipv4Cidr>(),
            "10.20.0.0/16".parse::<Ipv4Cidr>(),
        ) {
            rt.add(p0, None, InterfaceId(1), 1, RouteOrigin::Static);
            rt.add(p8, None, InterfaceId(2), 1, RouteOrigin::Static);
            rt.add(p16, None, InterfaceId(3), 1, RouteOrigin::Static);
            let target = Ipv4Addr::new(10, 20, oct2, oct3);
            prop_assert_eq!(
                rt.longest_prefix_match(target).map(|r| r.prefix.prefix_len()),
                Some(16)
            );
            let target2 = Ipv4Addr::new(10, 99, oct2, oct3);
            prop_assert_eq!(
                rt.longest_prefix_match(target2).map(|r| r.prefix.prefix_len()),
                Some(8)
            );
        }
    }
}
