---
name: imperium-authoritative-bridge
description: Use when building or changing IMPERIUM's Axum REST API, WebSocket streaming, session manager, authentication, persistence, metrics/Prometheus endpoints, or Next.js state/PixiJS packet-sync boundary.
---

# IMPERIUM Authoritative Backend-to-Frontend Bridge

Core principle: the Rust backend is the single source of truth for simulation state, events, and packet motion. The frontend renders actual backend events — it never fabricates packet paths or spoofs identities.

## Non-Negotiable Rules

1. **Zero invented packet movements**: On user actions (`ping`, traffic generation, link cut), send a command to the backend and animate ONLY packets/drops emitted by authoritative backend `SimEvent`s. Do NOT run client-side BFS/routing guesses to spawn "optimistic" packets.
2. **Editor vs Runtime separation**: Keep draft topology editing (drag, connect, edit properties, undo/redo in Zustand) strictly distinct from runtime simulation state (server-authoritative play/pause/step/reset, live events, scheduled faults). Committing topology changes while running sends explicit deterministic commands to the backend.
3. **Strict session isolation & ownership**: Each simulation session owns isolated mutable state (no shared mutable sim state across users). Authenticate saved projects and WebSocket sessions (short-lived opaque single-use WS ticket or initial auth frame — never long-lived JWT in URL query strings).
4. **Offline guest mode without spoofable dev bypass**: When Firebase is unconfigured, run explicit **local guest mode** (server-generated opaque session token + local JSON persistence, no shared cloud state). NEVER accept client-supplied `Authorization: Bearer dev:<uid>` or `?devUser=alice` strings to impersonate users, and fail closed if cloud auth is required in production.
5. **Bounded channels, sequencing & reconnect**:
   - Use bounded `tokio::sync::mpsc` / `broadcast` channels with explicit backpressure policies (never unbounded queues).
   - Separate reliable sequenced control/topology events (monotonic `seq` + `session_epoch` + bounded replay ring) from high-rate packet visualization streams.
   - Reconnect sends `{ session_id, session_epoch, last_seq }`: replay delta if within buffer, else send authoritative full snapshot.
6. **PixiJS rendering & backpressure**: Render animated packets in **PixiJS** (never thousands of SVG/DOM nodes). Under high packet rates, batch/aggregate/sample visual pulses on the stream while keeping the authoritative simulation event log and counters exact.
7. **Separate simulated vs real metrics**: Expose ONLY real application/runtime metrics on Prometheus `/metrics` (HTTP latency, WS connections, active sessions, tick wall-time, WS backpressure drops). Serve simulated network metrics (`PDR`, simulated latency, drops, queue occupancy, retransmissions, convergence time) strictly on session-scoped API/WS endpoints — never mix them or attach unbounded `packet_id`/`session_id`/`link_id` labels to Prometheus.

## Wire Format Discipline

Start with versioned, typed JSON envelopes matching Rust Serde types and TypeScript strict interfaces. Introduce binary encodings only after profiling demonstrates a real serialization bottleneck.

## Red Flags — STOP and Fix

- Launching an "optimistic ICMP pulse" from frontend BFS before backend confirms path.
- Mixing `imperium_sim_ping_rtt_seconds` into real server Prometheus metrics.
- Accepting `?devUser=` or `Bearer dev:<id>` headers for authentication.
- Creating SVG `<circle>` or DOM `<div>` elements per animated packet.
- Sharing a mutable simulation graph across different users' sessions.
