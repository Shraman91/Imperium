---
name: imperium-ui-accessibility
description: Use when auditing or implementing IMPERIUM dark-mode contrast, focus rings, keyboard shortcuts, drag-free canvas interactions, ARIA landmarks, live announcements, screen-reader kinetic text, reduced-motion parity, or responsive touch UX.
---

# IMPERIUM Accessibility & Inclusive Interaction

Core principle: a precision engineering instrument must remain fully operable, legible, and calm with keyboard only, screen readers, Windows High Contrast, touch screens, and reduced motion. Run `modern-web-guidance` before implementing HTML/CSS/JS.

## Monochrome Contrast Floors (WCAG 2.2 AA)

Evaluate contrast against the lightest workspace surface (`#181818`):
- **Primary text**: `#F5F5F5` (`~16.3:1`).
- **Secondary text**: `#D4D4D4` (`~12.0:1`).
- **Readable muted text (units, timestamps, placeholders, eyebrows, inactive nav)**: **minimum `#8E8E8E`** (`~5.4:1`). NEVER use `#666666`, `#737373`, or `#7A7A7A` for readable text — reserve `#666666` strictly for `disabled` controls or `aria-hidden` ornament.
- **Border split (SC 1.4.11)**:
  - `#242424`–`#333333`: ornamental hairlines & structural pane dividers ONLY.
  - **`>= #6B6B6B`** (`~3.3:1`): interactive control borders (inputs, buttons, selects, switches, port handles, active sliders).
- **High Contrast**: add `@media (forced-colors: active)` keeping `CanvasText` borders and `Highlight` `:focus-visible` outlines.
- **Non-color multi-channel states**: pair every status (`UP`, `DOWN`, `CONGESTED`, `DROPPED`, `DEGRADED`) across **4 channels**: color + distinct glyph/icon + SVG edge stroke pattern (solid/dashed/double/dotted) + mono text label.

## Kinetic Text, Canvas & `aria-live` Budget

- **Split/scrambled text** (`Text Pressure`, `Decrypted Text`, `Variable Proximity`): place real readable text in `<span className="sr-only">...</span>` (or semantic `aria-label` on `<h1>`), and wrap split/scrambled character spans in `aria-hidden="true"` so screen readers never spell letters or read gibberish.
- **Canvas dots, ASCII globe, `Pixel Trail`, PixiJS overlay**: always `aria-hidden="true" tabindex="-1" pointer-events: none`.
- **Throttled `aria-live="polite"`**: NEVER stream raw packets or `SimTime` ticks into `aria-live`. Coalesce/rate-limit announcements (max ~1 per 2,000 ms) for play/pause/step, topology commits, drop bursts, fault injections, scenario passes, and finished CLI summaries. Reserve `role="alert"` (`assertive`) strictly for fatal disconnects/errors.
- **Tables**: semantic `<table>`, `<th scope="col">`, `aria-sort`, keyboard-scrollable wrapper (`tabindex="0"` + `role="region"`), and an auto-scroll freeze toggle on live logs so focus is never yanked.

## Keyboard, Focus & Drag-Free Canvas

- High-contrast `:focus-visible` ring (`2px solid #FFFFFF`, `2px` offset `#050505` halo); never remove outlines without replacement.
- Skip links on landing (`Skip to main`) and workspace (`canvas`, `inspector`, `terminal`).
- **Input guard**: single-key shortcuts (`Space`, `.`, `V`, `L`, `Delete`, `?`) MUST ignore `input, textarea, select, [contenteditable], [data-terminal-input]`, and open modals. Always keep `Escape` layered dismissal (Menu -> Sheet -> Dialog -> Connect mode) with focus restore.
- **Drag-free link creation**: provide explicit keyboard + tap-to-connect picker (`L` or node menu `"Connect interface..."` -> choose source iface -> target device/iface). Never require mouse dragging alone.
- **No hover-only actions**: expose delete/inspect/disconnect in selected-element action bar or visible menu button.

## Reduced Motion & Touch Targets

- Honor BOTH `@media (prefers-reduced-motion: reduce)` AND an optional in-app toggle: static dot grid & ASCII globe (0 rAF loops), instant readable `Decrypted Text`, GSAP `ScrollTrigger` disabled via `matchMedia`, PixiJS **Discrete Hop Mode** (no sliding trails/bursts), `duration: 0` React Flow camera jumps.
- Under `@media (pointer: coarse)`: **>= `44×44px`** hit targets (including wrapped transparent pads around `10px` port dots), disable `Pixel Trail`/hover effects, and keep mobile (`< 768px`) form/CLI `<input>` font-size `>= 16px` to prevent iOS auto-zoom. Add `safe-area-inset-*` padding and `overscroll-behavior: contain` on workspace sheets/canvas.

## Red Flags — STOP and Fix

- Using `#666666` or `#737373` for readable labels, timestamps, or inactive nav links.
- Using `#242424` as the sole border on an `<input>` or resting `<button>`.
- Letting screen readers read per-character `Text Pressure` spans or streaming raw packets into `aria-live`.
- Requiring drag-only gestures to wire links or hiding actions behind `:hover`.
