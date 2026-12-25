---
name: imperium-visual-craft
description: Use when designing, styling, or building IMPERIUM Next.js pages, landing page animations, ASCII artwork, React Flow workspace UI, PixiJS packet layers, shadcn/ui component theming, or accessibility/motion behavior.
---

# IMPERIUM Visual & Interaction System

Core principle: IMPERIUM is a precision monochrome engineering instrument — black and charcoal surfaces, crisp white typography, thin borders, technical grids, original ASCII artwork, and restrained workspace motion. Never default to generic neon-cyan glassmorphism or stock shadcn cards.

## Design Contract

| Element | Specification |
|---|---|
| Surfaces | Deep black (`#050505`–`#0A0A0A`) and layered charcoal (`#111111`–`#181818`); ornamental hairlines (`#242424`–`#333333`) and interactive control borders (`>= #6B6B6B` for WCAG 1.4.11). |
| Typography | `Space Grotesk` (display/wordmark, `wght` axis only), `Geist` (UI/body), `IBM Plex Mono` or `JetBrains Mono` (telemetry, CLI, labels, `tabular-nums`, muted readable text `>= #8E8E8E`). |
| Ornament | Technical hairline grid, thin dividers, minimal clutter, original ASCII globe/network sculpture on landing page. |
| Color restraint | Monochrome chrome; reserve color strictly for protocol distinction in PixiJS and semantic link/device status — never gratuitous cyan/indigo glows or frosted glass cards. |
| Non-color states | Every state (`UP`, `DOWN`, `CONGESTED`, `DROPPED`, `DEGRADED`) MUST combine color + distinct icon/glyph + stroke pattern (solid/dashed/double) + mono text label. |

## Landing Page vs Workspace Discipline

- **Landing page**: Massive kinetic `IMPERIUM` wordmark, animated ASCII globe/generative network sculpture, packet-routing visual driven by real simulator event data or clearly labeled replay fixture, scroll-triggered typography, interactive cursor effects, clear `Launch Simulator` CTA. Explore React Bits: `ASCII Text`, `Text Pressure`, `Decrypted Text`, `Scroll Velocity`, `Scroll Reveal`, `Variable Proximity`, `Pixel Trail`, paired with `GSAP` (`ScrollTrigger`) and `motion/react`.
- **Workspace**: Prioritize legibility, spatial density, and predictability over theatrical animation. Wrap workspace Chrome in customized `shadcn/ui` (`Command`, `Dialog`, `Sheet`, `Tabs`, `Tooltip`, `ContextMenu`, `Resizable`, `DropdownMenu`, `ScrollArea`, `Table`, `Select`, `Slider`) stripped of generic card shadows/borders. Keep Undo/Redo visibly scoped to **Editor mode** and clearly separate from **Runtime simulation controls**.
- **Packet layer**: Render live/replayed packet motion, trails, drops, and retransmissions in **PixiJS** synchronized to React Flow's viewport transform — NEVER SVG/DOM nodes per packet.
- **No fabricated claims**: Never display invented copy like `"0ms cold-start browser engine"` or unverified throughput claims in UI badges or hero metrics.

## Accessibility & Motion

- Full keyboard operability (`focus-visible` high-contrast white rings, shortcuts ignoring focused inputs, Escape to cancel/close).
- Respect `prefers-reduced-motion: reduce` globally (disable scroll scrubs, ambient ASCII spin, and sliding packet trails; substitute crisp state transitions/hop highlights).
- Provide `aria-live="polite"` announcements for fault injections, packet-drop bursts, and scenario outcomes.
- Ensure responsive workspace fallbacks (collapsible sheets/drawers on narrower viewports).

## Focused UI Sub-Skills

Load these alongside this hub when building frontend features:
- `imperium-ui-motion-and-hero` — Hero sections, sticky navigation, kinetic texts, kinetic dot canvases, ASCII globe, React Bits, `GSAP`, and `motion/react`.
- `imperium-ui-tiling-and-components` — Typography scales, `gap-px` hairline tiling, anti-clutter density budgets, and stripped `shadcn/ui` customization.
- `imperium-ui-accessibility` — WCAG 2.2 AA monochrome contrast, kinetic-text SR wrapping, keyboard/drag-free canvas, coalesced `aria-live`, reduced motion, and touch UX.

## Red Flags — STOP and Fix

- Defaulting to `#38BDF8`/`#818CF8` neon-glow SaaS aesthetics or `Inter` font.
- Wrapping the app in generic `bg-slate-900 rounded-xl shadow-lg` shadcn cards.
- Using React Bits kinetic text effects inside dense inspector tables or CLI consoles.
- Drawing live packet traffic as animated SVG circles inside React Flow edges.
