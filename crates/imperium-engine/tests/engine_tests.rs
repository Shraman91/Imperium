//! Integration and property-based tests for `imperium-engine`.

use imperium_core::{
    DeviceConfig, DeviceId, DeviceKind, DropReason, InterfaceConfig, InterfaceId, LinkConfig,
    LinkEndpoint, LinkId, PacketState, ResourceLimits, SimTime, Topology,
};
use imperium_engine::{
    EngineError, EventKind, EventPriority, ReplayCommand, ReplayTrace, ScheduledCommand, SimEngine,
    SimEventKind, TopologyMutation, compute_serialization_ns, replay_trace,
};
use proptest::prelude::*;
use std::collections::BTreeMap;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn build_two_node_topology(
    bandwidth_bps: u64,
    propagation_delay_ns: u64,
    max_jitter_ns: u64,
    loss_ppm: u32,
    queue_capacity_packets: usize,
    queue_capacity_bytes: u64,
) -> Result<Topology, Box<dyn std::error::Error>> {
    let mut topo = Topology::new(ResourceLimits::default())?;
    let mut if1 = BTreeMap::new();
    if1.insert(
        InterfaceId(1),
        InterfaceConfig {
            id: InterfaceId(1),
            name: "eth0".to_string(),
            mac: "02:00:00:00:01:01".parse()?,
            ipv4: Some("10.0.0.1/24".parse()?),
            default_gateway: None,
            admin_up: true,
        },
    );
    let mut if2 = BTreeMap::new();
    if2.insert(
        InterfaceId(1),
        InterfaceConfig {
            id: InterfaceId(1),
            name: "eth0".to_string(),
            mac: "02:00:00:00:02:01".parse()?,
            ipv4: Some("10.0.0.2/24".parse()?),
            default_gateway: None,
            admin_up: true,
        },
    );
    topo.add_device(DeviceConfig {
        id: DeviceId(1),
        name: "node-a".to_string(),
        kind: DeviceKind::Client,
        processing_delay_ns: 0,
        buffer_capacity_packets: 64,
        buffer_capacity_bytes: 65_536,
        admin_up: true,
        interfaces: if1,
    })?;
    topo.add_device(DeviceConfig {
        id: DeviceId(2),
        name: "node-b".to_string(),
        kind: DeviceKind::Server,
        processing_delay_ns: 0,
        buffer_capacity_packets: 64,
        buffer_capacity_bytes: 65_536,
        admin_up: true,
        interfaces: if2,
    })?;
    topo.add_link(LinkConfig {
        id: LinkId(1),
        a: LinkEndpoint {
            device_id: DeviceId(1),
            interface_id: InterfaceId(1),
        },
        b: LinkEndpoint {
            device_id: DeviceId(2),
            interface_id: InterfaceId(1),
        },
        bandwidth_bps,
        propagation_delay_ns,
        max_jitter_ns,
        loss_ppm,
        queue_capacity_packets,
        queue_capacity_bytes,
        admin_up: true,
    })?;
    Ok(topo)
}

#[test]
fn serialization_delay_math_uses_u128_and_ceil() -> TestResult {
    // 1000 bytes = 8000 bits at 8_000_000 bps = 1 ms = 1_000_000 ns.
    assert_eq!(compute_serialization_ns(1_000, 8_000_000)?, 1_000_000);
    // Non-divisible rounds up by 1 ns rather than truncating to 0.
    assert_eq!(compute_serialization_ns(1, 100_000_000_000)?, 1);
    assert!(matches!(
        compute_serialization_ns(64, 0),
        Err(EngineError::InvalidBandwidth(0))
    ));
    Ok(())
}

#[test]
fn priority_tie_breaking_runs_mutation_before_arrival_at_same_time() -> TestResult {
    let topo = build_two_node_topology(8_000_000, 1_000_000, 0, 0, 32, 65_536)?;
    let mut engine = SimEngine::new(topo, 42)?;

    // Packet of 1000 bytes at 8 Mbps has 1 ms serialization + 1 ms propagation = arrives at 2 ms.
    let pkt_id = engine.inject_packet(
        DeviceId(1),
        Some(DeviceId(2)),
        LinkId(1),
        1_000,
        64,
        b"hello".to_vec(),
    )?;
    // Schedule link down at exact arrival instant (2 ms). TopologyMutation priority (0)
    // MUST run before PacketArrival priority (4), causing LinkDown drop.
    engine.schedule_mutation(
        SimTime::from_millis(2),
        TopologyMutation::SetLinkAdminUp {
            link_id: LinkId(1),
            admin_up: false,
        },
    )?;

    let summary = engine.run_to_idle(1_000)?;
    assert!(summary.events_executed > 0);
    assert_eq!(engine.stats().packets_delivered, 0);
    assert_eq!(engine.stats().packets_dropped, 1);
    assert_eq!(
        engine.stats().drops_by_reason.get(&DropReason::LinkDown),
        Some(&1)
    );
    assert!(engine.event_log().iter().any(|r| matches!(
        r.kind,
        SimEventKind::PacketLifecycle {
            packet_id,
            state: PacketState::Dropped,
            drop_reason: Some(DropReason::LinkDown),
            ..
        } if packet_id == pkt_id
    )));
    Ok(())
}

#[test]
fn packet_delivery_tracks_full_lifecycle_and_latency() -> TestResult {
    let topo = build_two_node_topology(8_000_000, 5_000_000, 0, 0, 32, 65_536)?;
    let mut engine = SimEngine::new(topo, 7)?;
    let _pkt = engine.inject_packet(
        DeviceId(1),
        Some(DeviceId(2)),
        LinkId(1),
        1_000,
        64,
        vec![1, 2, 3, 4],
    )?;

    engine.run_to_idle(100)?;
    // 1 ms serialization + 5 ms propagation = 6 ms exact.
    assert_eq!(engine.clock().now(), SimTime::from_millis(6));
    assert_eq!(engine.stats().packets_created, 1);
    assert_eq!(engine.stats().packets_queued, 1);
    assert_eq!(engine.stats().packets_transmitted, 1);
    assert_eq!(engine.stats().packets_received, 1);
    assert_eq!(engine.stats().packets_delivered, 1);
    assert_eq!(engine.stats().total_latency_ns, 6_000_000);

    let states: Vec<PacketState> = engine
        .event_log()
        .iter()
        .filter_map(|r| match r.kind {
            SimEventKind::PacketLifecycle { state, .. } => Some(state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            PacketState::Created,
            PacketState::Queued,
            PacketState::Transmitted,
            PacketState::Received,
            PacketState::Delivered,
        ]
    );
    Ok(())
}

#[test]
fn queue_overflow_drops_excess_packets_with_queue_full() -> TestResult {
    let topo = build_two_node_topology(8_000_000, 1_000_000, 0, 0, 2, 65_536)?;
    let mut engine = SimEngine::new(topo, 99)?;

    for i in 0..5u8 {
        engine.inject_packet(
            DeviceId(1),
            Some(DeviceId(2)),
            LinkId(1),
            1_000,
            64,
            vec![i],
        )?;
    }

    engine.run_to_idle(1_000)?;
    assert_eq!(engine.stats().packets_delivered, 2);
    assert_eq!(engine.stats().packets_dropped, 3);
    assert_eq!(
        engine.stats().drops_by_reason.get(&DropReason::QueueFull),
        Some(&3)
    );
    Ok(())
}

#[test]
fn ttl_zero_expires_packet_explicitly() -> TestResult {
    let topo = build_two_node_topology(8_000_000, 1_000_000, 0, 0, 8, 65_536)?;
    let mut engine = SimEngine::new(topo, 11)?;
    engine.inject_packet(DeviceId(1), Some(DeviceId(2)), LinkId(1), 64, 0, vec![])?;

    engine.run_to_idle(100)?;
    assert_eq!(engine.stats().packets_delivered, 0);
    assert_eq!(engine.stats().packets_expired, 1);
    assert_eq!(
        engine.stats().drops_by_reason.get(&DropReason::TtlExpired),
        Some(&1)
    );
    Ok(())
}

#[test]
fn seeded_random_loss_and_jitter_are_bit_reproducible() -> TestResult {
    let topo = build_two_node_topology(100_000_000, 2_000_000, 500_000, 250_000, 64, 65_536)?;
    let run_once = |seed: u64| -> Result<(String, u64, u64), Box<dyn std::error::Error>> {
        let mut engine = SimEngine::new(topo.clone(), seed)?;
        for i in 0..40u8 {
            engine.inject_packet(DeviceId(1), Some(DeviceId(2)), LinkId(1), 512, 64, vec![i])?;
        }
        engine.run_to_idle(5_000)?;
        Ok((
            engine.state_hash()?,
            engine.stats().packets_delivered,
            engine.stats().packets_dropped,
        ))
    };

    let r1 = run_once(12345)?;
    let r2 = run_once(12345)?;
    let r3 = run_once(54321)?;
    assert_eq!(r1, r2);
    assert_ne!(r1.0, r3.0);
    assert!(
        r1.2 > 0,
        "expected some random drops at 25% loss across 40 packets"
    );
    Ok(())
}

#[test]
fn snapshot_restore_matches_uninterrupted_run() -> TestResult {
    let topo = build_two_node_topology(10_000_000, 3_000_000, 400_000, 200_000, 64, 65_536)?;

    let mut full = SimEngine::new(topo.clone(), 777)?;
    let mut split = SimEngine::new(topo, 777)?;

    for engine in [&mut full, &mut split] {
        for i in 0..20u8 {
            engine.inject_packet(
                DeviceId(1),
                Some(DeviceId(2)),
                LinkId(1),
                1_000,
                64,
                vec![i],
            )?;
        }
    }

    // Advance split halfway, snapshot to JSON, restore, and run to completion.
    for _ in 0..12 {
        assert!(split.step()?);
    }
    let snap = split.snapshot();
    let snap_json = serde_json::to_string(&snap)?;
    let restored_snap = serde_json::from_str(&snap_json)?;
    let mut restored = SimEngine::restore(restored_snap)?;
    restored.run_to_idle(10_000)?;

    full.run_to_idle(10_000)?;

    assert_eq!(restored.clock().now(), full.clock().now());
    assert_eq!(restored.stats(), full.stats());
    assert_eq!(restored.state_hash()?, full.state_hash()?);
    Ok(())
}

#[test]
fn replay_trace_reproduces_identical_hash_and_stats() -> TestResult {
    let topo = build_two_node_topology(10_000_000, 1_000_000, 100_000, 100_000, 16, 65_536)?;
    let trace = ReplayTrace {
        schema_version: 1,
        initial_seed: 2026,
        initial_topology: topo,
        commands: vec![
            ScheduledCommand {
                at: SimTime::ZERO,
                command: ReplayCommand::InjectPacket {
                    src_device: DeviceId(1),
                    dst_device: Some(DeviceId(2)),
                    link_id: LinkId(1),
                    size_bytes: 1_000,
                    ttl: 64,
                    payload: b"p1".to_vec(),
                },
            },
            ScheduledCommand {
                at: SimTime::from_micros(500),
                command: ReplayCommand::Mutation(TopologyMutation::SetLinkAdminUp {
                    link_id: LinkId(1),
                    admin_up: false,
                }),
            },
            ScheduledCommand {
                at: SimTime::from_millis(5),
                command: ReplayCommand::Mutation(TopologyMutation::SetLinkAdminUp {
                    link_id: LinkId(1),
                    admin_up: true,
                }),
            },
            ScheduledCommand {
                at: SimTime::from_millis(6),
                command: ReplayCommand::InjectPacket {
                    src_device: DeviceId(1),
                    dst_device: Some(DeviceId(2)),
                    link_id: LinkId(1),
                    size_bytes: 500,
                    ttl: 64,
                    payload: b"p2".to_vec(),
                },
            },
        ],
    };

    let a = replay_trace(&trace, 10_000)?;
    let b = replay_trace(&trace, 10_000)?;
    assert_eq!(a.state_hash, b.state_hash);
    assert_eq!(a.stats, b.stats);
    assert_eq!(a.final_time, b.final_time);
    Ok(())
}

#[test]
fn remove_link_during_run_drops_queued_and_inflight_cleanly() -> TestResult {
    let topo = build_two_node_topology(8_000_000, 10_000_000, 0, 0, 16, 65_536)?;
    let mut engine = SimEngine::new(topo, 3)?;
    engine.inject_packet(
        DeviceId(1),
        Some(DeviceId(2)),
        LinkId(1),
        1_000,
        64,
        vec![1],
    )?;
    engine.inject_packet(
        DeviceId(1),
        Some(DeviceId(2)),
        LinkId(1),
        1_000,
        64,
        vec![2],
    )?;
    // Advance until first packet is transmitted and second is still queued.
    assert!(engine.step()?); // PacketTx for packet 1
    engine.schedule_mutation(
        SimTime::from_millis(2),
        TopologyMutation::RemoveLink { link_id: LinkId(1) },
    )?;
    engine.run_to_idle(1_000)?;
    assert_eq!(engine.stats().packets_delivered, 0);
    assert_eq!(engine.stats().packets_dropped, 2);
    assert_eq!(engine.topology().link_count(), 0);
    Ok(())
}

#[test]
fn event_priority_order_is_explicit() {
    assert!(EventPriority::TopologyMutation < EventPriority::ControlTimer);
    assert!(EventPriority::ControlTimer < EventPriority::LinkState);
    assert!(EventPriority::LinkState < EventPriority::PacketTx);
    assert!(EventPriority::PacketTx < EventPriority::PacketArrival);
    assert!(EventPriority::PacketArrival < EventPriority::Telemetry);

    // Confirm EventKind is exported and pattern-matchable.
    let kind = EventKind::ControlTimer {
        device_id: DeviceId(1),
        tag: "arp-retry".to_string(),
    };
    assert!(matches!(kind, EventKind::ControlTimer { .. }));
}

proptest! {
    #[test]
    fn serialization_delay_is_positive_and_monotonic(
        size_a in 1u64..65_535,
        extra in 0u64..65_535,
        bw in 1u64..100_000_000_000u64,
    ) {
        let size_b = size_a + extra;
        let da = compute_serialization_ns(size_a, bw);
        let db = compute_serialization_ns(size_b, bw);
        if let (Ok(a_ns), Ok(b_ns)) = (da, db) {
            prop_assert!(a_ns >= 1);
            prop_assert!(b_ns >= a_ns);
        }
    }
}
