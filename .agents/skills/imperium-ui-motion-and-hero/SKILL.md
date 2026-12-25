---
name: imperium-ui-motion-and-hero
description: Use when building or editing IMPERIUM landing page hero sections, navigation bars, kinetic typography, kinetic dot backgrounds, ASCII artwork, scroll-driven GSAP/Motion choreography, or React Bits animations.
---

# IMPERIUM Hero, Navigation & Kinetic Motion

Core principle: expressive, fluid, 60fps monochrome engineering motion lives strictly on the landing page (`/`) — smooth, demand-driven, clutter-free, and grounded in real simulator facts. Run `modern-web-guidance` before implementing HTML/CSS/JS.

## Architectural Navigation Bar

- Edge-to-edge sticky `56px` instrument rail (`#050505`, `1px` bottom hairline `#242424`), zero floating glassmorphic pill nav.
- Three zones: monogram + `IMPERIUM` wordmark + status glyph | numbered mono anchors (`01..04`) with `IntersectionObserver` scroll-spy and `motion/react` `layoutId` underline | `Command` jump trigger + high-contrast inverted `Launch Simulator ->` CTA (`#F5F5F5` / `#050505`).
- Add a `1px` scroll-progress hairline along the bottom edge (`animation-timeline: scroll()` progressive enhancement or Motion `useScroll`).
- Every interactive nav link/logo MUST keep a visible `:focus-visible` white ring (never bare `outline-none`). Mobile menu uses accessible `<button aria-expanded aria-controls>` with `Escape` close.

## Kinetic Dots & Ambient Canvas

- Render kinetic dot lattices on a **single `<canvas>`** (never hundreds of DOM nodes) with `aria-hidden="true"`, `pointer-events: none`, and DPR capped at `Math.min(devicePixelRatio, 2)`.
- Align dot spacing (`24px`) to the technical grid; keep base dots subtle (`rgba(245,245,245,0.12–0.16)`), modulate radius/opacity softly near the pointer (spring-damped), and spawn **at most 4–6 restrained orthogonal packet traces** along grid lines.
- **Lifecycle discipline**: pause immediately via `IntersectionObserver` (offscreen) AND `visibilitychange` (`document.hidden`). Disable pointer trail/repulsion on `@media (pointer: coarse)` / touch pointers. On `prefers-reduced-motion: reduce`, draw one static frame with zero `requestAnimationFrame` loop.

## Kinetic Typography & React Bits (Landing Page Only)

| Primitive | Use & Constraint |
|---|---|
| `Text Pressure` | Hero `IMPERIUM` wordmark. Verify font axes: `Space Grotesk` supports `wght` (`300..700`) — NOT `wdth`; modulate weight + gentle `scaleY`, never fake `wdth`. |
| `Decrypted Text` | Eyebrows & grid indices (`01 // ...`). Single pass on viewport enter — never loop infinitely. |
| `Variable Proximity` | Manifesto sentence weight shift within pointer radius. Sleep rAF when idle. |
| `Scroll Velocity` | Max 1–2 low-contrast mono ticker bands responding to scroll inertia. |
| `Scroll Reveal` | Crisp opacity + small Y-translate (`<= 16px`, no bouncy springs). |
| `ASCII Text` + Globe | Original rotating ASCII globe/network sculpture in hero frame (`#262626`–`#F5F5F5` ramp). |
| `Pixel Trail` | Hero background only (`pointer-events: none`), monochrome low alpha (`0.08`), unmounted on touch & reduced motion. |

**Idle-sleep rule**: pointer-reactive `rAF` loops (`Text Pressure`, `Variable Proximity`, dot springs) MUST sleep when velocity/delta settles instead of spinning forever on idle pages.

## Hero, GSAP & Transition Discipline

- Size hero to `min-h-[calc(100svh-56px)]` (avoid mobile `100vh` jump). Pair **one** dominant focal wordmark + **one** primary CTA + honest replay-fixture preview card (explicitly labeled as replay fixture; zero fabricated throughput or `"0ms cold-start"` claims).
- Use `GSAP` (`ScrollTrigger` + `gsap.matchMedia("(prefers-reduced-motion: no-preference)")`) for pinned/scrubbed pipeline sections with `ctx.revert()` cleanup.
- Use `<MotionConfig reducedMotion="user">` globally. Stage controls must be real `<button>` elements — NEVER clickable `<article>`/`<div>`.

## Red Flags — STOP and Fix

- Spinning `requestAnimationFrame` loops when offscreen, hidden, idle, or under `prefers-reduced-motion`.
- Animating `wdth` on `Space Grotesk` (only `wght` exists).
- Removing `:focus-visible` outline on brand/nav links.
- Making non-interactive `<article>`/`<div>` clickable instead of `<button>`.
- Placing React Bits kinetic text effects inside `/workspace` tables, forms, or CLI.
