# ADR-0001: Consolidate Proposed 9-Crate Workspace into 5 Crates

- **Status:** Proposed (Phase 0)
- **Date:** 2026-12-25

## Context
The initial prompt proposed 9 Rust crates: `imperium-core`, `imperium-topology`, `imperium-engine`, `imperium-protocols`, `imperium-routing`, `imperium-devices`, `imperium-scenarios`, `imperium-api`, and `imperium-cli`.

## Decision
Consolidate into **5 crates** with a strict acyclic dependency DAG:
1. `imperium-core` (types, IDs, `SimTime`, `Topology` graph, validation, JSON serialization)
2. `imperium-engine` (headless synchronous DES scheduler, clock, `ChaCha8Rng`, links, snapshots, replay)
3. `imperium-net` (clean internal modules: `protocols`, `routing`, `devices`, `cli`, `scenarios`, `metrics`)
4. `imperium-api` (Tokio session actors, Axum REST/WS, auth, local guest store, Prometheus runtime metrics)
5. `imperium-cli` (headless runner, replay verifier, scenario validator, benchmark driver)

## Alternatives Considered
- **9 separate crates**: Mirrors domain labels cleanly, but creates unnecessary trait indirection and coupling pain between `protocols`, `routing`, and `devices`, plus extra Cargo compilation/linking overhead in early phases.
- **Single monolithic crate**: Simplest initially, but fails to enforce at compile time that the simulation core remains free of Tokio, Axum, WebSockets, and HTTP dependencies.

## Trade-offs & Consequences
- **Pros**: Compile-time isolation of the headless simulation core (`core`/`engine`/`net`/`cli` never depend on Tokio/Axum); zero circular-dependency friction across Phases 2–4; faster incremental builds.
- **Cons**: Internal discipline is needed to keep `imperium-net` submodules decoupled (enforced via module visibility and code review).
- **Reversibility**: Any submodule (`protocols`, `scenarios`, etc.) can be extracted into its own crate later if independent versioning or compile parallelism justifies it.
