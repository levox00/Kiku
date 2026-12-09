# UI – Design and Motion

**Goal:** A professional black-and-white control surface in Rune: dense, readable, calm motion, no cosmic or neon effects.

**Index:** [PLAN.md](../PLAN.md) · related: [BRIDGE.md](BRIDGE.md) (`data to show`), [MODELS.md](MODELS.md) (`model cards`), [PIPELINES.md](PIPELINES.md) (`architecture switch`), [ROADMAP.md](ROADMAP.md).

## Layout

```
┌───────────────────────────────────────────────────────────────────┐
│ ● HARU CONTROL    VRAM    GPU    MODEL    CALL    [Refresh]       │
├──────────────────┬────────────────────────────────────────────────┤
│ HARU             │                                                │
│ CONTROL SURFACE  │ content area (one page at a time, own scroll)  │
│                  │                                                │
│ SYSTEM           │                                                │
│  Overview        │                                                │
│  Call            │                                                │
│ MIND             │                                                │
│  Models          │                                                │
│  Brain           │                                                │
│  Personality     │                                                │
│ APP              │                                                │
│  Settings        │                                                │
│  Logs            │                                                │
│ ────────────     │                                                │
│ VRAM 8.3/12.2 GB │                                                │
│ Haru-4B Q6_K     │                                                │
│ idle · last event│                                                │
└──────────────────┴────────────────────────────────────────────────┘
```

- Status strip (58 px) never scrolls away: VRAM, GPU load and loaded model (GPU and MODEL are hidden in compact mode), call state, Refresh.
- Sidebar: brand, seven destinations in three captioned groups (SYSTEM: Overview, Call; MIND: Models, Brain, Personality; APP: Settings, Logs), then a pinned status block (VRAM, model, call state, last brain event) at the bottom.
- Each destination is a row with a 16 px monochrome SVG stroke icon left of its label; no index numbers. The active row gets a raised fill and a thin white marker that breathes.
- The Brain page is a workspace, not a scrolling dashboard: compact toolbar, the graph canvas as the main area, a collapsible inspector (own scroll, opens on selection, resizable), and a narrow activity bar with a drawer. The graph canvas keeps 89% of the workspace area by default and 65% of its width with the inspector docked; the activity drawer floats over the bottom of the canvas without resizing it.
- The nav list and the content are separate scroll viewports: the nav scrolls without pushing the status block out of the window, and the page scrolls on its own.
- Compact below 860 px: the sidebar narrows from 208 to 172 px and the status strip drops the GPU and MODEL chips.
- Minimum window 420×400 (Rune's default). Verified headlessly at 420×400, 500×400, 700×520, 1100×720 and 1400×900 (`control/tree-*.json`, `control/snap-*.png`).

## Monochrome tokens

| Token | Value | Use |
|---|---|---|
| canvas | `#0B0B0C` | window background |
| surface | `#131316` | cards |
| line | `#2A2A2E` | borders, dividers |
| text | `#F2F2F3` | primary |
| muted | `#8B8B92` | secondary |
| accent | `#FFFFFF` | active state, one per screen |

Most surfaces are painted with gradients (`gradient`, `radial_gradient`, `linear_gradient`) over a WGSL backdrop shader; small controls use flat fills with hairline borders.

## Motion

- [x] Toggle knob springs with `motion::SNAPPY`; the track cross-fades.
- [x] Nav row fills cross-fade on hover/press with `motion::SNAPPY`; the active marker breathes.
- [ ] Dropdowns fade + rise 4 px with a stagger of 12 ms per row.
- [x] Button hover/press fills cross-fade with a spring (`motion::SNAPPY`).
- [x] Background: a WGSL shader draws slow, continuous topographic contours on the GPU. The pointer gently displaces the field with a short silver filament; its influence fades smoothly at the edges. Idle animations can be disabled, and system reduced motion stops the drift and pointer motion.
- [x] Brain activity rows fade + rise in (Transition offset+opacity, EASE_OUT enter / EASE_IN exit) with stable keys per sequence number.
- [x] Model rows cross-fade when the roster refreshes.
- [x] Reduced motion: Rune reduces every spring and presence track to a cut or short cross-fade when the system asks for it.

## Pages

- [x] Overview: VRAM meter, model card, call card, model list.
- [x] Call: join the configured Discord user, server/channel picker with member counts, leave.
- [x] Models: live roster from the bridge with per-model switch.
- [x] Brain: full-height live knowledge-graph workspace - force-directed canvas, inspector, activity drawer ([BRAIN_GRAPH.md](BRAIN_GRAPH.md)); the old dashboard and its event log are gone.
- [ ] Personality: character/voice profiles (placeholder page).
- [x] Settings: bridge endpoint and token, target user, voice, runtime settings, idle power, animations.
- [ ] Overview: VRAM/GPU graph of the last 60 s.
