---
name: imperium-protocol-modeling
description: Use when implementing, modifying, testing, or documenting IMPERIUM virtual network protocols (Ethernet, ARP, VLAN, IPv4, ICMP, UDP, TCP, DNS, DHCP, HTTP, NAT, Firewall), routing algorithms, or virtual terminal commands.
---

# IMPERIUM Protocol & Routing Modeling

Core principle: packets move strictly through real per-device protocol state machines in the Rust simulation engine — NEVER via omniscient graph-path shortcuts, wall-clock timers, or host OS commands.

## Non-Negotiable Rules

1. **Authoritative Rust state machines**: Implement all protocol, routing, and CLI command logic in Rust crates (`imperium-protocols`, `imperium-routing`, `imperium-devices`), scheduled through the DES engine. NEVER implement forwarding logic in TypeScript or use `setTimeout` / `performance.now()`.
2. **No oracle forwarding**: Forward each hop via actual switch MAC learning tables, ARP cache + Request/Reply + hold queue + expiry, CIDR validation, IPv4 longest-prefix match (LPM), and TTL decrement. Graph algorithms (`BFS`, `Dijkstra`, `Bellman-Ford`, link-state) compute routing tables or reachability inspection views — they MUST NOT bypass per-hop forwarding tables.
3. **Explicit errors, never silent drops**: Missing routes emit `ICMP Destination Unreachable` (and `DropReason::NoRoute`); `TTL == 0` after decrement emits `ICMP Time Exceeded` (and `DropReason::TtlExpired`).
4. **Deterministic protocol state**: Generate ICMP IDs, ephemeral ports, DHCP leases, ARP expiry, TCP RTOs, and sequence numbers from the session's `ChaCha8Rng` and `SimTime`. NEVER use `Math.random()`, `SystemTime`, or wall-clock RTT.
5. **Honest approximation labeling**: Every protocol module doc and README section MUST explicitly separate:
   - **Simulated behavior** (what tests actually verify)
   - **Educational simplifications** (e.g., omitted checksums, ICMP-probe vs UDP-probe traceroute, simplified congestion control)
   NEVER claim full RFC compliance unless demonstrated by explicit compliance tests.
6. **Sandboxed virtual CLI**: Parse `ping`, `traceroute`, `ip addr`, `ip route`, `arp`, `nslookup`, `dig`, `netstat`, `show interfaces`, `show mac-table`, `show routing-table` with a strict typed command parser targeting virtual device state. NEVER spawn shells, subprocesses, or host sockets.

## Required Test Matrix per Protocol

| Category | Must Verify |
|---|---|
| Happy path | End-to-end encapsulation, forwarding, decapsulation, reply RTT from `SimTime` |
| State & aging | MAC learning/move, ARP hold-queue + expiry, DNS cache TTL, DHCP lease expiry |
| Failure & drop | No route, TTL expiration, routing loop, packet loss, link down, firewall deny |
| Invalid input | Bad CIDR/prefix, malformed mask, unknown CLI command, oversized payload |
| Determinism | Identical seed + topology produces identical frame/packet sequence and RTT |

## Red Flags — STOP and Fix

- Pre-populating static ARP caches to skip Request/Reply and hold-queue logic.
- Running Dijkstra per packet instead of consulting each router's forwarding table.
- Leaving `'TCP'` in an enum while docs imply handshake or retransmission works.
- Computing `rtt` with `performance.now()` or `Instant::now()` instead of `SimTime`.
