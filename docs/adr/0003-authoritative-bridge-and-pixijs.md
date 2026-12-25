# ADR-0003: Authoritative Backend Bridge, Dual-Lane WebSocket & PixiJS Rendering

- **Status:** Proposed (Phase 0)
- **Date:** 2026-12-25

## Context
The frontend must visualize thousands of packets smoothly without collapsing the DOM or inventing fake packet movements, while keeping React Flow editing responsive and surviving WebSocket disconnects.

## Decision
1. **Strict backend authority**: Every animated packet pulse and drop marker corresponds to real backend `SimEvent`s. The frontend never runs client-side BFS/routing guesses or spawns optimistic ICMP pulses.
2. **Editor vs Runtime state separation**: Draft topology editing (`useEditorStore`, undo/redo) is separated from authoritative runtime state (`useRuntimeStore`, server-driven play/pause/step/reset). Committing draft changes sends an explicit `ApplyTopologyDiff` command.
3. **Dual-lane WebSocket streaming**:
   - **Control lane (reliable, sequenced)**: `session_epoch`, monotonic `seq`, bounded replay ring (`2,048` events). Reconnect sends `(session_id, session_epoch, last_seq)`: delta replay if in range, else `FullSnapshot`.
   - **Visual packet & telemetry lane (lossy/conflated)**: 16–33 ms batched versioned JSON `WireEnvelope` (`v: 1`). Above a per-link pulse threshold, emit `AggregatedPulse` summaries while backend counters and event log stay 100% lossless.
4. **PixiJS imperative overlay**: A transparent `pointer-events: none` PixiJS `<canvas>` synchronized imperatively to React Flow's viewport transform renders pooled packet chevrons, trails, retransmissions, drops, and aggregated pulses — zero DOM/SVG elements per packet.
5. **Versioned JSON first**: Defer custom binary codecs (`bincode`/FlatBuffers) until profiling proves JSON serialization is a bottleneck.

## Alternatives Considered
- **Optimistic frontend ICMP pulse on click**: Lowers perceived click latency by ~20–60 ms, but violates the core invariant by showing paths that ACLs, ARP misses, or link faults may immediately contradict.
- **SVG `<circle>` animation inside React Flow edges**: Simpler initially, but causes severe React/DOM layout thrashing above a few hundred concurrent packets.
- **Single WS broadcast channel for everything**: High-rate packet bursts starve or evict critical topology/control events on slow tabs.

## Trade-offs & Consequences
- **Pros**: Faithful engineering instrument, bounded server memory, graceful reconnect recovery, 60fps packet animation capacity (to be measured in Phase 7/11), clean schema debugging.
- **Cons**: ~20–60 ms round-trip + batch latency before user actions show packets; slightly higher WS wiring complexity for dual lanes and PixiJS viewport sync.
