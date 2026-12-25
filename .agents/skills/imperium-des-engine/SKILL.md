---
name: imperium-des-engine
description: Use when implementing, modifying, or debugging IMPERIUM's Rust discrete-event simulation engine, virtual clock, event queue, link delay/loss models, PRNG, snapshots, replay, or live topology mutations.
---

# IMPERIUM Discrete-Event Simulation Engine

Core principle: given the same initial topology, seed, and scheduled event stream, the engine MUST produce bit-identical events, timestamps, metrics, and final state on every OS and run — with zero wall-clock or async runtime coupling inside the core crate.

## Non-Negotiable Rules

1. **Headless synchronous core**: `imperium-engine` MUST compile and run without Tokio, Axum, Firebase, WebSockets, or network access. Pacing/wall-clock speed belongs strictly in an outer driver/session runner.
2. **Integer virtual clock**: Store `SimTime` as `u64` nanoseconds (or `u128` intermediate math for serialization delay). NEVER use `f64` accumulation, `Instant::now()`, `SystemTime::now()`, or `sleep` inside simulation logic.
3. **Total-order event key**: Order the priority queue strictly by `(SimTime, EventPriority, EventId)` where `EventPriority` is an explicit enum (e.g., `TopologyMutation < ControlTimer < LinkState < PacketTx < PacketArrival < Telemetry`) and `EventId` is a monotonic `u64`.
4. **Deterministic collections**: NEVER let `HashMap` or `HashSet` iteration order affect event scheduling, broadcasts, ARP/routing lookups, or snapshots. Use `BTreeMap`/`BTreeSet` or stable sorted `Vec` for any state iterated during simulation.
5. **Portable seeded PRNG**: Use `ChaCha8Rng` (explicit `u64`/32-byte seed per session). NEVER use `SmallRng`, `thread_rng()`, `rand::rng()`, or OS entropy.
6. **Scheduled topology mutations**: Live failures, recoveries, and edits MUST be injected as timestamped `EventKind::TopologyMutation` events at a deterministic virtual timestamp (e.g. `next_control_tick` or current `SimTime` before stepping), NEVER mutated immediately from wall-clock `tokio::select!` wakeups.
7. **Bounded resources & explicit drops**: Enforce hard caps on event queue depth, per-link TX buffer capacity, per-device buffer capacity, and session event log size. Record an explicit `DropReason` (`QueueFull`, `LinkDown`, `RandomLoss`, `TtlExpired`, `NoRoute`, `FirewallDeny`, `QueueLimit`). NEVER use `unbounded_channel()` or silent drops.
8. **Zero `unsafe`, zero panics on runtime paths**: Avoid `unwrap()`/`expect()` in engine code and return typed `thiserror` errors. Do not open host sockets or run OS commands.

## Red Flags — STOP and Fix

| Rationalization | Reality |
|---|---|
| "`SmallRng` is faster and seeded" | Not portable across platforms/versions; breaks replay determinism. Use `ChaCha8Rng`. |
| "`HashMap` lookup doesn't affect order" | Until someone iterates it for ARP floods, neighbor broadcasts, or snapshots. Use `BTreeMap`. |
| "`(timestamp_ns, seq)` is enough" | Simultaneous link-down and packet-arrival depend on insertion order. Include explicit `EventPriority`. |
| "`set_link_state_now` in `select!`" | Exact virtual timestamp depends on OS timer wakeup; breaks replay. Schedule an event. |
| "Unbounded TX queue / channel for simplicity" | Hides congestion behavior and enables OOM. Cap queues and emit `DropReason::QueueFull`. |
| "Couple `run_at_speed` with Tokio inside `Scheduler`" | Violates headless core isolation. Keep `step()` / `run_until()` sync in the engine crate. |

## Verification Checklist

- Replay test: two runs with identical seed + inputs yield byte-equal event logs and final state hash.
- Ordering test: simultaneous `TopologyMutation`, timer, and `PacketArrival` fire in `EventPriority` order.
- Queue overflow test: burst exceeding link queue capacity emits `DropReason::QueueFull`.
- Snapshot round-trip: snapshot at event `k` -> restore -> run to `n` equals uninterrupted run to `n`.
