//! Integration tests for Phase 4 UDP, TCP, DNS, DHCP, and extended virtual CLI commands.

use imperium_core::{
    DeviceConfig, DeviceId, DeviceKind, DropReason, InterfaceConfig, InterfaceId, LinkConfig,
    LinkEndpoint, LinkId, ResourceLimits, SimTime, Topology,
};
use imperium_net::{
    ArpConfig, CliCommand, DhcpMessageType, DhcpPacket, DhcpPoolConfig, DnsMessage, DnsRcode,
    MAX_UDP_PAYLOAD, NetError, NetworkSim, SwitchConfig, TcpConfig, TcpFlags, TcpSegment, TcpState,
    UDP_HEADER_LEN, UdpDatagram, parse_cli_command,
};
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

fn make_link(
    id: u32,
    a_dev: u32,
    a_if: u32,
    b_dev: u32,
    b_if: u32,
    prop_ms: u64,
    loss_ppm: u32,
) -> LinkConfig {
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
        loss_ppm,
        queue_capacity_packets: 128,
        queue_capacity_bytes: 262_144,
        admin_up: true,
    }
}

fn build_lan_with_services(loss_ppm: u32) -> Result<Topology, Box<dyn std::error::Error>> {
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
        2,
        "server-b",
        DeviceKind::Server,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.1.20/24"),
            Some("10.0.1.1"),
        )?],
    ))?;
    topo.add_device(make_device(
        3,
        "dns-1",
        DeviceKind::DnsServer,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:03:01",
            Some("10.0.1.53/24"),
            None,
        )?],
    ))?;
    topo.add_device(make_device(
        10,
        "sw-1",
        DeviceKind::Switch,
        vec![
            make_iface(1, "p1", "02:00:00:00:10:01", None, None)?,
            make_iface(2, "p2", "02:00:00:00:10:02", None, None)?,
            make_iface(3, "p3", "02:00:00:00:10:03", None, None)?,
        ],
    ))?;
    topo.add_link(make_link(1, 1, 1, 10, 1, 2, loss_ppm))?;
    topo.add_link(make_link(2, 2, 1, 10, 2, 2, loss_ppm))?;
    topo.add_link(make_link(3, 3, 1, 10, 3, 2, 0))?;
    Ok(topo)
}

#[test]
fn udp_tcp_dns_dhcp_wire_codecs_round_trip() -> TestResult {
    let udp = UdpDatagram {
        src_port: 5000,
        dst_port: 9000,
        payload: b"hello-udp".to_vec(),
    };
    let udp_bytes = udp.encode()?;
    assert_eq!(udp_bytes.len(), UDP_HEADER_LEN + 9);
    assert_eq!(UdpDatagram::decode(&udp_bytes)?, udp);
    let too_big = UdpDatagram {
        src_port: 1,
        dst_port: 2,
        payload: vec![0u8; MAX_UDP_PAYLOAD + 1],
    };
    assert!(matches!(
        too_big.encode(),
        Err(NetError::PayloadTooLarge { .. })
    ));

    let seg = TcpSegment {
        src_port: 40000,
        dst_port: 80,
        seq: 1001,
        ack: 500,
        flags: TcpFlags {
            syn: false,
            ack: true,
            fin: false,
            rst: false,
        },
        window: 4096,
        payload: b"GET / HTTP/1.1".to_vec(),
    };
    let tcp_bytes = seg.encode()?;
    assert_eq!(TcpSegment::decode(&tcp_bytes)?, seg);

    let dns = DnsMessage {
        id: 77,
        is_response: true,
        query_name: "api.imperium.local".to_string(),
        rcode: DnsRcode::NoError,
        answer_ip: Some("10.0.1.20".parse()?),
        ttl_secs: 60,
    };
    let dns_bytes = dns.encode()?;
    assert_eq!(DnsMessage::decode(&dns_bytes)?, dns);

    let dhcp = DhcpPacket {
        msg_type: DhcpMessageType::Offer,
        xid: 0xdead_beef,
        client_mac: "02:00:00:00:01:01".parse()?,
        offered_ip: Some("10.0.1.100".parse()?),
        server_ip: Some("10.0.1.1".parse()?),
        prefix_len: 24,
        gateway: Some("10.0.1.1".parse()?),
        dns_server: Some("10.0.1.53".parse()?),
        lease_secs: 120,
    };
    let dhcp_bytes = dhcp.encode()?;
    assert_eq!(DhcpPacket::decode(&dhcp_bytes)?, dhcp);
    Ok(())
}

#[test]
fn udp_delivers_to_bound_port_and_drops_on_closed_port() -> TestResult {
    let topo = build_lan_with_services(0)?;
    let mut sim = NetworkSim::new(topo, 11, SwitchConfig::default(), ArpConfig::default())?;
    sim.udp_bind(DeviceId(2), 9000)?;
    sim.send_udp(
        DeviceId(1),
        5000,
        "10.0.1.20".parse()?,
        9000,
        b"datagram".to_vec(),
    )?;
    sim.send_udp(
        DeviceId(1),
        5000,
        "10.0.1.20".parse()?,
        9999,
        b"closed".to_vec(),
    )?;
    sim.run_to_idle(2_000)?;

    let rx = sim.received_udp(DeviceId(2));
    assert_eq!(rx.len(), 1);
    assert_eq!(rx[0].dst_port, 9000);
    assert_eq!(rx[0].payload, b"datagram");
    assert_eq!(
        sim.engine()
            .stats()
            .drops_by_reason
            .get(&DropReason::UnsupportedProtocol),
        Some(&1)
    );
    Ok(())
}

#[test]
fn tcp_handshake_data_windowing_teardown_and_rst_on_closed_port() -> TestResult {
    let topo = build_lan_with_services(0)?;
    let mut sim = NetworkSim::new(topo, 42, SwitchConfig::default(), ArpConfig::default())?;
    let cfg = TcpConfig {
        mss: 256,
        init_cwnd_bytes: 256,
        init_ssthresh_bytes: 1024,
        rcv_window_bytes: 1024,
        initial_rto_ns: SimTime::from_millis(200).as_nanos(),
        max_rto_ns: SimTime::from_secs(2).as_nanos(),
        max_retransmits: 5,
        time_wait_ns: SimTime::from_millis(300).as_nanos(),
    };
    sim.tcp_listen(DeviceId(2), 8080, cfg.clone())?;
    let conn_id = sim.tcp_connect(DeviceId(1), "10.0.1.20".parse()?, 8080, cfg.clone())?;
    sim.run_to_idle(2_000)?;

    let client_conn = sim.tcp_connection(conn_id).ok_or("missing client conn")?;
    assert_eq!(client_conn.state(), TcpState::Established);

    // Send 900 bytes (> 1 MSS=256 and exercises slow-start cwnd expansion).
    let payload: Vec<u8> = (0..900).map(|i| (i % 251) as u8).collect();
    sim.tcp_send(conn_id, payload.clone())?;
    sim.run_to_idle(5_000)?;

    let server_conn = sim
        .find_tcp_connection_on_port(DeviceId(2), 8080)
        .ok_or("missing server conn")?;
    assert_eq!(server_conn.received_data(), payload.as_slice());
    let after_send = sim.tcp_connection(conn_id).ok_or("missing client conn")?;
    assert!(after_send.cwnd() > cfg.init_cwnd_bytes);

    // Graceful FIN close -> client transitions through TIME_WAIT to Closed.
    sim.tcp_close(conn_id)?;
    sim.run_to_idle(5_000)?;
    assert_eq!(
        sim.tcp_connection(conn_id).map(|c| c.state()),
        Some(TcpState::Closed)
    );

    // Connect to closed port -> peer sends RST -> client ends Closed.
    let closed_conn = sim.tcp_connect(DeviceId(1), "10.0.1.20".parse()?, 9999, cfg)?;
    sim.run_to_idle(2_000)?;
    assert_eq!(
        sim.tcp_connection(closed_conn).map(|c| c.state()),
        Some(TcpState::Closed)
    );
    Ok(())
}

#[test]
fn tcp_retransmits_under_seeded_packet_loss_and_recovers() -> TestResult {
    let topo = build_lan_with_services(250_000)?; // 25% directional packet loss
    let mut sim = NetworkSim::new(topo, 777, SwitchConfig::default(), ArpConfig::default())?;
    let cfg = TcpConfig {
        mss: 256,
        init_cwnd_bytes: 512,
        init_ssthresh_bytes: 1024,
        rcv_window_bytes: 2048,
        initial_rto_ns: SimTime::from_millis(120).as_nanos(),
        max_rto_ns: SimTime::from_secs(2).as_nanos(),
        max_retransmits: 8,
        time_wait_ns: SimTime::from_millis(200).as_nanos(),
    };
    sim.tcp_listen(DeviceId(2), 9090, cfg.clone())?;
    let conn_id = sim.tcp_connect(DeviceId(1), "10.0.1.20".parse()?, 9090, cfg)?;
    let payload: Vec<u8> = (0..1024).map(|i| (i % 199) as u8).collect();
    sim.tcp_send(conn_id, payload.clone())?;
    sim.run_to_idle(50_000)?;

    let client = sim.tcp_connection(conn_id).ok_or("missing client conn")?;
    let server = sim
        .find_tcp_connection_on_port(DeviceId(2), 9090)
        .ok_or("missing server conn")?;
    assert_eq!(server.received_data(), payload.as_slice());
    assert!(
        client.retransmit_count() >= 1 || server.retransmit_count() >= 1,
        "expected at least one RTO retransmission at 25% loss"
    );
    Ok(())
}

#[test]
fn dns_resolves_caches_expires_and_handles_nxdomain_and_cli() -> TestResult {
    let topo = build_lan_with_services(0)?;
    let mut sim = NetworkSim::new(topo, 99, SwitchConfig::default(), ArpConfig::default())?;
    sim.configure_dns_server(DeviceId(3), true)?;
    sim.add_dns_record(DeviceId(3), "app.imperium.local", "10.0.1.20".parse()?, 5)?;
    sim.set_client_dns_server(DeviceId(1), "10.0.1.53".parse()?)?;

    // First lookup sends query over UDP port 53 and caches result.
    sim.execute_cli(DeviceId(1), "nslookup app.imperium.local")?;
    sim.run_to_idle(2_000)?;
    assert_eq!(sim.dns_queries_sent(), 1);
    assert!(sim.cli_output(DeviceId(1)).join("\n").contains("10.0.1.20"));

    // Second lookup hits cache with zero extra wire query.
    sim.execute_cli(DeviceId(1), "dig app.imperium.local")?;
    sim.run_to_idle(500)?;
    assert_eq!(sim.dns_queries_sent(), 1);
    assert!(sim.cli_output(DeviceId(1)).join("\n").contains("cached"));

    // Missing domain emits NXDOMAIN.
    sim.execute_cli(DeviceId(1), "nslookup missing.imperium.local")?;
    sim.run_to_idle(2_000)?;
    assert_eq!(sim.dns_queries_sent(), 2);
    assert!(sim.cli_output(DeviceId(1)).join("\n").contains("NXDOMAIN"));

    // Advance virtual clock beyond 5s TTL -> cache expires -> sends wire query #3.
    let later = sim
        .engine()
        .clock()
        .now()
        .checked_add_ns(SimTime::from_secs(6).as_nanos())?;
    sim.engine_mut()
        .schedule_control_timer(later, DeviceId(1), "tick".to_string())?;
    sim.run_to_idle(100)?;
    sim.execute_cli(DeviceId(1), "nslookup app.imperium.local")?;
    sim.run_to_idle(2_000)?;
    assert_eq!(sim.dns_queries_sent(), 3);

    // netstat and CLI parser validation.
    assert_eq!(
        parse_cli_command("nslookup app.imperium.local")?,
        CliCommand::Nslookup {
            domain: "app.imperium.local".to_string(),
            server: None,
        }
    );
    assert_eq!(parse_cli_command("netstat")?, CliCommand::Netstat);
    assert!(parse_cli_command("nslookup bad;whoami").is_err());
    let netstat = sim.execute_cli(DeviceId(1), "netstat")?.lines.join("\n");
    assert!(
        netstat.contains("Proto") || netstat.contains("connections") || netstat.contains("UDP")
    );
    Ok(())
}

#[test]
fn dhcp_dora_assigns_unique_leases_and_expires() -> TestResult {
    let mut topo = Topology::new(ResourceLimits::default())?;
    topo.add_device(make_device(
        1,
        "client-1",
        DeviceKind::Client,
        vec![make_iface(1, "eth0", "02:00:00:00:01:01", None, None)?],
    ))?;
    topo.add_device(make_device(
        2,
        "client-2",
        DeviceKind::Client,
        vec![make_iface(1, "eth0", "02:00:00:00:02:01", None, None)?],
    ))?;
    topo.add_device(make_device(
        4,
        "dhcp-1",
        DeviceKind::DhcpServer,
        vec![make_iface(
            1,
            "eth0",
            "02:00:00:00:04:01",
            Some("10.0.5.1/24"),
            None,
        )?],
    ))?;
    topo.add_device(make_device(
        10,
        "sw-1",
        DeviceKind::Switch,
        vec![
            make_iface(1, "p1", "02:00:00:00:10:01", None, None)?,
            make_iface(2, "p2", "02:00:00:00:10:02", None, None)?,
            make_iface(3, "p3", "02:00:00:00:10:03", None, None)?,
        ],
    ))?;
    topo.add_link(make_link(1, 1, 1, 10, 1, 1, 0))?;
    topo.add_link(make_link(2, 2, 1, 10, 2, 1, 0))?;
    topo.add_link(make_link(3, 4, 1, 10, 3, 1, 0))?;

    let mut sim = NetworkSim::new(topo, 55, SwitchConfig::default(), ArpConfig::default())?;
    sim.configure_dhcp_server(
        DeviceId(4),
        DhcpPoolConfig {
            subnet: "10.0.5.0/24".parse()?,
            range_start: "10.0.5.100".parse()?,
            range_end: "10.0.5.102".parse()?,
            gateway: Some("10.0.5.1".parse()?),
            dns_server: Some("10.0.5.53".parse()?),
            lease_secs: 5,
        },
    )?;

    sim.dhcp_discover(DeviceId(1), InterfaceId(1))?;
    sim.dhcp_discover(DeviceId(2), InterfaceId(1))?;
    // Advance to 1s (DORA completes in milliseconds; 5s leases are still active).
    sim.run_until(SimTime::from_secs(1), 5_000)?;

    let ip1 = sim
        .assigned_ipv4(DeviceId(1), InterfaceId(1))
        .ok_or("client 1 missing lease")?;
    let ip2 = sim
        .assigned_ipv4(DeviceId(2), InterfaceId(1))
        .ok_or("client 2 missing lease")?;
    assert_eq!(ip1, "10.0.5.100".parse::<Ipv4Addr>()?);
    assert_eq!(ip2, "10.0.5.101".parse::<Ipv4Addr>()?);
    assert_ne!(ip1, ip2);
    assert_eq!(sim.dhcp_leases(DeviceId(4)).len(), 2);

    // Run through the scheduled 5s lease-expiration timers; leases clear on both server and clients.
    sim.run_to_idle(500)?;
    assert!(sim.dhcp_leases(DeviceId(4)).is_empty());
    assert!(sim.assigned_ipv4(DeviceId(1), InterfaceId(1)).is_none());
    assert!(sim.assigned_ipv4(DeviceId(2), InterfaceId(1)).is_none());
    Ok(())
}

#[test]
fn l4_tcp_lossy_transfer_replay_and_snapshot_are_deterministic() -> TestResult {
    let topo = build_lan_with_services(200_000)?;
    let run = |split: bool| -> Result<String, Box<dyn std::error::Error>> {
        let mut sim = NetworkSim::new(
            topo.clone(),
            202604,
            SwitchConfig::default(),
            ArpConfig::default(),
        )?;
        let cfg = TcpConfig::default();
        sim.tcp_listen(DeviceId(2), 80, cfg.clone())?;
        let cid = sim.tcp_connect(DeviceId(1), "10.0.1.20".parse()?, 80, cfg)?;
        sim.tcp_send(cid, b"deterministic-tcp-over-lossy-link".repeat(20))?;
        if split {
            for _ in 0..10 {
                assert!(sim.step()?);
            }
            let json = serde_json::to_string(&sim.snapshot())?;
            let snap = serde_json::from_str(&json)?;
            sim = NetworkSim::restore(snap)?;
        }
        sim.run_to_idle(30_000)?;
        Ok(sim.state_hash()?)
    };

    let h1 = run(false)?;
    let h2 = run(false)?;
    let h_split = run(true)?;
    assert_eq!(h1, h2);
    assert_eq!(h1, h_split);
    Ok(())
}
