# IMPERIUM — Phased Implementation Plan

> **Status:** Phase 5 Complete (Awaiting Explicit User Approval for Phase 6)  
> **Rule:** Every phase requires explicit user approval before starting.  
> **Last Updated:** 2026-12-26

---

## Global Environment & Toolchain Audit (Verified 2026-12-25)

| Tool | Observed Status | Note |
|---|---|---|
| Workspace | Empty directory (`0` existing files, no `.git` yet) | Green-field; `.agents/skills/` and Phase 0 docs added |
| `rustc` / `cargo` | `1.97.1` (edition `2024` supported) | `clippy`, `rustfmt`, `rust-src` installed |
| `git` | `2.48.1.windows.1` | Repo init deferred until Phase 0 approval |
| `docker` | `28.5.1` | Docker config access restricted inside sandbox |
| `node` / `npm` / `pnpm` | `Access is denied` inside sandbox | Verify Node.js (`>=22` LTS) path/permissions before Phase 6 |

## Project Skills Created & Verified

All five workspace skills live under `.agents/skills/` and passed baseline-vs-skill subagent verification:
1. [`imperium-des-engine`](.agents/skills/imperium-des-engine/SKILL.md) — Determinism, integer `SimTime`, `(SimTime, EventPriority, EventId)`, `BTreeMap`, `ChaCha8Rng`, bounded queues, scheduled mutations.
2. [`imperium-protocol-modeling`](.agents/skills/imperium-protocol-modeling/SKILL.md) — Per-hop state machines, no oracle forwarding, dynamic ARP, ICMP errors, honest approximation labeling, sandboxed CLI.
3. [`imperium-authoritative-bridge`](.agents/skills/imperium-authoritative-bridge/SKILL.md) — Authoritative backend, no optimistic client packets, editor/runtime separation, opaque WS tickets & local guest mode, PixiJS, Prometheus metrics separation.
4. [`imperium-visual-craft`](.agents/skills/imperium-visual-craft/SKILL.md) — Monochrome technical grid aesthetic, `Space Grotesk` / `Geist` / `IBM Plex Mono`, ASCII artwork, React Bits on landing only, non-color status matrix, reduced motion.
5. [`imperium-phase-gate`](.agents/skills/imperium-phase-gate/SKILL.md) — Approval gates, quality/security audit, doc sync, honest reporting, conventional commits without pushing.

## Verified Dependency Baselines (Resolve & Lock at Phase Start)

Versions checked against crates.io / npmjs on 2026-12-25. Lockfiles (`Cargo.lock`, `pnpm-lock.yaml`) are committed when created in Phases 1 and 6.

- **Rust (locked in `Cargo.lock` for Phases 1–5 crates)**: `petgraph 0.8.3`, `serde 1.0.230`, `serde_json 1.0.157`, `thiserror 2.0.24`, `rand 0.10.5`, `rand_chacha 0.10.1`, `sha2 0.10.9`, `proptest 1.12.0` (dev), `tokio 1.55.0`, `axum 0.8.9`, `tower 0.5.3` (dev), `tower-http 0.7.1`, `futures-util 0.3.34`, `prometheus 0.14.0`, `tracing 0.1.45`, `tracing-subscriber 0.3.24`, `uuid 1.30.0`, `getrandom 0.4.4`, `http 1.6.0`, `tokio-tungstenite 0.30.0` (dev); optional `firebase` feature adds `jsonwebtoken 12.0.0` (`rust_crypto`) + `reqwest 0.13.5` (`native-tls`, `json`). *(Note: dropped `ipnet` because `ipnet 0.11` lacks a `serde` feature; implemented `Ipv4Cidr` directly over `std::net::Ipv4Addr`.)* Planned for Phase 11: `criterion 0.8`.
- **Frontend (Phase 6+)**: `next 16.5`, `react 19.3`, `typescript 5.x (strict)`, `tailwindcss 4.3`, `@xyflow/react 13.1`, `pixi.js 8.24`, `zustand 5.1`, `@tanstack/react-query 5.108`, `motion 15` (`motion/react`), `gsap 3.15`, `firebase 13.5` (optional client-side Firestore/Auth), `vitest 5.1`, `@playwright/test 1.66`. *(Verify React 19 / Next 16 peer compatibility with `@xyflow/react` and `shadcn/ui` at Phase 6 install time.)*

## Unnecessary Dependencies & Scope Cuts Flagged Upfront

| Item | Decision | Reason |
|---|---|---|
| 9 separate Rust crates | Consolidate to **5 crates** (`core`, `engine`, `net`, `api`, `cli`) | Eliminates circular deps & compile bloat while keeping headless isolation ([ADR-0001](docs/adr/0001-crate-consolidation.md)) |
| Redis | **Defer** (out of MVP) | Single-process session actors hold hundreds of isolated sims; add only for multi-replica scaling |
| Binary WS codec (`bincode`/FlatBuffers) | **Defer** | Start with versioned JSON envelopes + pulse batching/aggregation; profile before optimizing |
| Multi-user collaborative CRDT editing | **Out of scope** | Conflicts with strict session isolation; cross-user sharing uses Clone/Fork from snapshot |
| Backend Firebase Admin SDK / service account key | **Avoid** | Verify RS256 ID tokens via public JWKS; keep Firestore in frontend SDK with security rules |
| Full RFC TCP/DNS/OSPF/BGP/IP fragmentation | **Documented approximations** | Keep implementations small, verifiable, and honestly labeled ([ADR-0005](docs/adr/0005-protocol-fidelity-and-virtual-cli.md)) |
| `SmallRng`, `HashMap` in sim, `f64` clocks | **Banned** | Breaks cross-platform determinism ([ADR-0002](docs/adr/0002-deterministic-des-engine.md)) |

## MVP Scope vs Advanced Scope

- **MVP (Phases 1–7)**:
  - Consolidated 5-crate Rust backend core, deterministic DES engine, topology validation, JSON import/export.
  - Devices: `Client`, `Server`, `Hub`, `Switch` (L2), `Router` (L3), plus `DnsServer`/`DhcpServer` basics in Phase 4.
  - Protocols: Ethernet II, MAC learning/aging, ARP (+ hold queue/expiry/retry), IPv4, CIDR, LPM, static routing, TTL, ICMP, Dijkstra, Bellman-Ford, UDP, educational TCP (handshake, seq/ack, RTO, flow control, basic congestion control), DNS cache, DHCP leases.
  - Axum REST + dual-lane WebSocket streaming + isolated session actors + Local Guest Mode + Prometheus runtime metrics.
  - Next.js + React Flow topology editor (draft/runtime split, undo/redo, minimap, import/export) + PixiJS packet overlay + packet inspector (JSON/CSV export) + sandboxed virtual terminal + event timeline + observability dashboards.
- **Advanced (Phases 8–11)**:
  - Link-state routing, ECMP, dynamic route convergence visualizations.
  - VLAN (802.1Q tagging), NAT/PAT, stateful firewall ACLs, virtual load balancer, simplified HTTP/1.1 simulation.
  - Deterministic chaos engineering timeline & fault injection comparison.
  - 10 interactive state-validated educational scenarios + optional Firebase Auth/Firestore persistence + replay UI.
  - Cinematic landing page (kinetic wordmark, ASCII globe, React Bits, GSAP ScrollTrigger).
  - Benchmarks, load testing, security audit, CI/CD, Docker Compose deployment, release docs.

---

## Phase-by-Phase Plan

### Phase 0 — Architecture, ADRs, Skills & Plan *(Completed)*
- **Objective**: Audit environment, create verified project skills, define architecture/ADRs, and lock phased execution plan without writing implementation code.
- **Deliverables**:
  - 5 verified skills under `.agents/skills/`
  - `ARCHITECTURE.md`
  - `IMPLEMENTATION_PLAN.md`
  - `docs/adr/0001` through `0005`
- **Dependencies**: None.
- **Acceptance Criteria**: User reviews and approves architecture, crate layout, protocol scope, ADRs, and Phase 1 start.
- **Complexity**: Low–Medium (Design).

### Phase 1 — Core Types, Topology Graph & Deterministic DES Engine *(Completed — Verified 2026-12-25)*
- **Objective**: Build `imperium-core` and `imperium-engine` as pure, headless, synchronous Rust crates with zero Tokio/Axum/Firebase dependencies.
- **Verification Summary**: `cargo fmt --all`, `cargo clippy --workspace --all-targets --offline -- -D warnings` (0 warnings), `cargo test --workspace --offline` (23/23 passed: `imperium-core` 9, `imperium-engine` 11, `imperium-cli` 3), `cargo tree --workspace --edges normal` (zero async/network/Firebase deps).
- **Known Phase 1 Notes**: `rand 0.10.5` transitively includes `getrandom 0.4.4` (unused by `SimRng`); `UpdateLinkConfig` tightening queue caps leaves already-queued packets intact and applies caps to new injections; `ReplayCommand::InjectPacket` expects its target link to already exist at that timestamp. No throughput benchmarks have been run yet (scheduled for Phase 11).
- **Exact Deliverables**:
  - Workspace `Cargo.toml`, `Cargo.lock`, `.gitignore`, `#![forbid(unsafe_code)]`, clippy lint config.
  - `imperium-core`: IDs (`DeviceId`, `InterfaceId`, `LinkId`, `PacketId`, `EventId`), `SimTime(u64)`, `MacAddr`, `Ipv4Cidr` validation, `ResourceLimits`, `DropReason`, `Topology` (`petgraph::stable_graph::StableGraph` + `BTreeMap` indices), device/link config specs, validation errors (`thiserror`), JSON schema serialization.
  - `imperium-engine`: `SimClock`, `Scheduler` (`BinaryHeap<Reverse<ScheduledEvent>>` keyed by `(SimTime, EventPriority, EventId)`), `ChaCha8Rng`, directional TX queues (`VecDeque`), `u128` serialization delay, propagation delay, jitter, integer PPM packet loss, bounded event log, `SimSnapshot` save/restore, replay hash, `TopologyMutation` event scheduling, `Packet` lifecycle state machine.
  - `imperium-cli` skeleton: run fixture JSON topology headlessly and emit deterministic event-log hash.
- **Architectural Decisions**: ADR-0001, ADR-0002.
- **Dependencies**: `petgraph`, `serde`, `serde_json`, `thiserror`, `rand`, `rand_chacha`, `ipnet`, `proptest` (dev).
- **Test Requirements**:
  - Deterministic event ordering & tie-breaking by `EventPriority` then `EventId`.
  - `u128` serialization delay math & overflow protection (property-based tests).
  - Queue overflow emitting `DropReason::QueueFull`, link-down drops (queued + in-flight), seeded random loss PPM reproducibility.
  - Snapshot at event `k` -> restore -> continue == uninterrupted run.
  - Cross-run replay byte-equality test.
  - Invalid topology configs rejected (duplicate IPs, bad CIDR, dangling links, zero bandwidth, `loss_ppm > 1_000_000`, self-links).
- **Acceptance Criteria**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` green; headless engine has zero async/network deps (verified via `cargo tree`).
- **Risks**: Over-designing generic packet payloads before Phase 2; mitigated by minimal opaque `SimPacket` envelope carrying typed `payload` bytes/enum.
- **Complexity**: High.

### Phase 2 — Layer 2: Ethernet II, Hubs, Switches, MAC Learning & ARP *(Completed — Verified 2026-12-25)*
- **Objective**: Create `imperium-net` with genuine L2 frame switching and dynamic ARP resolution driven exclusively by DES events.
- **Verification Summary**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings` (0 warnings), `cargo test --workspace --offline` (32/32 passed: `imperium-core` 9, `imperium-engine` 11, `imperium-net` 9, `imperium-cli` 3), `cargo tree --workspace --edges normal` (zero async/network/Firebase deps). Added official Apache-2.0 `LICENSE` and `license = "Apache-2.0"` workspace metadata.
- **Known Phase 2 Notes**: No STP/RSTP (L2 loops bounded by engine queue/event limits); no Ethernet preamble/SFD/FCS or auto-padding below 60 bytes; no CSMA/CD collision domain on hubs; no gratuitous/proxy ARP or conflict detection; `DeviceConfig::processing_delay_ns` not yet injected as an extra switching delay timer; non-local IPv4 destinations return `NetError::NonLocalDestination` (IPv4 routing starts in Phase 3). Benchmarks remain unrun until Phase 11.
- **Exact Deliverables**:
  - Ethernet II frame model & validation (`src_mac`, `dst_mac`, `ethertype`, payload bounds).
  - `Hub` (flood all except ingress) and `Switch` (MAC learning, MAC move, aging timer on `SimTime`, bounded MAC table, unicast forward vs broadcast/unknown flood).
  - Dynamic ARP (`Request`, `Reply`, per-interface `BTreeMap` cache, `SimTime` expiry, bounded `ArpHoldQueue`, retry timer, `DropReason::ArpTimeout`).
  - L2 packet lifecycle tracing hooks and unit/integration topology fixtures.
- **Architectural Decisions**: ADR-0005.
- **Dependencies**: `imperium-core`, `imperium-engine`.
- **Test Requirements**:
  - MAC learning, unknown unicast flood, known unicast isolation, MAC move between ports, MAC table aging expiry.
  - ARP miss -> hold queue -> broadcast request -> reply -> flush held frames -> cached send -> cache expiry -> re-resolve -> timeout drop on missing host.
  - Hold queue overflow emits `DropReason::QueueFull`.
  - Determinism/replay test over multi-switch L2 topology.
- **Acceptance Criteria**: Full L2 test suite green; zero static ARP bypasses; `cargo fmt`/`clippy` clean.
- **Risks**: Broadcast storms if L2 loops exist; mitigated by explicit bounded event/hop limits in MVP and documenting lack of STP as an explicit educational simplification.
- **Complexity**: Medium–High.

### Phase 3 — Layer 3: IPv4, CIDR, Static Routing, ICMP, Dijkstra & Bellman-Ford *(Completed — Verified 2026-12-25)*
- **Objective**: Add IPv4 forwarding, subnet validation, Longest-Prefix Match, ICMP diagnostics, observable routing algorithms, and the core sandboxed virtual CLI parser.
- **Verification Summary**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings` (0 warnings), `cargo test --workspace --offline` (41/41 passed: `imperium-core` 9, `imperium-engine` 11, `imperium-net` `l2_tests` 9 + `l3_tests` 9, `imperium-cli` 3), `cargo tree --workspace --edges normal` (zero async/network/Firebase deps).
- **Known Phase 3 Notes**: IPv4/ICMP checksums omitted (encoded `0`); no IPv4 options, DSCP/ECN, or fragmentation; `traceroute` uses incrementing-TTL ICMP Echo probes rather than high-port UDP probes; ICMP error messages embed a compact 14-byte summary rather than full header + 8 bytes; CLI supports IPv4 targets only (no DNS yet, Phase 4); `bellman_ford_converge` runs synchronous rounds for inspection/convergence analysis and does not yet schedule live periodic distance-vector control packets over wires; `L4` UDP/TCP start in Phase 4. Benchmarks remain unrun until Phase 11.
- **Exact Deliverables**:
  - IPv4 packet model, CIDR/subnet matching, default gateway logic, router forwarding table with deterministic LPM tie-breaking (`prefix_len`, `metric`, `out_iface`).
  - TTL decrement, `ICMP Time Exceeded` (`DropReason::TtlExpired`), `ICMP Destination Unreachable` (`DropReason::NoRoute`), `Echo Request` / `Echo Reply` with error-loop guard (`!pkt.is_icmp_error()`).
  - Observable routing algorithms in `imperium_net::routing`: `BFS` reachability, `Dijkstra` shortest path, `Bellman-Ford` distance-vector (with dynamic convergence & loop/count-to-infinity observation).
  - Sandboxed typed CLI parser (`imperium_net::cli`): `ping`, `traceroute` (ICMP-probe documented), `ip addr`, `ip route`, `arp`, `show interfaces`, `show mac-table`, `show routing-table`.
- **Architectural Decisions**: ADR-0005.
- **Dependencies**: Phase 2.
- **Test Requirements**:
  - Multi-subnet `Client A -> Switch -> Router 1 -> Router 2 -> Server B` ping with dynamic ARP at every hop and `SimTime` RTT.
  - Longest-prefix match overlapping routes + deterministic tie-breaking (property tests).
  - Incorrect default gateway failure, missing route ICMP Unreachable, intentional routing loop terminating cleanly via TTL expiry.
  - Dijkstra vs Bellman-Ford path cost agreement and Bellman-Ford convergence after link cost/state change.
  - Invalid CIDR / CLI syntax injection rejection tests.
- **Acceptance Criteria**: All L3 & CLI tests green; forwarding strictly uses per-device tables (never oracle Dijkstra per packet); docs distinguish ICMP-probe traceroute.
- **Risks**: Count-to-infinity event storm in Bellman-Ford; mitigated by explicit max metric (infinity = 16 / configurable) + split horizon toggle + bounded event queue.
- **Complexity**: High.

### Phase 4 — Layer 4 & App Basics: UDP, TCP State Machine, DNS & DHCP *(Completed — Verified 2026-12-26)*
- **Objective**: Implement UDP datagrams, an educational stateful TCP engine, DNS resolution/caching, and DHCP lease assignment.
- **Verification Summary**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings` (0 warnings), `cargo test --workspace --offline` (48/48 passed: `imperium-core` 9, `imperium-engine` 11, `imperium-net` `l2_tests` 9 + `l3_tests` 9 + `l4_tests` 7, `imperium-cli` 3), `cargo tree --workspace --edges normal --depth 1` (zero async/network/Firebase deps).
- **Known Phase 4 Notes**: UDP/TCP checksums omitted (`0`); TCP omits options, window scaling, timestamps, SACK, delayed ACK, fast retransmit/recovery (3 dup ACKs), Karn's/Jacobson RTT estimation, CUBIC/BBR, PAWS, and out-of-order reassembly (out-of-order segments are discarded and cumulatively re-ACKed); passive connections auto-send `FIN` from `CloseWait` when send queue is empty; DNS uses compact binary framing for `A` records only (no DNSSEC, CNAME, referrals, or EDNS0); DHCP uses compact 33-byte local L2 broadcast DORA with 10s offer reservations (no relay agents, option TLV, or ARP decline probing). Benchmarks remain unrun until Phase 11.
- **Exact Deliverables**:
  - UDP datagrams & port demuxing.
  - TCP state machine (`CLOSED`, `LISTEN`, `SYN_SENT`, `SYN_RECEIVED`, `ESTABLISHED`, `FIN_WAIT_1/2`, `CLOSE_WAIT`, `CLOSING`, `LAST_ACK`, `TIME_WAIT`): 3-way handshake, Seq/Ack numbers, RTO retransmission timer (`SimTime`), sliding receive window, basic AIMD congestion window (`cwnd`, `ssthresh`), graceful FIN & RST termination.
  - DNS server/client resolver with `A` records, `TTL` caching, cache expiry, NXDOMAIN/server failure.
  - DHCP server/client simplified DORA (`Discover`, `Offer`, `Request`, `Ack`), address pool, lease expiry/renewal.
  - Extend virtual CLI: `nslookup`, `dig`, `netstat`.
  - Document exact educational simplifications vs RFC 9293 / 1035 / 2131.
- **Architectural Decisions**: ADR-0005.
- **Dependencies**: Phase 3.
- **Test Requirements**:
  - UDP delivery and closed-port drop.
  - TCP 3-way handshake, ordered delivery, retransmission under seeded packet loss (verify RTO & retransmit counter), sliding window throttling, congestion window reaction, graceful teardown & RST.
  - DNS lookup, cache hit (no second wire packet), cache expiry, DNS server down failure.
  - DHCP DORA lease grant, duplicate avoidance, lease expiry.
  - Replay determinism across lossy TCP transfer.
- **Acceptance Criteria**: All L4/App tests pass; zero wall-clock timers; honest RFC approximation docs published.
- **Risks**: TCP edge-case explosion (out-of-order reassembly, duplicate ACK corner cases); mitigated by explicitly starting with verified stop-and-wait/single-gap Go-Back-N before extending to SACK/fast-recovery only if justified.
- **Complexity**: Very High.

### Phase 5 — Axum REST API, WebSocket Streaming & Session Runtime *(Completed — Verified 2026-12-26)*
- **Objective**: Expose the simulation engine through `imperium-api` with isolated session actors, bounded dual-lane WS streaming, auth modes, local JSON persistence, and separated Prometheus runtime metrics.
- **Verification Summary**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings` (0 warnings), `cargo test --workspace --offline` (53/53 passed: `imperium-api` 5, `imperium-cli` 3, `imperium-core` 9, `imperium-engine` 11, `imperium-net` `l2_tests` 9 + `l3_tests` 9 + `l4_tests` 7), `cargo tree -p imperium-core -p imperium-engine -p imperium-net -p imperium-cli --edges normal --depth 1` (zero Tokio/Axum/Firebase/WebSocket deps).
- **Known Phase 5 Notes**: Optional `--features firebase` (`FirebaseJwtVerifier` using `jsonwebtoken` + `reqwest`) is gated and not yet compiled or live-tested against Google JWKS (scheduled alongside Firestore in Phase 9; selecting Firebase without the feature fails closed at startup). Dev-dependency `tokio-tungstenite 0.30` sits alongside `axum 0.8.9`'s transitive `tungstenite 0.29` (harmless for tests, align during Phase 11 dep audit). `SimRngState::word_pos` and `EngineStats::total_latency_ns` now serialize as decimal strings (`serde_u128_str`) and WS/control tagged envelopes use `{"type","data"}` with `serde_json::from_value` deserializers to avoid `serde::de::Content` rejecting `u128` and integer map keys (`BTreeMap<DeviceId, _>`). Benchmarks remain unrun until Phase 11.
- **Exact Deliverables**:
  - `SessionManager` & per-session Tokio actor (`mpsc(128)` inbox, idle timeout cleanup, max sessions/devices/links/events limits, graceful shutdown).
  - Versioned REST API (`/api/v1/...`): session lifecycle (create/start/pause/resume/stop/reset/step/speed), topology commit/diff, scheduled fault injection, packet/event log query + JSON/CSV export, virtual CLI execution, session metrics endpoint, replay snapshot export/load.
  - Dual-lane WS (`/api/v1/ws`): reliable sequenced control lane (`session_epoch`, `seq`, bounded `2,048`-event replay ring, `FullSnapshot` fallback) + lossy batched visual `PacketBatch` (`AggregatedPulse` decimation under high PPS) + `watch` `TelemetrySnapshot`.
  - Auth & persistence: `LocalGuest` mode (server-minted opaque `HttpOnly` cookie, atomic per-guest local JSON store, zero spoofable dev headers) + `FirebaseJwtVerifier` (RS256 JWKS cache) + fail-closed prod guard + single-use 30s WS ticket in initial `Authenticate` frame.
  - Prometheus `/metrics` listener exposing ONLY real runtime metrics (low-cardinality labels).
  - Structured error responses & input validation (`tower-http` limits, CORS allowlist, request timeouts).
- **Architectural Decisions**: ADR-0003, ADR-0004.
- **Dependencies**: `tokio`, `axum`, `tower-http`, `prometheus`, `tracing`, `tracing-subscriber`, `uuid`, `jsonwebtoken` + `reqwest` (only when `firebase` feature enabled).
- **Test Requirements**:
  - Concurrent session isolation test (mutating/crashing Session A leaves Session B untouched).
  - WS reconnect delta replay vs snapshot fallback on epoch change or evicted `seq`.
  - Slow WS consumer backpressure test (drops visual frames, never blocks control lane or other sessions).
  - Auth tests: spoofed `Bearer dev:alice` rejected; guest cookie ownership enforced; unauthenticated WS ticket rejected; fail-closed production boot test.
  - Prometheus scrape check confirming zero `session_id`/`packet_id`/`link_id` or simulated RTT labels.
  - Input validation & resource limit exhaustion tests.
- **Acceptance Criteria**: All API/WS/security tests green; `cargo tree` confirms `imperium-core`/`engine`/`net` remain Tokio-free.
- **Risks**: Axum WS race during snapshot attach; mitigated by atomically reading `(epoch, seq, snapshot)` and subscribing inside the session actor before releasing queued events.
- **Complexity**: High.

### Phase 6 — Next.js Frontend, React Flow Editor & Device Configuration
- **Objective**: Build `apps/web` monochrome engineering shell, strict Editor-vs-Runtime store separation, React Flow canvas, device palette, inspector, and topology import/export.
- **Exact Deliverables**:
  - Next.js App Router + TypeScript strict + Tailwind CSS v4 + `Space Grotesk` / `Geist` / `IBM Plex Mono` (`tabular-nums`). *(Confirm Node.js sandbox/PATH access first.)*
  - Customized monochrome `shadcn/ui` primitives (`Command`, `Dialog`, `Sheet`, `Tabs`, `Tooltip`, `ContextMenu`, `Resizable`, `DropdownMenu`, `ScrollArea`, `Table`, `Select`, `Slider`).
  - `useEditorStore` (Zustand + undo/redo, draft topology, import/export JSON) strictly separated from `useRuntimeStore` + TanStack Query + typed `WireEnvelope` WS client with reconnect/resync.
  - Top toolbar visibly splitting `[EDITOR]` (Select/Connect/Undo/Redo/Commit) from `[SIM RUNTIME]` (Start/Pause/Resume/Stop/Reset/Step/Speed/`SimTime` ns).
  - Left device palette, central React Flow canvas (custom monochrome device nodes, non-color status badges + stroke patterns, drag/connect/multi-select/minimap/context menus), right inspector (properties, interfaces, routing/ARP/MAC/connection tables, link config).
- **Architectural Decisions**: ADR-0003.
- **Dependencies**: `next`, `react`, `@xyflow/react`, `zustand`, `@tanstack/react-query`, `motion`, `tailwindcss`, `shadcn/ui`, `vitest`, `@playwright/test`.
- **Test Requirements**:
  - Vitest tests: editor undo/redo isolation, topology validation, WS reconnect state machine, non-color status badge rendering.
  - Playwright E2E: build `Client -> Switch -> Router -> Server` topology, configure interfaces/routes, commit to backend, undo/redo draft edits, import/export JSON round-trip.
  - Accessibility check: keyboard navigation, focus rings, input-safe shortcuts.
- **Acceptance Criteria**: `tsc --noEmit`, lint, `vitest run`, and Playwright E2E pass; zero SVG packet animations; zero spoofed auth headers.
- **Risks**: React Flow v13 / React 19 / Tailwind v4 peer mismatches; mitigated by verifying installed peer versions and pinning lockfile.
- **Complexity**: High.

### Phase 7 — PixiJS Packet Visualization, Inspector, Virtual Terminal & Metrics
- **Objective**: Bring live authoritative simulation data to life with PixiJS packet rendering, header-level packet inspector, sandboxed virtual CLI console, event timeline, and session observability dashboard.
- **Exact Deliverables**:
  - Imperative `PacketStageController` + PixiJS overlay synchronized to React Flow viewport (`stage.position`/`scale`, object pool, trails, direction chevrons, protocol colors, drop `✕` bursts, retransmissions, congestion indicators, selected packet/path highlight, `AggregatedPulse` rendering under load).
  - Reduced-motion mode (static hop highlights & discrete updates when `prefers-reduced-motion: reduce`).
  - Packet Inspector drawer/tab: Ethernet/IPv4/TCP/UDP/ICMP/DNS/DHCP headers, TTL, traversal history, drop reasons, filters (protocol, src, dst, device, status, `SimTime`), JSON/CSV export.
  - Bottom Virtual Terminal connected to Rust sandboxed CLI endpoint per device.
  - Event Console & deterministic timeline scrubber + session observability dashboard (PDR, latency percentiles, drops by reason, per-link utilization, queue occupancy, retransmissions, convergence time, simulated events/sec).
- **Architectural Decisions**: ADR-0003, ADR-0004.
- **Dependencies**: `pixi.js` (no DOM packet nodes).
- **Test Requirements**:
  - Vitest tests: interpolation math (`SimTime`), pool reuse, decimation aggregation rendering, inspector filtering, CSV escaping.
  - Playwright E2E: run `ping` & `traceroute` in virtual terminal, verify authoritative packets animate on canvas, filter dropped packets, export JSON/CSV.
  - Manual/automated DOM count check verifying zero per-packet DOM/SVG elements under burst traffic.
- **Acceptance Criteria**: Smooth visual sync across pan/zoom; authoritative-only packets; exact CSV/JSON export; zero fake metrics.
- **Risks**: PixiJS WebGL context loss or React StrictMode double-mount leaks; mitigated by explicit destroy/re-init lifecycle and `ResizeObserver` cleanup.
- **Complexity**: High.

### Phase 8 — Advanced Protocols, Routing & Chaos Engineering
- **Objective**: Add Link-State routing, ECMP, 802.1Q VLANs, NAT/PAT, stateful firewall, virtual load balancer, simplified HTTP/1.1, and deterministic chaos fault injection.
- **Exact Deliverables**:
  - Routing: Link-State routing (LSA flooding + SPF), ECMP forwarding, convergence-time instrumentation & alternative path inspection.
  - Protocols/Devices: 802.1Q VLAN switch port access/trunking, NAT/PAT translation table & expiry, stateful firewall ACL rule engine (ordered rules, default deny/allow, connection tracking), virtual load balancer (round-robin, least-connections, health checks), simplified HTTP/1.1 simulation.
  - Chaos Engine: deterministic scheduled fault timeline (`Router/Switch failure`, `Link cut`, `Latency spike`, `Packet loss`, `Bandwidth reduction`, `Queue congestion`, `DNS failure`, `Network partition`, `Firewall misconfig`) + before/after metric comparison view.
- **Architectural Decisions**: ADR-0002, ADR-0005.
- **Dependencies**: Phases 4–7.
- **Test Requirements**:
  - VLAN broadcast isolation vs trunk forwarding; NAT port mapping/return translation/expiry; firewall stateful allow/deny & log reason; LB distribution & failover on backend down; HTTP over simulated TCP.
  - Link-State convergence & ECMP distribution tests.
  - Deterministic chaos comparison: before/during/after PDR, latency, retransmissions, convergence, recovery time.
- **Acceptance Criteria**: All tests & replay determinism green; explicit doc entries for educational simplifications.
- **Risks**: Feature sprawl; implement each sub-feature in an isolated PR/commit slice with its own test suite before moving to the next.
- **Complexity**: Very High.

### Phase 9 — Educational Scenarios, Cloud Persistence, Auth & Replay UI
- **Objective**: Ship 10 state-validated interactive scenarios, optional Firebase Auth + Firestore saved projects with security rules, sharing by Clone/Fork, and full replay playback UI.
- **Exact Deliverables**:
  - 10 scenario fixtures & simulation-state validators (never UI-click validators):
    1. Working LAN
    2. Two subnets
    3. Incorrect default gateway diagnosis
    4. Static routes
    5. Routing loop resolution
    6. TCP retransmission under packet loss
    7. Router failure recovery
    8. DNS and DHCP configuration
    9. Firewall rule diagnosis
    10. Resilient enterprise network
  - Optional hints, explanations, objective pass/fail driven strictly by engine events/packet delivery.
  - Optional Firebase Auth + Firestore client integration + committed `firestore.rules` (strict owner read/write, schema/size validation) + offline/local JSON seamless fallback.
  - Replay loader/timeline UI (step/scrub/compare two runs with identical seed or fault schedule).
- **Architectural Decisions**: ADR-0004.
- **Dependencies**: `firebase` (optional), Phase 8.
- **Test Requirements**:
  - Backend scenario validator tests: each scenario fails initially (broken config), passes with reference solution, rejects partial/cheated configs.
  - Firestore rules emulator tests (if Firebase CLI available) or static audit.
  - Replay determinism E2E: export run -> reload -> replay yields identical event count/hash/metrics.
- **Acceptance Criteria**: All 10 scenarios verified end-to-end; guest mode works with zero Firebase env vars.
- **Risks**: Firestore security rule gaps; default-deny rules + strict owner UID match + size limits.
- **Complexity**: Medium–High.

### Phase 10 — Creative Landing Page, ASCII Artwork & Accessibility Polish
- **Objective**: Craft IMPERIUM's signature monochrome landing experience backed by an actual simulator replay fixture, ensuring responsive layout and reduced-motion accessibility.
- **Exact Deliverables**:
  - Massive kinetic `IMPERIUM` wordmark (`Space Grotesk`, `Text Pressure`).
  - Original animated ASCII globe / generative network sculpture (`<canvas>`/`<pre>`).
  - Real simulator replay fixture running inside the actual PixiJS renderer on the landing page (clearly labeled as deterministic replay fixture).
  - React Bits (`ASCII Text`, `Text Pressure`, `Decrypted Text`, `Scroll Velocity`, `Scroll Reveal`, `Variable Proximity`, `Pixel Trail`) + `GSAP` (`ScrollTrigger`) + `motion/react`.
  - Honest protocol capabilities/simplifications section (zero fabricated claims).
  - Responsive audit + keyboard + `prefers-reduced-motion` + screen reader `aria-live` polish.
- **Architectural Decisions**: `imperium-visual-craft`.
- **Dependencies**: `gsap`, React Bits components (vendored under `apps/web/src/components/react-bits/`).
- **Test Requirements**:
  - Playwright E2E landing -> launch simulator flow, reduced-motion media emulation check, keyboard focus order check, mobile/tablet drawer fallback check.
  - Performance check: landing page animations pause offscreen & under reduced motion; Lighthouse/CWV check (measured, never fabricated).
- **Acceptance Criteria**: Passes a11y/reduced-motion/E2E checks; strictly adheres to monochrome IMPERIUM identity.
- **Risks**: Heavy canvas/GSAP hurting LCP or mobile FPS; mitigate with lazy mounting, capped DPR, and static fallback on reduced motion.
- **Complexity**: Medium.

### Phase 11 — Load Testing, Security Review, Benchmarks, CI/CD & Docker Release
- **Objective**: Harden, profile, benchmark, containerize, automate CI, and prepare open-source release docs.
- **Exact Deliverables**:
  - `benchmarks/` Criterion suite measuring increasing topology sizes (10, 50, 200, 1,000 nodes) and packet volumes (1k, 10k, 100k, 1M events) — reporting real measured numbers only.
  - Optimization pass strictly guided by profiling bottlenecks (`cargo flamegraph` / perf).
  - Security review checklist: input fuzz/bounds, WS origin/ticket/rate limits, CORS, CSP headers, secret scan, `cargo audit` / `pnpm audit`, dependency license check.
  - `docker/` multi-stage Dockerfiles (non-root user, minimal runtime image) + `docker-compose.yml` (local guest mode by default).
  - `.github/workflows/`: `cargo fmt`, `clippy`, `test`, `tsc`, lint, `vitest`, `playwright`, Docker build.
  - Complete open-source docs: `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `LICENSE` (`Apache-2.0` — added in Phase 2).
- **Architectural Decisions**: All ADRs finalized.
- **Dependencies**: `criterion`, Docker, GitHub Actions.
- **Test Requirements**:
  - Reproducible load test & memory ceiling test across concurrent sessions.
  - Clean `docker compose up` smoke test in local guest mode with zero external cloud services.
  - Full CI matrix green on clean checkout.
- **Acceptance Criteria**: All automated checks, benchmarks, security audit, and release docs complete and verified with real outputs.
- **Risks**: Cross-platform CI differences (Windows dev vs Linux Docker/CI); mitigated by portable `ChaCha8Rng`, integer time math, and running Linux container smoke tests.
- **Complexity**: Medium–High.

---

## Risk Register Summary

| Risk | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Non-determinism leaking via `HashMap`, RNG, or live WS commands | Critical (breaks core thesis) | High | Enforce `BTreeMap`, `ChaCha8Rng`, integer `SimTime`, `EventPriority`, scheduled mutations, automated replay tests in CI |
| Scope creep / premature RFC perfectionism | High (stalls project) | High | Strict MVP cut, documented educational simplifications, phase approval gates |
| WS overload / browser DOM collapse at high PPS | High | Medium | Dual WS lanes, bounded channels, `AggregatedPulse` decimation, PixiJS pooled canvas |
| Auth misconfiguration or spoofable dev bypass | Critical (security) | Medium | No `dev:<uid>` headers, server-minted opaque guest cookie, single-use WS ticket, fail-closed prod guard |
| L2 broadcast storm or L3 routing-loop event explosion | Medium | High | Bounded event queue, TTL decrement + ICMP Time Exceeded, Bellman-Ford split horizon/max metric |
| Windows sandbox `node`/`pnpm` permission block | Medium (blocks Phase 6) | Confirmed | Resolve Node.js path/sandbox access before Phase 6 approval |
| React 19 / Next 16 / `@xyflow/react` / `shadcn/ui` churn | Medium | Medium | Verify peer deps at Phase 6 install, commit lockfile immediately |
| Unbounded Prometheus cardinality | Medium | Medium | Strict separation: runtime metrics only in Prometheus; sim metrics in session-scoped API/WS |
