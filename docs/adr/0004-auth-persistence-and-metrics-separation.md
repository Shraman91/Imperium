# ADR-0004: Auth Modes, Persistence Strategy & Metrics Separation

- **Status:** Proposed (Phase 0)
- **Date:** 2026-12-25

## Context
IMPERIUM must support optional Firebase Auth + Firestore cloud persistence, work locally without cloud services, enforce session ownership/isolation, prevent spoofable dev bypasses, and expose Prometheus metrics safely.

## Decision
1. **Local Guest Mode (no spoofable headers)**: When Firebase is absent in development (or `IMPERIUM_AUTH_MODE=local_guest` is explicitly set for self-hosted Docker Compose), the backend mints an opaque 256-bit CSPRNG token stored in an `HttpOnly; SameSite=Lax` cookie mapped to `guest_<uuid>`, persisting projects atomically to local JSON files. Client-supplied `Bearer dev:<uid>` or `?devUser=` strings are **never** accepted.
2. **Production fail-closed**: Production/release mode without Firebase config and without explicit `IMPERIUM_AUTH_MODE=local_guest` refuses to boot.
3. **Firebase Cloud Mode (zero backend service account key for MVP)**: Backend verifies Firebase RS256 ID tokens via cached Google JWKS (`jsonwebtoken`), enforcing `aud`, `iss`, `exp`. Frontend persists user-owned saved topologies directly to Firestore governed by strict `firestore.rules` (owner UID match, schema & size caps).
4. **WebSocket auth**: Single-use 30-second opaque ticket minted by `POST /api/v1/sessions/{id}/ws-ticket` and transmitted inside the initial WS `Authenticate` frame (never long-lived JWT in URL query strings).
5. **Cross-user sharing via Clone/Fork**: Each `SimSession` owns isolated mutable state. Sharing clones an immutable snapshot/seed into a new session owned by the recipient (optional read-only spectator mode later).
6. **Strict metrics separation**:
   - **Prometheus `/metrics`** (dedicated internal listener): real application/runtime metrics ONLY (`HTTP`, `WS`, active sessions, tick wall-time, WS backpressure drops) with strictly bounded labels.
   - **Session-scoped API/WS telemetry**: simulated network metrics (`PDR`, simulated latency, drops by reason, queue occupancy, retransmissions, convergence time).
7. **Defer Redis**: Single-node sticky in-memory session actors first; Redis only if horizontal multi-replica scaling becomes necessary.

## Alternatives Considered
- **Firebase Admin SDK on Rust backend**: No official Rust SDK exists, and shipping service account JSON keys raises operational secret-handling risk.
- **Dev bypass via `?devUser=alice`**: Convenient for demos, but establishes dangerous auth-spoofing patterns in production codepaths.
- **Pushing simulated RTT/PPS into Prometheus**: Risks unbounded cardinality OOM (`session_id`/`link_id`) and confuses simulated student faults with real backend outages.

## Trade-offs & Consequences
- **Pros**: Frictionless offline/guest/Docker local use, zero service account keys required, strict ownership isolation, clean SRE vs simulation observability.
- **Cons**: Local JSON mode assumes a single API process owns `./data/local-guest`; multi-node HA requires adding Redis/shared storage later.
