```text
 ___ __  __ ____  _____ ____  ___ _   _ __  __
|_ _|  \/  |  _ \| ____|  _ \|_ _| | | |  \/  |
 | || |\/| | |_) |  _| | |_) || || | | | |\/| |
 | || |  | |  __/| |___|  _ < | || |_| | |  | |
|___|_|  |_|_|   |_____|_| \_\___|\___/|_|  |_|
```

**Deterministic Discrete-Event Virtual Internet Simulator**

IMPERIUM is an open-source network simulation platform designed to let engineers, students, and educators construct, operate, inspect, visualize, and troubleshoot virtual computer networks. Every packet, queue overflow, link failure, delay, drop, and protocol decision is modeled inside a deterministic Rust discrete-event simulation (DES) engine — never mocked animations, and never real host network traffic.

> **Current Status:** **Phase 5 complete** (`imperium-core`, `imperium-engine`, `imperium-net` L2–L4 + DNS/DHCP + CLI, `imperium-cli`, `imperium-api`). Next.js/React Flow editor and PixiJS visualization are planned across Phases 6–11. See [Status & Roadmap](#status--roadmap) and [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md).

---

## Core Design Principles

1. **Virtual-only traffic** — Zero simulated packets leave the engine or touch host sockets, raw Ethernet, host DNS, or shell subprocesses.
2. **Deterministic by construction** — Identical `(topology, seed, scheduled_commands)` produces bit-identical `SimEvent` logs, timestamps, drop reasons, metrics, and SHA-256 final state hashes.
3. **Integer virtual clock** — `SimTime(u64)` nanoseconds with `u128` serialization delay math (`div_ceil`); zero wall-clock sleeps or floating-point clock accumulation in core simulation logic.
4. **Total-order event scheduling** — `BinaryHeap<Reverse<ScheduledEvent>>` keyed strictly by `(SimTime, EventPriority, EventId)`.
5. **Portable seeded randomness & ordered state** — `ChaCha8Rng` with serializable cursor state and integer parts-per-million (`0..=1_000_000`) packet loss; `BTreeMap`/`BTreeSet` for all iterated simulator state.
6. **Headless core isolation** — Core crates compile and run with zero Tokio, Axum, Firebase, WebSockets, or frontend dependencies.
7. **Authoritative backend (Phase 5+)** — The planned frontend renders actual backend simulation events in PixiJS and never invents independent packet paths.
8. **Bounded resources & explicit drops** — Every queue, log ring, topology limit, and fixture read enforces explicit caps and typed `DropReason` variants.
9. **Memory safety** — Workspace enforces `#![forbid(unsafe_code)]`, `missing_docs = "warn"`, and clippy denials for `unwrap_used`, `expect_used`, `dbg_macro`, and `todo`.

---

## Architecture

IMPERIUM consolidates its Rust workspace into **5 crates** with a strict acyclic dependency DAG (see [ADR-0001](docs/adr/0001-crate-consolidation.md)):

```text
  [Implemented — Phase 1]
  imperium-core      IDs, SimTime, MacAddr, Ipv4Cidr, ResourceLimits,
        ▲            DropReason, PacketState, SimPacket, Topology
        │            (petgraph StableUnGraph + BTreeMap indices)
        │
  imperium-engine    Headless sync DES: SimClock, Scheduler, SimRng
        ▲            (ChaCha8Rng), directional TX queues, u128 delay math,
        │            TopologyMutation events, snapshots, SHA-256 state_hash,
        │            ReplayTrace execution
        │
  imperium-cli       Headless fixture runner (`run`, `verify-replay`)

  [Implemented — Phases 2–4 (L2–L4 + DNS/DHCP + Routing + CLI)]
  imperium-net       Ethernet II, Hub, Switch, dynamic ARP, IPv4, ICMP,
        ▲            UDP, educational TCP, DNS (TTL cache), DHCP (DORA),
        │            LPM routing, BFS/Dijkstra/Bellman-Ford, virtual CLI
        │            [Planned Phases 8–9: Link-State, VLAN, NAT/FW/LB, scenarios]
        │
  [Implemented — Phase 5 (Authoritative REST + Dual-Lane WS Runtime)]
  imperium-api       Tokio session actors, Axum REST/WS (dual lanes),
                     Local Guest & optional Firebase JWKS auth,
                     real runtime Prometheus `/metrics` (separate listener)

  [Planned — Phases 6–10]
  apps/web           Next.js (App Router) + TypeScript strict + Tailwind v4
                     + React Flow topology editor + PixiJS packet overlay
                     + virtual terminal + packet inspector + landing page
```

---

## Implemented Today (Phase 1)

### `crates/imperium-core`
- Strongly typed IDs: `DeviceId`, `InterfaceId`, `LinkId`, `PacketId`, `EventId`.
- `SimTime(u64)` nanosecond clock value type with overflow-checked arithmetic.
- `MacAddr` validation, unicast/multicast/broadcast classification, and lowercase colon-hex Serde representation.
- `Ipv4Cidr` implemented directly over `std::net::Ipv4Addr` (preserving host bits, supporting `/0..=/32`, subnet masking, network/broadcast calculation, and CIDR string Serde).
- `ResourceLimits` enforcing caps on devices, links, interfaces per device, event queue depth, event log length, directional TX queue packets/bytes, and max packet bytes.
- `PacketState` (`Created`, `Queued`, `Transmitted`, `Received`, `Forwarded`, `Dropped`, `Expired`, `Delivered`) and explicit `DropReason` variants (`QueueFull`, `LinkDown`, `RandomLoss`, `TtlExpired`, `NoRoute`, `ArpTimeout`, `FirewallDeny`, `UnsupportedProtocol`, `InvalidFrame`, `QueueLimit`).
- `Topology` backed by `petgraph::stable_graph::StableUnGraph` with deterministic `BTreeMap` indices, strict validation (empty names, duplicate MAC/IP, invalid gateway, self-loops, dangling refs, zero bandwidth, `loss_ppm > 1_000_000`, zero queue caps, resource limits), cascading device removal, sorted `neighbors_of()`, and versioned JSON import/export.

### `crates/imperium-engine`
- Monotonic `SimClock` rejecting backwards time jumps.
- Bounded `Scheduler` ordered strictly by `(SimTime, EventPriority, EventId)` where:
  `TopologyMutation(0) < ControlTimer(1) < LinkState(2) < PacketTx(3) < PacketArrival(4) < Telemetry(5)`.
- `SimRng` wrapping `ChaCha8Rng` with serializable `(seed, word_pos)` cursor and unbiased `u64` rejection sampling.
- Full-duplex `LinkRuntime` with bounded directional FIFO TX queues, TX-kick scheduling (at most one pending `PacketTx` event per direction), `u128` `div_ceil` serialization delay, propagation delay, non-negative jitter, and integer PPM random loss.
- Scheduled `TopologyMutation` events (`SetLinkAdminUp`, `SetDeviceAdminUp`, `UpdateLinkConfig`, `AddDevice`, `RemoveDevice`, `AddLink`, `RemoveLink`) that drain queued frames with `DropReason::LinkDown` and reject invalid mutations via `SimEventKind::MutationRejected` without aborting runs.
- Bounded in-memory event log ring, `EngineStats` counters, complete JSON `SimSnapshot` save/restore, SHA-256 `state_hash()`, and `ReplayTrace` execution.

### `crates/imperium-net` (Phases 2–4 — Layer 2–4, DNS/DHCP, Routing & CLI)
- `protocols::ethernet` & `protocols::arp`: Ethernet II 14-byte codec and 28-byte dynamic ARP with cache TTL, FIFO hold queue, and retry timers.
- `protocols::ipv4` & `protocols::icmp`: 20-byte IPv4 codec (`Icmp`, `Tcp`, `Udp`) and ICMP (`EchoRequest`, `EchoReply`, `DestUnreachable`, `TimeExceeded`) with error-loop guard.
- `protocols::udp` & `protocols::tcp`: 8-byte UDP codec (port binding, closed-port drop) and educational 20-byte TCP state machine (3-way handshake, Seq/Ack, RTO retransmission with backoff, sliding receive window, basic AIMD `cwnd`/`ssthresh`, `FIN`/`TIME_WAIT`, `RST`).
- `protocols::dns` & `protocols::dhcp`: virtual `A`-record DNS over UDP port 53 (TTL cache, `NXDOMAIN`, `ServerFailure`) and simplified 33-byte local-broadcast DHCP DORA over UDP ports 67/68 (offer reservations, lease expiry).
- `routing::table` & `routing::algorithms`: deterministic LPM `RoutingTable`, observable `bfs_reachability`, `dijkstra_shortest_paths`, and synchronous `bellman_ford_converge`.
- `devices::hub` & `devices::switch`: stateless hub flooding and learning switch (MAC moves, aging, same-port filter, bounded eviction).
- `cli`: sandboxed typed virtual CLI parser (`ping`, `traceroute`, `ip addr`, `ip route`, `arp`, `nslookup`, `dig`, `netstat`, `show interfaces`, `show mac-table`, `show routing-table`).
- `L2Network` & `NetworkSim`: DES-driven runtimes with `run_until()`, JSON-safe snapshots, and SHA-256 `state_hash()`.

### `crates/imperium-api` (Phase 5 — Authoritative REST API, Dual-Lane WS & Runtime Metrics)
- Isolated per-session Tokio actors (`mpsc(128)` bounded inbox, idle cleanup, graceful shutdown, clone-via-snapshot fork).
- Versioned `/api/v1/...` REST endpoints for session lifecycle, topology replace (stopped-only) vs scheduled deterministic mutations, sandboxed virtual CLI, event/packet query + RFC 4180 formula-neutralized CSV/JSON export, snapshot export/load, and Local Guest project CRUD.
- Dual-lane `/api/v1/ws` authenticated by single-use 30s opaque tickets in the initial `Authenticate` frame (never query strings): reliable sequenced control lane (`session_epoch`, `seq`, `2,048`-entry replay ring, `4001 ResyncRequired` close on lag), lossy batched visual lane (`PacketBatch` + `AggregatedPulse` decimation), and conflated `watch` `TelemetrySnapshot`.
- Local Guest Mode (256-bit CSPRNG `HttpOnly; SameSite=Lax` cookie, SHA-256-hashed registry), optional `--features firebase` RS256 JWKS verifier, explicit rejection of spoofable `Bearer dev:` / `?devUser=` bypasses, and fail-closed production boot guard.
- Dedicated internal Prometheus `/metrics` listener exposing strictly bounded low-cardinality runtime metrics (never mixed with simulated network metrics).

### `crates/imperium-cli`
- Headless CLI for running fixtures and verifying replay determinism (16 MiB bounded fixture read limit):
  - `imperium-cli run --fixture <path> [--seed <u64>] [--max-events <u64>] [--json]`
  - `imperium-cli verify-replay --fixture <path> [--seed <u64>] [--max-events <u64>]`
- Sample fixtures in [`tests/fixtures/`](tests/fixtures):
  - [`phase1_point_to_point.json`](tests/fixtures/phase1_point_to_point.json)
  - [`phase1_congested_link.json`](tests/fixtures/phase1_congested_link.json)

---

## Repository Structure

```text
Imperium/
├── crates/
│   ├── imperium-core/       # Core types, addressing, Topology graph, validation
│   ├── imperium-engine/     # Headless deterministic DES engine, dispatch hooks, snapshots, replay
│   ├── imperium-net/        # Layer 2–4 protocols (Ethernet II, ARP, IPv4, ICMP, UDP, TCP), DNS, DHCP, routing, CLI
│   ├── imperium-cli/        # Headless fixture runner & replay verifier
│   └── imperium-api/        # Axum REST, dual-lane WS, isolated session actors, auth, Prometheus metrics
├── tests/
│   └── fixtures/            # Reproducible JSON simulation fixtures
├── docs/
│   └── adr/                 # Architecture Decision Records (0001–0005)
├── .agents/
│   └── skills/              # Project-specific engineering guardrails & checklists
├── ARCHITECTURE.md          # Full system design & invariants
├── IMPLEMENTATION_PLAN.md   # Phases 0–11 deliverables, tests, risks & status
├── CHANGELOG.md             # Release & milestone history
├── Cargo.toml               # Workspace manifest (edition 2024, strict lints)
├── Cargo.lock               # Locked dependency graph
└── .gitignore
```

Planned directories added in later phases: `apps/web`, `benchmarks/`, `docker/`, `.github/workflows/`.

---

## Getting Started

### Prerequisites
- Rust stable toolchain (`>= 1.97`, edition `2024`, with `clippy` and `rustfmt`)
- Git
- *(Phase 6+)* Node.js LTS (`>= 22`) and `pnpm`
- *(Phase 11+)* Docker / Docker Compose

### Build, Lint & Test

```bash
# Check formatting
cargo fmt --all -- --check

# Run Clippy with strict workspace lints
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit, integration, and property-based tests
cargo test --workspace
```

### Run Headless Fixtures

```bash
# Run the point-to-point fixture and print JSON report with SHA-256 state hash
cargo run -p imperium-cli -- run --fixture tests/fixtures/phase1_point_to_point.json --json

# Verify deterministic replay on the congested-link fixture with a custom seed
cargo run -p imperium-cli -- verify-replay --fixture tests/fixtures/phase1_congested_link.json --seed 999
```

### Verify Core Crate Isolation

```bash
cargo tree --workspace --edges normal
```

No Phase 1 crate depends on Tokio, Axum, Firebase, WebSockets, or host networking libraries.

---

## Verified Test Status (Phase 5)

Latest run (`cargo test --workspace --offline`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `cargo fmt --all -- --check`):

| Crate | Tests Passed | Coverage Highlights |
|---|---|---|
| `imperium-core` | `9 / 9` | `SimTime` overflow, `MacAddr` & `Ipv4Cidr` parsing/serde, property tests, topology round-trip, sorted neighbors, validation rejections, cascading remove |
| `imperium-engine` | `11 / 11` | `u128` serialization math + monotonicity proptest, `EventPriority` tie-breaking, full packet lifecycle, queue overflow, TTL expiry, seeded loss/jitter reproducibility, JSON snapshot restore parity, replay trace parity, live link removal |
| `imperium-net` (`l2_tests`) | `9 / 9` | Ethernet II & ARP wire codecs/bounds, hub flooding, switch MAC learning/isolation/MAC move/aging/bounded eviction, dynamic ARP lifecycle & overflow, multi-switch snapshot/replay determinism |
| `imperium-net` (`l3_tests`) | `9 / 9` | IPv4/ICMP codecs, LPM tie-breaking + proptest, sandboxed CLI parser, multi-subnet `ping` & `traceroute` over dynamic ARP, unreachable/bad gateway, routing loop TTL expiry, BFS/Dijkstra/Bellman-Ford convergence, L3 snapshot/replay determinism |
| `imperium-net` (`l4_tests`) | `7 / 7` | UDP/TCP/DNS/DHCP wire codecs, UDP delivery & closed-port drop, TCP 3-way handshake/slow-start/windowing/FIN `TIME_WAIT`/RST, TCP RTO retransmission recovery under 25% loss, DNS lookup/cache hit/NXDOMAIN/TTL expiry + `nslookup`/`dig`/`netstat`, DHCP DORA unique leases & expiry, lossy TCP snapshot/replay determinism |
| `imperium-cli` | `3 / 3` | JSON fixture execution, `verify-replay` on congested fixture, unknown subcommand rejection |
| `imperium-api` (`api_tests`) | `5 / 5` | Production fail-closed guard, spoofed `Bearer dev:`/`?devUser=` rejection, guest cookie hashing & ownership isolation, traversal-safe project CRUD, session isolation/caps/clone/`409` topology conflict, CSV export, single-use WS tickets, dual-lane replay/epoch resync/pulse aggregation, `4001` slow-control close, Prometheus vs simulated metrics separation |

**Total: 53 passed, 0 failed, 0 ignored.**  
*Performance benchmarks have not been run yet (scheduled for Phase 11). Optional `--features firebase` is gated and not yet live-tested (Phase 9).*

---

## Protocol Scope & Honest Approximations

L2–L4 and DNS/DHCP are implemented (Phases 2–4); HTTP/NAT/Firewall/LB/VLAN remain planned for Phase 8. IMPERIUM distinguishes simulated behavior from educational simplifications and does **not** claim full RFC compliance (see [ADR-0005](docs/adr/0005-protocol-fidelity-and-virtual-cli.md)):

| Layer / Feature | Simulated Behavior | Explicit Educational Simplifications |
|---|---|---|
| Ethernet II / Switch *(Implemented Phase 2)* | Frame headers, MAC learning/move/aging, unicast/broadcast/flood, bounded eviction | No STP/RSTP (loops bounded by queue/event caps); no preamble/SFD/FCS or auto-padding below 60 bytes |
| ARP *(Implemented Phase 2)* | Dynamic Request/Reply, cache TTL expiry, bounded hold queue, retry/timeout | No gratuitous ARP, proxy ARP, conflict detection (RFC 5227), or ARP spoofing defenses |
| IPv4 / CIDR / LPM *(Implemented Phase 3)* | 20-byte header codec, prefix validation, LPM + deterministic tie-break, TTL decrement | No IP options, DSCP/ECN, fragmentation/MTU reassembly, or header checksum calculation (`0`) |
| ICMP & `traceroute` *(Implemented Phase 3)* | Echo Req/Rep, Time Exceeded, Dest Unreachable, error-loop guard, `SimTime` RTT | Checksums omitted (`0`); 14-byte error summary; `traceroute` uses ICMP Echo probes rather than UDP high-port probes |
| UDP *(Implemented Phase 4)* | 8-byte header codec (`<= 1472` payload), port binding, closed-port drop | Checksum omitted (`0`) |
| TCP *(Implemented Phase 4)* | 20-byte header codec, 11 states, 3-way handshake, Seq/Ack, RTO retransmit w/ backoff, sliding window, basic AIMD `cwnd`/`ssthresh`, `FIN`/`TIME_WAIT`, `RST` | No checksums (`0`), options, window scaling, timestamps, SACK, delayed ACK, fast retransmit, Karn's/Jacobson RTT, CUBIC/BBR, PAWS, or OOO reassembly |
| DNS & DHCP *(Implemented Phase 4)* | `A` record over UDP/53, TTL cache, expiry, `NXDOMAIN`/`SERVFAIL`; local broadcast DORA over UDP/67–68, 10s offer reservations, lease expiry | Compact binary framing (no compression/BOOTP TLVs); no DNSSEC/referrals/CNAME/EDNS0; no DHCP relays/decline probing |
| HTTP / NAT / Firewall / LB | Simplified HTTP/1.1, IPv4 PAT + expiry, stateful ACLs, RR/least-conn LB | No TLS, HTTP/2–3, IPv6, or full RFC conntrack |

All virtual terminal commands (`ping`, `traceroute`, `ip addr`, `ip route`, `arp`, `nslookup`, `dig`, `netstat`, `show ...`) execute strictly through a typed parser against virtual device state — never on the host OS.

---

## Security & Observability Model

- **Zero host side effects** — `#![forbid(unsafe_code)]`, zero raw sockets, zero shell/subprocess execution, zero host DNS lookups.
- **Bounded memory & input validation** — Hard caps on topologies, event queues, TX buffers, event logs, and CLI fixture reads (16 MiB).
- **Local-first auth (Phase 5+)** — Unconfigured local/self-hosted environments use explicit **Local Guest Mode** (server-minted opaque `HttpOnly` token + per-guest local JSON storage, zero spoofable `dev:<uid>` headers). Production mode fails closed without Firebase config or explicit `IMPERIUM_AUTH_MODE=local_guest`. WebSockets use single-use 30s opaque tickets sent in the initial `Authenticate` frame.
- **Metrics separation (Phase 5+)** — Prometheus `/metrics` carries **only** real application/runtime metrics (low-cardinality labels). Simulated network metrics (`PDR`, latency, drops, queue depth, retransmissions, convergence time) stay strictly in session-scoped API/WS endpoints.

---

## Status & Roadmap

| Phase | Scope | Status |
|---|---|---|
| Phase 0 | Architecture, ADRs (0001–0005), verified project skills, implementation plan | Complete |
| Phase 1 | `imperium-core`, `imperium-engine`, headless `imperium-cli`, fixtures | Complete |
| Phase 2 | `imperium-net` L2: Ethernet II, hubs, switches, MAC learning/aging, dynamic ARP | Complete |
| Phase 3 | L3: IPv4, CIDR, LPM, static routing, ICMP, Dijkstra, Bellman-Ford, core virtual CLI | Complete |
| Phase 4 | L4 & App basics: UDP, educational TCP state machine, DNS caching, DHCP leases | Complete |
| Phase 5 | `imperium-api`: Axum REST, dual-lane WebSockets, session isolation, auth, runtime metrics | Complete |
| Phase 6 | `apps/web`: Next.js shell, React Flow editor (draft/runtime split), device inspector | Pending approval |
| Phase 7 | PixiJS packet overlay, packet inspector (JSON/CSV export), virtual terminal, metrics UI | Planned |
| Phase 8 | Link-State routing, ECMP, 802.1Q VLAN, NAT/PAT, stateful firewall, load balancer, chaos engineering | Planned |
| Phase 9 | 10 state-validated educational scenarios, optional Firebase/Firestore, replay UI | Planned |
| Phase 10 | Monochrome landing page, ASCII globe, React Bits, GSAP ScrollTrigger, accessibility | Planned |
| Phase 11 | Criterion benchmarks, load & security review, CI/CD, Docker Compose, release docs | Planned |

---

## Key Dependencies (Phases 1–5 Locked)

| Crate | Version | Purpose |
|---|---|---|
| `petgraph` | `0.8.3` | `StableUnGraph` topology backing |
| `serde` / `serde_json` | `1.0.230` / `1.0.157` | Versioned JSON topology, snapshot & replay serialization |
| `thiserror` | `2.0.24` | Typed error enums |
| `rand` / `rand_chacha` | `0.10.5` / `0.10.1` | Portable seeded `ChaCha8Rng` |
| `sha2` | `0.10.9` | Canonical SHA-256 `state_hash()` & hashed cookies/tickets |
| `tokio` / `axum` / `tower-http` | `1.55.0` / `0.8.9` / `0.7.1` | Isolated session actors, REST API, dual-lane WS (`imperium-api` only) |
| `prometheus` | `0.14.0` | Dedicated low-cardinality runtime `/metrics` listener |
| `tracing` / `tracing-subscriber` | `0.1.45` / `0.3.24` | Structured server logging |
| `uuid` / `getrandom` | `1.30.0` / `0.4.4` | Session/guest IDs & 256-bit CSPRNG opaque tokens (`imperium-api` only) |
| `proptest` *(dev)* | `1.12.0` | Property-based testing |
| `tokio-tungstenite` / `tower` *(dev)* | `0.30.0` / `0.5.3` | End-to-end WS & REST integration tests |

*(Core crates `imperium-core`, `imperium-engine`, `imperium-net`, and `imperium-cli` remain free of Tokio, Axum, Firebase, and WebSocket dependencies.)*

---

## Documentation Index

- [ARCHITECTURE.md](ARCHITECTURE.md) — System invariants, event model, device/protocol design, bridge architecture
- [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) — Detailed phased plan, test requirements, acceptance criteria, risk register
- [CHANGELOG.md](CHANGELOG.md) — Milestone history
- ADRs:
  - [0001 — Crate Consolidation (9 → 5)](docs/adr/0001-crate-consolidation.md)
  - [0002 — Deterministic DES Engine Design](docs/adr/0002-deterministic-des-engine.md)
  - [0003 — Authoritative Bridge & PixiJS Rendering](docs/adr/0003-authoritative-bridge-and-pixijs.md)
  - [0004 — Auth Modes, Persistence & Metrics Separation](docs/adr/0004-auth-persistence-and-metrics-separation.md)
  - [0005 — Protocol Fidelity Scope & Sandboxed Virtual CLI](docs/adr/0005-protocol-fidelity-and-virtual-cli.md)

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
