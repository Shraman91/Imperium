# Changelog

All notable changes to IMPERIUM are documented in this file.

## [Unreleased]

### Phase 1 — Core Types, Topology Graph & Deterministic DES Engine (2026-12-25)
- Added Cargo workspace (`Cargo.toml`, `Cargo.lock`, `.gitignore`) with `#![forbid(unsafe_code)]`, `missing_docs`, and clippy denials for `unwrap_used`, `expect_used`, `dbg_macro`, and `todo`.
- Added `imperium-core`: strongly typed IDs, integer nanosecond `SimTime`, `MacAddr`, validated `Ipv4Cidr` (implemented directly over `std::net::Ipv4Addr`, dropping `ipnet`), `ResourceLimits`, `DropReason`, `PacketState`, `SimPacket`, and `petgraph`-backed `Topology` with deterministic `BTreeMap` indices, validation, cascading device removal, and JSON import/export.
- Added `imperium-engine`: headless synchronous discrete-event simulation engine with monotonic `SimClock`, `(SimTime, EventPriority, EventId)` min-heap `Scheduler`, portable `ChaCha8Rng` (`SimRng` with serializable cursor state and rejection sampling), directional TX queues with `u128` serialization delay (`div_ceil`), propagation/jitter/integer-PPM loss, live scheduled `TopologyMutation` events, bounded event log, full JSON `SimSnapshot` save/restore, SHA-256 `state_hash()`, and `ReplayTrace` execution.
- Added `imperium-cli`: headless fixture runner (`run`, `verify-replay`) with 16 MiB bounded fixture reads and two sample JSON fixtures under `tests/fixtures/`.
- Verified 23/23 workspace tests (`imperium-core`: 9, `imperium-engine`: 11, `imperium-cli`: 3), clean `cargo clippy --workspace --all-targets --offline -- -D warnings`, clean `cargo fmt`, and zero async/network/Firebase dependencies via `cargo tree`.

### Phase 0 — Architecture, ADRs, Skills & Plan (2026-12-25)
- Added five verified workspace skills under `.agents/skills/`.
- Added `ARCHITECTURE.md`, `IMPLEMENTATION_PLAN.md`, and ADRs `0001` through `0005`.
