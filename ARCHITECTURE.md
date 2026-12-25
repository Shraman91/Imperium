# IMPERIUM — Architecture Overview

> **Status:** Phase 0 Proposal (Awaiting Approval — No Implementation Code Written)  
> **Last Updated:** 2026-12-25

## 1. System Vision & Core Invariants

IMPERIUM is an open-source, deterministic, discrete-event virtual computer network simulator with an authoritative Rust backend and a Next.js + React Flow + PixiJS engineering workspace.

### Hard Invariants
1. **Virtual-only traffic**: Zero simulated packets ever leave the virtual engine or touch host sockets, raw Ethernet, or host DNS.
2. **Deterministic simulation**: Identical `(topology, seed, scheduled_commands)` produces bit-identical `SimEvent` logs, timestamps, drop reasons, metrics, and final state hashes across runs and operating systems.
3. **Headless engine isolation**: `imperium-core`, `imperium-engine`, `imperium-net`, and `imperium-cli` compile and run without Tokio, Axum, Firebase, WebSockets, or a frontend.
4. **Authoritative backend**: The frontend renders actual backend simulation events and never invents independent packet hops or optimistic routing paths.
5. **Bounded resources**: Event queue depth, TX/RX queues, ARP hold queues, MAC tables, event logs, WS channels, command inboxes, and active sessions all enforce explicit caps.
6. **Zero unsafe Rust / zero OS execution**: `#![forbid(unsafe_code)]` at crate roots; virtual terminal commands go strictly through a typed parser against virtual device state.

## 2. Crate Dependency DAG (5 Crates — Consolidated from 9)

See [ADR-0001](docs/adr/0001-crate-consolidation.md) for trade-offs.

```text
imperium-core      IDs, SimTime, MacAddr, Ipv4Cidr, errors, ResourceLimits,
      ▲            Topology graph (petgraph StableGraph + BTreeMap indices),
      │            device/link config validation, JSON import/export
      │
imperium-engine    Headless sync DES: SimClock, Scheduler ((SimTime, EventPriority, EventId)),
      ▲            ChaCha8Rng, directional TX queues, serialization/propagation/jitter/loss,
      │            bounded event log, snapshot/restore, replay hash, fault events
      │
imperium-net       Internal modules:
      ▲              - protocols:: {ethernet, arp, vlan, ipv4, icmp, udp, tcp, dns, dhcp, http, nat, firewall}
      │              - routing::   {table, static_route, bfs, dijkstra, bellman_ford, link_state, ecmp}
      │              - devices::   {host, server, switch, hub, router, dns, dhcp, firewall, nat, lb}
      │              - cli::       {parser, commands}
      │              - scenarios:: {schema, fixtures, validator}
      │              - metrics::   {sim_metrics}
      │
  ┌───┴──────────────┐
imperium-api      imperium-cli
  Tokio actor       Headless batch runner,
  session mgr,      replay verifier,
  Axum REST/WS,     scenario grader,
  Firebase JWKS +   criterion benchmark
  LocalGuest auth,  driver
  Prometheus
  runtime metrics
```

## 3. Simulation Event Model

- **Virtual Clock**: `SimTime(pub u64)` in integer nanoseconds (~584 virtual years without overflow). Serialization delay uses `u128` intermediate math (`ceil(size_bytes * 8 * 1_000_000_000 / bandwidth_bps)`).
- **Priority Queue**: `BinaryHeap<Reverse<ScheduledEvent>>` ordered strictly by `EventKey`:
  ```rust
  pub struct EventKey {
      pub time: SimTime,
      pub priority: EventPriority, // TopologyMutation(0) < ControlTimer(1) < LinkState(2) < PacketTx(3) < PacketArrival(4) < Telemetry(5)
      pub id: EventId,             // monotonic u64
  }
  ```
- **Deterministic Collections & PRNG**:
  - `BTreeMap` / `BTreeSet` for all iterated simulator state (neighbor adjacency, ports, MAC tables, ARP tables, NAT/conntrack, DHCP leases, DNS cache, socket tables).
  - `ChaCha8Rng` seeded explicitly per session (`seed: u64` or `[u8; 32]`). Packet loss uses integer PPM (`0..=1_000_000`).
- **Scheduled Live Mutations**:
  - Live edits and fault injections arriving while a session runs are mapped to a deterministic quantized virtual grid (`next_control_tick`) and scheduled as `EventKind::TopologyMutation` — never applied mid-step on wall-clock timer wakeups.
- **Packet Lifecycle States**:
  - `Created -> Queued -> Transmitted -> Received -> Forwarded -> Delivered`
  - Terminal error states: `Dropped(DropReason)` and `Expired(DropReason::TtlExpired)`
  - Explicit `DropReason` variants: `QueueFull`, `LinkDown`, `RandomLoss`, `TtlExpired`, `NoRoute`, `ArpTimeout`, `FirewallDeny`, `UnsupportedProtocol`, `InvalidFrame`, `QueueLimit`.
- **Event Envelope (Audit Log & Export)**:
  - Each `SimEvent` carries `{ id: EventId, time: SimTime, kind: SimEventKind, payload: EventPayload }` serialized as versioned JSON (`v: 1`), exportable to JSON and CSV.
- **Snapshots & Replay**:
  - `SimSnapshot` captures `SimClock`, `ChaCha8Rng` state (seed + word position/stream), `Scheduler` pending heap, `next_event_id`/`next_packet_id`, topology, all device/protocol state, and metrics accumulators.
  - Replay records `(initial_snapshot, ordered_command_log)` where every command carries its exact `scheduled_at: SimTime`.

## 4. Device, Link & Protocol Architecture

### Devices
- **Shared metadata**: `DeviceId`, `name`, `DeviceKind`, `interfaces: BTreeMap<InterfaceId, InterfaceState>`, `processing_delay_ns`, `buffer_capacity_packets`, `buffer_capacity_bytes`, `admin_up`.
- **MVP devices (Phases 1–6)**: `Client`, `Server`, `Hub`, `Switch` (L2), `Router` (L3).
- **Extended devices (Phases 4, 8–9)**: `DnsServer`, `DhcpServer`, `Firewall`, `NatGateway`, `LoadBalancer`.

### Virtual Links
- Full-duplex directional TX queues (`AToB`, `BToA`), chaining at most one active `PacketTx` event per direction.
- Parameters: `bandwidth_bps`, `propagation_delay_ns`, `max_jitter_ns`, `loss_ppm`, `queue_capacity_packets`, `queue_capacity_bytes`, `admin_up`.
- Delay formula: `arrival_ns = tx_start_ns + serialization_ns + propagation_delay_ns + sampled_jitter_ns`.
- Optional per-link FIFO preservation toggle or out-of-order delivery when `max_jitter_ns > serialization_ns`.

### Protocol Stack & Routing Separation
- **L2**: Ethernet II frames, optional 802.1Q VLAN tag (Phase 8), Hub flood, Switch MAC learning/aging/move, ARP Request/Reply + bounded hold queue + expiry + retry timers.
- **L3**: IPv4 header model, CIDR validation, Longest-Prefix Match (`prefix_len` desc, `metric` asc, `out_iface` asc), TTL decrement, ICMP (`EchoRequest`, `EchoReply`, `TimeExceeded`, `DestUnreachable`).
- **L4**: UDP datagrams; educational TCP state machine (3-way handshake, Seq/Ack, RTO retransmission, sliding window, basic AIMD congestion control, FIN/RST termination).
- **Application**: DNS resolver/server + TTL caching; DHCP DORA lease assignment/expiry; simplified HTTP/1.1 request/response simulation.
- **Security & Advanced**: Stateful NAT/PAT table; stateful firewall ACLs; L4 virtual load balancer (round-robin/least-conn); Link-State routing + ECMP.
- **Routing Algorithms vs Packet Forwarding**: `BFS`, `Dijkstra`, `Bellman-Ford`, and `Link-State` populate routing tables or produce observable inspection views — packet forwarding **strictly** consults each device's own forwarding table hop by hop.
- See [ADR-0005](docs/adr/0005-protocol-fidelity-and-virtual-cli.md) for the simulated-vs-RFC matrix.

## 5. Backend–Frontend Authoritative Bridge

See [ADR-0003](docs/adr/0003-authoritative-bridge-and-pixijs.md) and [ADR-0004](docs/adr/0004-auth-persistence-and-metrics-separation.md).

- **Session Actor**: Each `SimSession` runs inside an isolated Tokio task with a bounded `mpsc(128)` command inbox, owning its `SimEngine` + `NetRuntime` directly (no shared mutable sim state across users, no cross-session mutexes).
- **Dual Outbound WS Lanes**:
  1. **Control Lane (Reliable, Sequenced)**: `session_epoch`, monotonic `seq`, bounded replay ring (`2,048` events). Carries topology commits, link/device state changes, `CommandAck`/`CommandRejected`, play state, fault schedules, CLI output. Slow consumers close with `4001 ResyncRequired` and reconnect via delta replay or `FullSnapshot`.
  2. **Visual Packet & Telemetry Lane (Lossy/Conflated)**: 16–33 ms batched `PacketBatch` (`PacketPulse` capped per tick, degrading smoothly to `AggregatedPulse` above cap while preserving 100% lossless backend counters/log) plus `watch`-channel `TelemetrySnapshot`.
- **Auth & Persistence Modes**:
  - **Local Guest Mode (default when Firebase unconfigured in dev or `IMPERIUM_AUTH_MODE=local_guest`)**: Server-minted opaque `HttpOnly` CSPRNG session token mapped to `guest_<uuid>`, atomic per-guest local JSON storage. Zero spoofable `dev:<uid>` bypass headers.
  - **Cloud Mode (Firebase configured)**: Backend verifies Firebase RS256 ID tokens via cached Google JWKS (`jsonwebtoken`). Frontend persists saved topologies to Firestore under strict per-owner security rules (no backend Firebase service account key required).
  - **Production fail-closed**: Release/production mode without Firebase config and without explicit `IMPERIUM_AUTH_MODE=local_guest` refuses to start.
- **WebSocket Auth**: Single-use, 30s opaque ticket minted via `POST /api/v1/sessions/{id}/ws-ticket`, sent in the first WS `Authenticate` frame (never long-lived JWT in URL query params).
- **Metrics Separation**:
  - **Prometheus `/metrics`** (internal/admin listener): ONLY real application/runtime metrics (`imperium_http_*`, `imperium_ws_*`, `imperium_sim_sessions_active`, `imperium_sim_tick_duration_seconds`, bounded labels only).
  - **Session Telemetry API/WS**: Simulated network metrics (`PDR`, simulated latency percentiles, `DropReason` counts, queue occupancy, retransmissions, convergence time, simulated events/sec).

## 6. Frontend Architecture (`apps/web`)

- **Editor vs Runtime Separation**:
  - `useEditorStore` (Zustand + undo/redo): Draft topology, node positions, unapplied property edits.
  - `useRuntimeStore` (Zustand): Authoritative server snapshot, `playState`, `speedFactor`, `simTimeNs`, bounded event log, CLI history, telemetry.
  - Committing draft changes sends an explicit `ApplyTopologyDiff` command to the backend.
- **Canvas Layering**:
  - React Flow (`@xyflow/react`) handles nodes, ports, links, drag, pan/zoom, selection, minimap.
  - PixiJS (`pixi.js`) `<canvas>` overlay (`pointer-events: none`) mirrors React Flow's viewport transform imperatively and renders pooled packet chevrons, trails, retransmissions, drop bursts, and aggregated pulses with zero DOM nodes per packet.
- **Visual System**:
  - Monochrome precision instrument: `#050505`–`#181818`, white typography, `1px` borders, `24px` hairline grids, `Space Grotesk` + `Geist` + `IBM Plex Mono` / `JetBrains Mono` (`tabular-nums`).
  - Non-color multi-channel status indicators (`color + glyph + SVG stroke pattern + mono label`).
  - Landing page hosts kinetic wordmark, original ASCII globe, and React Bits / GSAP ScrollTrigger choreography (with real replay fixture); `/workspace` stays dense, crisp, and restrained.
  - Global `prefers-reduced-motion: reduce`, keyboard navigation, and `aria-live="polite"` announcements.
