---
name: Tactile Precision Studio
colors:
  surface: '#101319'
  surface-dim: '#101319'
  surface-bright: '#363940'
  surface-container-lowest: '#0b0e14'
  surface-container-low: '#191c22'
  surface-container: '#1d2026'
  surface-container-high: '#272a30'
  surface-container-highest: '#32353b'
  on-surface: '#e1e2eb'
  on-surface-variant: '#dac2b2'
  inverse-surface: '#e1e2eb'
  inverse-on-surface: '#2d3037'
  outline: '#a28d7f'
  outline-variant: '#544338'
  surface-tint: '#ffb780'
  primary: '#ffb780'
  on-primary: '#4e2600'
  primary-container: '#e58a3c'
  on-primary-container: '#582b00'
  inverse-primary: '#924c00'
  secondary: '#c2c6d3'
  on-secondary: '#2b303b'
  secondary-container: '#424752'
  on-secondary-container: '#b0b5c2'
  tertiary: '#c3c6d3'
  on-tertiary: '#2c303b'
  tertiary-container: '#9da0ad'
  on-tertiary-container: '#333741'
  error: '#ffb4ab'
  on-error: '#690005'
  error-container: '#93000a'
  on-error-container: '#ffdad6'
  primary-fixed: '#ffdcc4'
  primary-fixed-dim: '#ffb780'
  on-primary-fixed: '#2f1400'
  on-primary-fixed-variant: '#6f3800'
  secondary-fixed: '#dee2f0'
  secondary-fixed-dim: '#c2c6d3'
  on-secondary-fixed: '#171c25'
  on-secondary-fixed-variant: '#424752'
  tertiary-fixed: '#dfe2f0'
  tertiary-fixed-dim: '#c3c6d3'
  on-tertiary-fixed: '#171b25'
  on-tertiary-fixed-variant: '#434752'
  background: '#101319'
  on-background: '#e1e2eb'
  surface-variant: '#32353b'
typography:
  headline-lg:
    fontFamily: Space Grotesk
    fontSize: 18px
    fontWeight: '600'
    lineHeight: 24px
  headline-md:
    fontFamily: Space Grotesk
    fontSize: 15px
    fontWeight: '600'
    lineHeight: 20px
  headline-sm:
    fontFamily: Space Grotesk
    fontSize: 13px
    fontWeight: '600'
    lineHeight: 18px
  body-md:
    fontFamily: Space Grotesk
    fontSize: 13px
    fontWeight: '400'
    lineHeight: 18px
  body-sm:
    fontFamily: Space Grotesk
    fontSize: 12px
    fontWeight: '400'
    lineHeight: 16px
  label-md:
    fontFamily: Space Grotesk
    fontSize: 12px
    fontWeight: '500'
    lineHeight: 16px
    letterSpacing: 0.02em
  label-sm:
    fontFamily: Space Grotesk
    fontSize: 11px
    fontWeight: '500'
    lineHeight: 14px
    letterSpacing: 0.04em
  code-md:
    fontFamily: JetBrains Mono
    fontSize: 12px
    fontWeight: '400'
    lineHeight: 16px
  code-sm:
    fontFamily: JetBrains Mono
    fontSize: 11px
    fontWeight: '400'
    lineHeight: 14px
  telemetry-numeric:
    fontFamily: JetBrains Mono
    fontSize: 12px
    fontWeight: '500'
    lineHeight: 16px
rounded:
  sm: 0.125rem
  DEFAULT: 0.25rem
  md: 0.375rem
  lg: 0.5rem
  xl: 0.75rem
  full: 9999px
spacing:
  gutter: 1px
  gutter-panel: 2px
  margin: 4px
  margin-dock: 0px
  space-xs: 2px
  space-sm: 4px
  space-md: 8px
  space-lg: 12px
  space-xl: 16px
---

## Brand & Style

This design system is engineered for desktop-native creative engineering, CAD, procedural modeling, and shader authoring environments built with pure Rust, egui, and wgpu. It rejects skeuomorphic kitsch, glassmorphism, decorative blur planes, and floating card trends. Instead, it embodies high-density, computational precision inspired by professional mechanical calibration instruments, broadcast telemetry decks, and tactile CNC interfaces.

The design language is strictly utilitarian, dense, and physically grounded. Every pixel maps to functional state feedback. Layouts prioritize spatial economy, immediate visual parsing under prolonged working sessions, high contrast (WCAG AA minimum throughout), and deterministic UI behavior.

## Colors

The palette is engineered with strict chromatic discipline. Neutral surfaces isolate visual noise, leaving chromatic bandwidth entirely available to active viewports, node trees, and critical tool states.

### Canvas & Structural Panels
- **Base Canvas Surround (`#111317`):** The master canvas, dock-well backings, and empty viewport voids. Low-sheen matte charcoal.
- **Panel Surface (`#181B21`):** Primary docked panes, inspectors, node editors, tool strips, and timeline tracks.
- **Surface Elevated / Hover (`#222630`):** Floating context palettes, button hover states, row selections in tables, and active pane headers.
- **Structural Border (`#272C36`):** Uniform 1px boundaries dividing all splitters, panels, toolbars, and frame groups.

### Functional Accent
- **Signal Amber (`#E58A3C`):** Reserved strictly for active functional state, keyboard focus rings, active gizmo manipulators, armed record/render states, and single primary execution triggers. It is never used for decorative backgrounds or unselected states.

### Semantic & Feedback Colors
- **Success / Validated (`#4EAA7A`):** Geometry compiled, telemetry lock, render complete.
- **Warning / Degraded (`#D99B32`):** Non-blocking topology warnings, resource pressure.
- **Critical / Syntax Error (`#D64A4A`):** Shader compilation failure, disconnected root node, out-of-bounds array.
- **Text Primary (`#ECEFF4`):** High-contrast UI labels, active parameter values, coordinate readouts.
- **Text Muted / Secondary (`#8E96A5`):** Unit specifiers (`px`, `rad`, `deg`), disabled states, static metadata labels.

## Typography

Typography is treated as a high-density calibration gauge. It pairs an angular, compact geometric grotesk for UI chrome and layout navigation with an uncompromising tabular monospace font for values, coordinates, parameters, and expressions.

### Usage Rules
- **UI Chrome & Labels:** Use `Space Grotesk` at sizes ranging between 11px and 13px. Headings are concise, capitalized with deliberate hierarchy, and never exceed 18px in desktop tooling.
- **Tabular Data & Telemetry:** All coordinate inputs (X, Y, Z, W), matrix transforms, memory consumption gauges, frame rates, and node parameter values must render in `JetBrains Mono` with `font-variant-numeric: tabular-nums` enabled. This guarantees zero horizontal jitter during continuous real-time scrubbing or playback.
- **Units & Affixes:** Render units (`mm`, `deg`, `ms`, `fps`) in `label-sm` using text muted (`#8E96A5`) with a fixed 4px inset from numeric inputs.

## Layout & Spacing

The layout model is a docked, tile-partitioning fixed grid optimized for widescreen workspace configurations. It eliminates wasted outer margins, running edge-to-edge with rigid splitters.

### Division & Panel Geometry
- **Splitters:** Dock panes are partitioned by a strict 1px or 2px gutter using `#272C36`. Drag hitboxes extend 3px on either side without altering visual gap width.
- **Micro-Scale Spacing Unit:** Everything scales on a 4px baseline (`space-xs: 2px` used strictly for dense button insets, icon padding, and scrubber ticks; `space-sm: 4px` for input field internal gaps; `space-md: 8px` for row spacing in inspectors).
- **Reflow & Docking Behavior:** Floating palettes snap magnetically to 4px boundaries. Docked panes collapse into 24px icon rails when collapsed.
- **Density Tier:** High density by default. Element heights are standardized: `22px` for micro tool buttons, `24px` for property inputs and scrubbers, and `28px` for panel title headers.

## Elevation & Depth

Visual hierarchy is constructed purely through flat structural layering and crisp 1px borders. Drop shadows, ambient blurs, and soft radial glows are prohibited.

### Tonal Hierarchy
1. **Level 0 (Recessed Base - `#111317`):** The raw viewport backing, empty dock bays, and sunken viewport surrounds.
2. **Level 1 (Default Panel - `#181B21`):** Primary docked inspectors, node graph backgrounds, file trees, and terminal outputs. Framed by a solid 1px border of `#272C36`.
3. **Level 2 (Interactive & Sunken Fields - `#111317` or `#222630`):** 
   - Value input fields sit sunken into panels using `#111317` with a 1px `#272C36` perimeter.
   - Non-active buttons and selectable list rows sit flush, switching to `#222630` on hover.
4. **Level 3 (Overlay Panes & Context Menus - `#181B21`):** Context menus, command palettes, and floating color pickers use a 1px solid border of `#3E4656` and an optional hard, non-blurred 2px offset edge shadow (`rgba(0,0,0,0.6)` offset `0px 2px 0px 0px`) to delineate floating spatial dominance.

## Shapes

The design system enforces micro-radii to maintain an engineered, mechanical contour.

### Radius Tokens
- **Core Elements (2px):** Used across text inputs, numeric scrubbers, segmented buttons, dropdown selectors, checkboxes, and status tags.
- **Panels & Overlays (4px):** Used for modal dialogs, detached floating tool palettes, and context menus.
- **Zero Radius (0px):** Docked pane boundaries, viewport frames, breadcrumb bars, and continuous dock tabs. Circular or pill radii (`> 4px`) are prohibited.

## Components

### Buttons & Trigger Controls
- **Default Action:** Background `#222630`, border 1px `#272C36`, text `#ECEFF4`. Height: 24px. Hover: background `#2A303D`, border `#3E4656`. Active click: background `#181B21`.
- **Primary / Commit:** Background `#E58A3C`, border 1px `#E58A3C`, text `#111317` (bold `Space Grotesk`). Hover: `#F09A52`. Active: `#CB7628`.
- **Segmented / Tool Button Pairs:** Contiguous horizontal clusters joined with shared 1px borders. Selected segment takes `#222630` with an active 2px bottom border or side pip of `#E58A3C`.

### Numeric Drag Scrubbers & Input Fields
- **Container:** Sunken `#111317`, border 1px `#272C36`, height 24px, border radius 2px.
- **Label / Axis Pip:** 16px wide indicator prefix (e.g., `X` in `#D64A4A`, `Y` in `#4EAA7A`, `Z` in `#3D82D6`).
- **Value Readout:** Tabular monospace (`JetBrains Mono`), right-aligned or centered, color `#ECEFF4`.
- **Active Drag State:** Cursor changes to horizontal resize; horizontal fill bar sweeps across field in `#E58A3C` at 15% opacity with right-edge boundary line of 1px solid `#E58A3C`.
- **Direct Focus / Typing State:** 1px solid `#E58A3C` focus ring around the input bounding box. No outer glow.

### Checkboxes & Radio Pips
- **Checkbox:** 14px x 14px square. Background `#111317`, border 1px `#272C36`, radius 2px. Checked state: background `#E58A3C`, check glyph `#111317` (solid geometric checkmark, stroke 2px).
- **Radio Button:** 14px x 14px square (maintains geometric aesthetic). Checked state: inner solid 6px square of `#E58A3C`.

### Chips & Parameter Tokens
- **Geometry:** Height 18px, padding 2px 6px, radius 2px. Background `#222630`, border 1px `#272C36`.
- **Content:** Monospace text in 11px. Dismissible 'x' icon responds on hover with `#D64A4A`.

### Lists, Trees, & Data Grids
- **Row Height:** 20px (ultra-dense tree views) to 24px (standard asset inspectors).
- **Hover Row:** Background `#222630`.
- **Selected Row:** Background `#222630`, left accent strip of 2px solid `#E58A3C`. Text switches to full `#ECEFF4`.
- **Tree Branch Lines:** 1px dashed or solid `#272C36` guides showing nesting levels clearly.

### Dock Headers & Tab Bars
- **Tab Height:** 24px. Inactive tab: background `#111317`, text `#8E96A5`, border-right 1px `#272C36`.
- **Active Tab:** Background `#181B21`, text `#ECEFF4`, top edge accent line 2px solid `#E58A3C`.

### Native WGPU Viewport Integration Overlay
- **HUD Overlays:** Canvas HUD telemetry displays (FPS, VRAM, Primitive count) render directly over the wgpu framebuffer using `#111317` with 85% opacity, 1px `#272C36` border, and `JetBrains Mono` 11px text.