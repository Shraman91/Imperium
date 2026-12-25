# ADR-0002: Deterministic Discrete-Event Engine Design

- **Status:** Proposed (Phase 0)
- **Date:** 2026-12-25

## Context
IMPERIUM requires reproducible experiments, deterministic replay, single-event stepping, live fault injection, and headless execution independent of wall-clock sleeps or async runtimes.

## Decision
1. **Synchronous headless engine**: `imperium-engine` has zero Tokio/async/wall-clock dependencies. Wall-clock pacing (`speed_multiplier`) lives strictly in the outer session actor inside `imperium-api`.
2. **Integer virtual clock**: `SimTime(pub u64)` in nanoseconds; serialization delay uses `u128` intermediate math (`div_ceil`) to avoid overflow and floating-point drift.
3. **Total-order priority queue key**: `(SimTime, EventPriority, EventId)` using `BinaryHeap<Reverse<Event>>`, where `EventPriority` orders simultaneous timestamps explicitly: `TopologyMutation(0) < ControlTimer(1) < LinkState(2) < PacketTx(3) < PacketArrival(4) < Telemetry(5)`.
4. **Deterministic data structures & PRNG**: `BTreeMap`/`BTreeSet` for all iterated simulation state; `ChaCha8Rng` with explicit seed; packet loss expressed as integer PPM (`0..=1_000_000`).
5. **Quantized live mutations**: Live topology edits and fault injections arriving while running are mapped to a deterministic `next_control_tick` and scheduled as `EventKind::TopologyMutation` — never applied mid-step on wall-clock timer wakeups.
6. **Bounded resources & explicit drops**: Hard limits on event queue, directional TX queues (packets + bytes), ARP hold queues, MAC tables, and event log ring. Every drop emits an explicit `DropReason`.
7. **TX-kick queue model**: At most one active `PacketTx` event is queued per link direction at a time, preventing priority-queue flooding during traffic bursts.

## Alternatives Considered
- **Tokio `sleep_until` paced scheduler inside core**: Breaks headless testing, ties simulation accuracy to OS timer jitter (1–15 ms on Windows), and risks race conditions on live commands.
- **`SmallRng` + `HashMap` + `(timestamp_ns, seq)`**: Slightly faster micro-benchmarks, but `SmallRng` is explicitly non-portable across versions/platforms, `HashMap` iteration order is randomized, and missing `EventPriority` makes simultaneous link-down vs arrival order-dependent.
- **Pre-scheduling every packet's `PacketTx` ahead**: Simplifies link code, but blows up heap size under bursts and complicates queue-drop cancellation on link failure.

## Trade-offs & Consequences
- **Pros**: Cross-OS bit-exact replay, trivial snapshot/restore, fast CPU-speed headless testing and scenario grading, accurate congestion/drop-tail modeling.
- **Cons**: `BTreeMap` and `ChaCha8Rng` carry slight CPU overhead vs `HashMap`/`SmallRng` (acceptable; profile before considering indexed arena optimizations in Phase 11).
