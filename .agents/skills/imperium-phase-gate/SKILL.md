---
name: imperium-phase-gate
description: Use when finishing an IMPERIUM development phase, preparing a milestone commit, updating phase documentation, or transitioning between Phases 0 through 11.
---

# IMPERIUM Phase Gate Checklist

**REQUIRED SUB-SKILLS:** Follow `superpowers:verification-before-completion` for all test/build claims and `superpowers:systematic-debugging` for any failure or flake. Do NOT duplicate those steps here.

## Mandatory IMPERIUM Gates

1. **Permission gate**: NEVER start Phase N+1 (nor write its code, stubs, or draft files) until the user gives explicit approval for Phase N+1. Quarantine any premature draft files before closing Phase N.
2. **Quality & security audit**: Before asking to close a phase, verify:
   - Rust (when present): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (parallel, zero `#[ignore]` workarounds, zero disabled lints).
   - Frontend (when present): typecheck (`tsc --noEmit`), lint, `vitest run`, and applicable Playwright E2E tests.
   - Security sweep: zero unnecessary `unsafe`, zero host networking/raw sockets, zero shell/OS command execution, zero committed secrets/keys, bounded queues and input validation on new paths.
   - Anti-placeholder check: zero mocked production logic, stubbed success paths, or silently swallowed errors.
3. **Documentation sync**: Update phase status and accurate limitations in `IMPLEMENTATION_PLAN.md`, `CHANGELOG.md`, and affected `ARCHITECTURE.md` / `docs/adr/` entries. Never mark unverified features or unrun benchmarks as done.
4. **Honest milestone report**: Report exact executed command results, real measured numbers (never extrapolated throughput), known limitations/educational approximations, and security notes.
5. **Commit hygiene**: Create a conventional commit (`feat:`, `docs:`, `test:`, `chore:`) for the completed milestone. NEVER `git push` without explicit user authorization.
6. **Stop & ask**: Present the next phase's scope and wait for explicit user approval before continuing.
