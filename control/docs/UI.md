# UI – Design and Motion

**Goal:** A professional black-and-white control surface in Rune: dense, readable, calm motion, no cosmic or neon effects.

**Index:** [PLAN.md](../PLAN.md) · related: [BRIDGE.md](BRIDGE.md) (`data to show`), [MODELS.md](MODELS.md) (`model cards`), [PIPELINES.md](PIPELINES.md) (`architecture switch`), [ROADMAP.md](ROADMAP.md).

## Layout

- The fixed top strip shows GPU usage, estimated voice-stack fit, call status and the global unload control.
- The sidebar groups Overview, Call, Voices and Test Center under System; Models, Brain and Personality under Mind; Settings and Logs under App. Its pinned model-status shortcut opens **Test Center → Loaded models**.
- Overview contains the current system, voice and model summaries. Models contains the model library and an expandable recommendation summary. Active model downloads appear in their model card and in a compact global strip across tabs; completed downloads briefly remain visible and failures stay until dismissed. Test Center switches between the voice speed test and loaded-model management, so each view stays focused.
- Voices contains reference-recording and voice-description presets for compatible TTS models. Actions use compact intrinsic-width buttons; model selection remains separate from the test WAV.
- Brain remains a graph workspace with point-based navigation. Person names and the AI's name with an “AI” marker are visible in the overview; root names are hidden while browsing inside a person or the AI. Detail labels remain available there. Its content is separate from the other scrolling pages.
- The nav list and the content use separate scroll areas. The sidebar narrows below 860 px, and the status strip keeps the stack estimate visible at the minimum window width.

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
- [x] Model rows cross-fade when the roster refreshes. Download bars spring to the measured whole-model progress; an indeterminate sweep is used when the total size is unknown. The status identifies file verification and lost connections. System reduced motion and the animation setting are respected.
- [x] Reduced motion: Rune reduces every spring and presence track to a cut or short cross-fade when the system asks for it.

## Pages

- [x] Overview: VRAM meter, model card, call card, model list.
- [x] Call: join the configured Discord user, server/channel picker with member counts, leave.
- [x] Models: live roster from the bridge with per-model switch.
- [x] Brain: full-height live knowledge-graph workspace - force-directed canvas, inspector, activity drawer ([BRAIN_GRAPH.md](BRAIN_GRAPH.md)); the old dashboard and its event log are gone.
- [ ] Personality: character/voice profiles (placeholder page).
- [x] Settings: bridge endpoint and token, target user, voice, runtime settings, idle power, animations.
- [ ] Overview: VRAM/GPU graph of the last 60 s.
