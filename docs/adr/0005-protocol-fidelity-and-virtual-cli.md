# ADR-0005: Protocol Fidelity Scope & Sandboxed Virtual CLI

- **Status:** Proposed (Phase 0)
- **Date:** 2026-12-25

## Context
IMPERIUM models protocols spanning L2–L7 plus NAT, firewalling, load balancing, and routing algorithms, and exposes an interactive terminal per device. Unbounded RFC ambitions stall implementation, while fake/oracle forwarding destroys educational value.

## Decision
1. **Real per-hop forwarding**: Every packet moves through actual device state machines (Switch MAC tables, ARP Request/Reply + hold queue, IPv4 LPM routing table, TTL decrement, firewall ACLs, NAT tables) scheduled by the DES engine. Graph algorithms (`BFS`, `Dijkstra`, `Bellman-Ford`, `Link-State`) populate routing tables or observable views — they never bypass per-hop forwarding.
2. **Honest educational approximation matrix**: Every protocol module and doc entry explicitly separates *verified simulated behavior* from *educational simplifications*. No RFC compliance claim is permitted without explicit compliance tests.

| Protocol / Feature | Simulated Behavior (Planned) | Explicit Simplifications (Not RFC-Full) |
|---|---|---|
| Ethernet II / Switch | Frame headers, MAC learning/move/aging, unicast/broadcast/flood | No STP/RSTP in MVP (loops bounded by queue/event caps); no CRC bit errors |
| ARP | Dynamic Request/Reply, cache TTL expiry, bounded hold queue, retry/timeout | No gratuitous ARP or ARP spoofing in MVP |
| IPv4 / CIDR / LPM | Prefix validation, LPM + deterministic tie-break, TTL decrement | No IP options, DSCP/ECN, fragmentation/MTU reassembly, or header checksum recalculation |
| ICMP | Echo Req/Rep, Time Exceeded, Dest Unreachable, error-loop guard | Simplified payload summary inside error messages |
| Traceroute | Incrementing-TTL ICMP Echo probes (`1..=max_hops`) | Uses ICMP probes rather than Unix-style UDP high-port probes |
| UDP | Src/dst ports, length, port demuxing | No checksum verification |
| TCP | State machine, 3-way handshake, Seq/Ack, RTO retransmit, sliding window, basic AIMD cwnd, FIN/RST | No SACK, window scaling, timestamps, delayed ACK, full Karn's/CUBIC, or PAWS |
| DNS | `A` record lookup, TTL cache, expiry, NXDOMAIN/down | No DNSSEC, iterative root referrals, zone transfers, or EDNS0 |
| DHCP | Simplified DORA, pool allocation, lease expiry/renewal | No relay agents, DHCP options negotiation, or decline probing |
| HTTP | Simplified HTTP/1.1 request/response over virtual TCP | No TLS/HTTPS, chunked encoding, HTTP/2, or HTTP/3 |
| NAT / Firewall / LB | Dynamic PAT table + expiry; stateful ACLs; RR/least-conn LB | IPv4-only; simplified connection tracking states |

3. **Sandboxed virtual CLI**: Commands are parsed by a typed Rust parser into enum variants (`CliCommand`) executed purely against virtual device state inside the simulation engine. Zero shells, subprocesses, host DNS, or host sockets.

## Alternatives Considered
- **Full RFC 9293/1035/2131/791 compliance**: Multi-year engineering effort with minimal incremental value for interactive topology simulation.
- **Oracle shortest-path packet routing**: Fast to build, but fails to teach ARP, misconfigured gateways, asymmetric routing, MAC aging, or routing loops.

## Trade-offs & Consequences
- **Pros**: Honest, pedagogically authentic, incrementally testable, safe against command injection.
- **Cons**: Experienced network engineers may notice omitted edge features (e.g., fragmentation, STP, SACK) — mitigated by explicit UI/doc labeling.
