# Changelog

All notable changes to IMPERIUM are documented in this file.

## [Unreleased]

### Phase 5 — Axum REST API, Dual-Lane WebSockets & Session Runtime (2026-12-26)
- Added read-only helpers `SimEngine::link_queue_depths()`, `NetworkSim::link_queue_depths()`, and `NetworkSim::total_tcp_retransmits()` for O(links)/O(connections) telemetry sampling.
- Serialized `SimRngState::word_pos` and `EngineStats::total_latency_ns` (`u128`) as decimal strings in `imperium-engine` snapshots so tagged JSON envelopes and JS/TS clients preserve full 128-bit precision.
- Added `crates/imperium-api`:
  - `config`: environment loading, strict CORS allowlist (no wildcard `*`), resource caps, and production fail-closed auth guard.
  - `error`: structured `{ v: 1, error: { code, message } }` JSON responses without leaking internal details.
  - `metrics`: dedicated isolated Prometheus `Registry` served separately on `IMPERIUM_METRICS_BIND` (`/metrics`) with strictly bounded low-cardinality real runtime metrics only (zero simulated network metrics or `session_id`/`packet_id`/`link_id` labels).
  - `wire`: versioned `{"type", "data"}` envelopes (`ControlEvent`, `WsCommandPayload`, `WsClientFrame`, `WsServerFrame`) with `serde_json::from_value` deserializers bypassing `serde::de::Content` map-key/`u128` errors, boxed large variants, `PacketBatch` + `AggregatedPulse` decimation, and `TelemetrySnapshot`.
  - `auth` & `storage`: `LocalGuest` mode (server-minted 256-bit CSPRNG `HttpOnly; SameSite=Lax` cookie, SHA-256-hashed disk registry), optional `--features firebase` RS256 JWKS verifier (fails closed without feature), explicit rejection of spoofable `Bearer dev:` / `?devUser=` / WS URL query credentials, single-use 30s opaque WS tickets sent in initial `Authenticate` frame, and atomic local JSON project persistence with strict path validation and quotas.
  - `session`: isolated per-session Tokio actors (`mpsc(128)` bounded inbox), atomic snapshot/replay-ring (`2,048` entries) attach, deterministic control-tick mutation scheduling, clone-via-snapshot fork, idle session eviction, graceful shutdown, and RFC 4180 + formula-neutralized CSV event export.
  - `routes` & `main`: `/healthz`, `/readyz`, `/api/v1/...`, dual-lane `/api/v1/ws` (closing lagged control consumers with `4001 ResyncRequired`; skipping lagged lossy visual frames while incrementing `imperium_ws_visual_drops_total`), body-size limits, request timeouts, and matched-route Prometheus middleware.
- Verified 53/53 workspace tests (`imperium-api`: 5, `imperium-cli`: 3, `imperium-core`: 9, `imperium-engine`: 11, `imperium-net` `l2_tests`: 9 + `l3_tests`: 9 + `l4_tests`: 7), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt --all -- --check`, zero security-sweep matches in `imperium-api/src`, and confirmed via `cargo tree` that `imperium-core`, `imperium-engine`, `imperium-net`, and `imperium-cli` remain free of Tokio/Axum/Firebase/WebSocket dependencies.

### Phase 4 — Layer 4 & App Basics: UDP, TCP State Machine, DNS & DHCP (2026-12-26)
- Extended `IpProtocol` with `Tcp (6)` and `Udp (17)` and added `NetworkSim::run_until(max_time, max_events)` for bounded virtual-time stepping.
- Added Phase 4 modules in `crates/imperium-net`:
  - `protocols::udp`: 8-byte UDP wire codec (`<= 1472` payload), port binding, delivery, and explicit `DropReason::UnsupportedProtocol` on closed ports.
  - `protocols::tcp`: 20-byte TCP segment codec, full 11-state connection enum, 3-way handshake, `ChaCha8Rng` ISS/ephemeral ports, sliding receive window, basic AIMD congestion control (`cwnd`, `ssthresh`), `SimTime` RTO retransmission with exponential backoff, graceful `FIN`/`TIME_WAIT` close, and `RST` on closed ports.
  - `protocols::dns`: compact binary `A`-record codec over simulated UDP port 53, strict hostname validation, case normalization, `NXDOMAIN`/`ServerFailure`, and bounded `SimTime` TTL client caching.
  - `protocols::dhcp`: compact 33-byte local-broadcast DORA codec over simulated UDP ports 67/68, deterministic lowest-free-IP pool allocation with 10s offer reservations, duplicate avoidance, client route/DNS installation on `Ack`, and `SimTime` lease expiration timers.
  - `l4_ops`: modular L4/App handlers attached to `NetworkSim`, snapshot-safe `L4State`, and extended sandboxed CLI commands (`nslookup`, `dig`, `netstat`).
- Verified 48/48 workspace tests (`imperium-core`: 9, `imperium-engine`: 11, `imperium-net` `l2_tests`: 9 + `l3_tests`: 9 + `l4_tests`: 7, `imperium-cli`: 3), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt`, and zero async/network/Firebase dependencies.

### Phase 3 — Layer 3: IPv4, CIDR, Static Routing, ICMP, Dijkstra & Bellman-Ford (2026-12-25)
- Added `SimEngine::next_u64()` helper exposing the session's portable `ChaCha8Rng` for deterministic protocol identifiers.
- Added Phase 3 modules in `crates/imperium-net`:
  - `protocols::ipv4`: 20-byte IPv4 header binary wire codec (`version = 4`, `IHL = 5`, `<= 1480` payload validation, `is_icmp_error()`).
  - `protocols::icmp`: `EchoRequest`, `EchoReply`, `DestUnreachable`, and `TimeExceeded` binary codec with error-loop identification.
  - `routing::table`: `RoutingTable` with deterministic Longest-Prefix Match tie-breaking (`prefix_len`, `metric`, `out_iface`, `next_hop`).
  - `routing::algorithms`: observable `bfs_reachability`, `dijkstra_shortest_paths`, and synchronous `bellman_ford_converge` (configurable `max_metric`, `split_horizon`, loop detection, update counts) — never used as per-packet forwarding oracles.
  - `cli`: sandboxed typed `parse_cli_command` rejecting shell metacharacters, unknown commands, and out-of-range flags (`ping`, `traceroute`, `ip addr`, `ip route`, `arp`, `show interfaces`, `show mac-table`, `show routing-table`).
  - `network::NetworkSim`: integrated L2+L3 DES runtime with real per-hop MAC learning, dynamic ARP at every hop, TTL decrement, ICMP error replies, DES-scheduled `ping` / `traceroute` sessions using `ChaCha8Rng` IDs and `SimTime` RTTs, JSON-safe `NetworkSnapshot` save/restore, and SHA-256 `state_hash()`.
- Verified 41/41 workspace tests (`imperium-core`: 9, `imperium-engine`: 11, `imperium-net` `l2_tests`: 9 + `l3_tests`: 9, `imperium-cli`: 3), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt`, and zero async/network/Firebase dependencies.

### Phase 2 — Layer 2: Ethernet II, Hubs, Switches, MAC Learning & ARP (2026-12-25)
- Added official Apache License 2.0 (`LICENSE`) and set `license = "Apache-2.0"` across the Cargo workspace.
- Extended `imperium-engine` with protocol-agnostic dispatch hooks (`DispatchedEvent`, `step_event`, `create_packet`, `enqueue_created_packet`, `forward_packet_on_link`, `record_packet_delivered`, `record_packet_dropped`, `device_is_up`, `link_is_up`) while keeping `step()` and all Phase 1 tests/CLI unchanged.
- Added `crates/imperium-net`:
  - Ethernet II frame model and binary wire codec (14-byte header, 1500-byte MTU validation, truncation/oversize rejection).
  - Stateless L1 repeater `hub` and L2 learning `switch` (unicast source learning, MAC moves, `SimTime` aging, same-port filtering, ascending-port deterministic flooding, bounded oldest-entry eviction).
  - Dynamic IPv4-over-Ethernet ARP (28-byte wire codec, per-interface `BTreeMap` cache, `SimTime` expiry, bounded per-IP hold queue flushing FIFO, generation-tagged retry timers, `QueueFull` and `ArpTimeout` drops).
  - `L2Network` runtime with JSON-safe nested `L2Snapshot` save/restore and SHA-256 `state_hash()`.
- Verified 32/32 workspace tests (`imperium-core`: 9, `imperium-engine`: 11, `imperium-net`: 9, `imperium-cli`: 3), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt`, and zero async/network/Firebase dependencies via `cargo tree`.

### Phase 1 — Core Types, Topology Graph & Deterministic DES Engine (2026-12-25)
- Added Cargo workspace (`Cargo.toml`, `Cargo.lock`, `.gitignore`) with `#![forbid(unsafe_code)]`, `missing_docs`, and clippy denials for `unwrap_used`, `expect_used`, `dbg_macro`, and `todo`.
- Added `imperium-core`: strongly typed IDs, integer nanosecond `SimTime`, `MacAddr`, validated `Ipv4Cidr` (implemented directly over `std::net::Ipv4Addr`, dropping `ipnet`), `ResourceLimits`, `DropReason`, `PacketState`, `SimPacket`, and `petgraph`-backed `Topology` with deterministic `BTreeMap` indices, validation, cascading device removal, and JSON import/export.
- Added `imperium-engine`: headless synchronous discrete-event simulation engine with monotonic `SimClock`, `(SimTime, EventPriority, EventId)` min-heap `Scheduler`, portable `ChaCha8Rng` (`SimRng` with serializable cursor state and rejection sampling), directional TX queues with `u128` serialization delay (`div_ceil`), propagation/jitter/integer-PPM loss, live scheduled `TopologyMutation` events, bounded event log, full JSON `SimSnapshot` save/restore, SHA-256 `state_hash()`, and `ReplayTrace` execution.
- Added `imperium-cli`: headless fixture runner (`run`, `verify-replay`) with 16 MiB bounded fixture reads and two sample JSON fixtures under `tests/fixtures/`.
- Verified 23/23 workspace tests (`imperium-core`: 9, `imperium-engine`: 11, `imperium-cli`: 3), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt`, and zero async/network/Firebase dependencies via `cargo tree`.

### Phase 0 — Architecture, ADRs, Skills & Plan (2026-12-25)
- Added five verified workspace skills under `.agents/skills/`.
- Added `ARCHITECTURE.md`, `IMPLEMENTATION_PLAN.md`, and ADRs `0001` through `0005`.
