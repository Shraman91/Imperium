---
name: imperium-ui-tiling-and-components
description: Use when defining IMPERIUM typography scales, hairline grid/bento layouts, workspace docking panes, visual density limits, or customizing shadcn/ui and React Bits components.
---

# IMPERIUM Typography, Hairline Tiling & Component System

Core principle: build depth with stepped monochrome surfaces (`#050505` -> `#0A0A0A` -> `#111111` -> `#181818`) and collapsed `1px` seams — NEVER floating drop-shadow cards, frosted glassmorphism, or nested double borders. Run `modern-web-guidance` before implementing HTML/CSS/JS.

## Typography Contract (`next/font/google`)

- **Display**: `Space Grotesk` (`300..700`, tight tracking `-0.04em` hero, `-0.02em` headings).
- **UI/Body**: `Geist` (`400..600`, max prose measure `65ch`, `line-height: 1.55–1.60`). Never default to `Inter`.
- **Mono/Telemetry**: `IBM Plex Mono` or `JetBrains Mono` (`400..600`) with `font-variant-numeric: tabular-nums lining-nums` on every counter/IP/MAC/table cell and `font-variant-ligatures: none` in CLI/hex/packet views.
- **Fluid landing scale**: `clamp()` display/headings (`hero: clamp(3.25rem, 13vw, 12.5rem)`, `h2: clamp(1.75rem, 4vw, 3.25rem)`). **Locked workspace scale**: crisp `11px–14px` UI/mono (except `>= 16px` inputs on `< 768px` to prevent mobile zoom).

## Hairline Tiling (Zero Card Soup)

- **Landing Bento**: Use `display: grid; gap: 1px; background: #242424; border: 1px solid #242424;` with opaque cells (`background: #0A0A0A; border-radius: 0; padding: clamp(1.25rem, 2.5vw, 2.25rem);`). Collapse cleanly `12-col -> 4-col (md) -> 1-col (sm)`.
- **Avoid double borders**: Do NOT place `border` on every child card inside a `gap-px` parent — let the parent gap draw the single `1px` seam.
- **Workspace Docking Shell**: `grid-template-rows: 48px minmax(0, 1fr) 28px; height: 100dvh; overflow: hidden;`. Always set `min-w-0 min-h-0` on grid/flex pane wrappers and `scrollbar-gutter: stable` on scroll containers so tables/CLI never blow out pane widths.
- **Anti-clutter budgets**:
  - Workspace canvas occupies **>= 60%** of `1440×900` viewport with default docks open.
  - Device nodes: `168–196px` wide, **max 3 data lines** (hostname/role, primary IP/CIDR, status badge).
  - Packet table: **max 6 default columns** (full L2–L4 headers open in detail pane on select); cap/virtualize live rows (`<= 2,000` retained).
  - Landing: max **1 primary CTA** per fold; generous whitespace inside every bento tile.

## Customized `shadcn/ui` Rules

Override stock defaults globally (`--radius: 0px`, `shadow-none`, zero `backdrop-blur`):
- **Interactive control boundaries**: Inputs, selects, resting buttons, checkboxes, and slider tracks MUST use `#6B6B6B` borders (`>= 3:1` WCAG 1.4.11) — reserve `#242424`–`#333333` strictly for ornamental grid seams and structural dividers.
- `Resizable`: `1px` visible divider with invisible `8px` drag hit-target; white highlight while dragging.
- `Tabs`: flat horizontal rail with `2px` white bottom underline active indicator (no pill-box `bg-muted p-1`).
- `Table`: sticky `28px` uppercase mono header, `28px` rows, `tabular-nums`, left `2px` white active-row bar.
- `Command` (`Ctrl/Cmd+K`): flat `#0A0A0A` modal, `#6B6B6B` outer border, right-aligned mono keycaps.
- `Dialog` / `Sheet`: flat `bg-black/75` dim (no blur), `#0A0A0A` surface, `1px` border header/footer dividers.
- `Select` / `Slider` / `Tooltip` / `ContextMenu` / `DropdownMenu` / `ScrollArea`: `0–2px` radius, thin `6px` rectangular scrollbars, rectangular precision fader thumb on `Slider`.

## Component Placement Split

- **Landing (`/`)**: React Bits expressive primitives (`Text Pressure`, `ASCII Text`, `Decrypted Text`, `Scroll Velocity`, `Scroll Reveal`, `Variable Proximity`, `Pixel Trail`) + custom ASCII globe + real PixiJS replay fixture.
- **Workspace (`/workspace`)**: Customized `shadcn/ui` + React Flow + PixiJS packet layer ONLY. Zero kinetic text scrambles or cursor trails inside dense workspace UI.

## Red Flags — STOP and Fix

- Using `rounded-xl shadow-lg bg-slate-900` stock shadcn cards or `backdrop-blur` glassmorphism.
- Nesting bordered cards inside `gap-px` grids (double `2px` seams).
- Omitting `min-w-0 min-h-0` on resizable flex/grid panes causing overflow bugs.
- Mixing React Bits kinetic text effects into tables, inspectors, or virtual CLI.
