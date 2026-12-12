# Roadmap

**Goal:** Ship the control interface in vertical slices that are always runnable.

**Index:** [PLAN.md](../PLAN.md) · [BRIDGE.md](BRIDGE.md) · [UI.md](UI.md) · [MODELS.md](MODELS.md) · [PIPELINES.md](PIPELINES.md)

## M0 – Scaffold

- [x] Plan documents ([PLAN.md](../PLAN.md), this file and the five linked documents).
- [x] Cargo project `haru-control` with a pinned Rune revision.
- [x] First window: monochrome shell, sidebar, status strip ([UI.md](UI.md)).
- [x] Headless snapshot check (`--snap`): `control/snap-overview.png`, 127 layout nodes, 512 GPU instances.

## M1 – Read-only bridge

- [x] Bridge server in the bot ([BRIDGE.md](BRIDGE.md)) with token auth.
- [x] UI shows real VRAM, model and call state (startup pull + Refresh).
- [x] Log tail page (Logs tab, Reload log).
- [x] Automatic polling instead of manual Refresh.

## M2 – Model control

- [x] Roster from the bridge ([MODELS.md](MODELS.md)).
- [x] Activate a model from the UI (live swap during a call).
- [ ] Parakeet TDT and Kokoro entries (needs their backends in the bot first).

## M3 – Call control

- [x] Join/leave from the UI ([PIPELINES.md](PIPELINES.md)).
- [ ] Pipeline switch (cascade vs semi-full-duplex).

## M4 – Brain pages

- [ ] Memory stats, people, core, categories.
- [ ] Personality layers, mood, bond.
- [ ] Same permissions as Discord.

## M5 – Cascade pipeline

- [ ] Parakeet ASR per speaker.
- [ ] Text brain with memory brief.
- [ ] Kokoro TTS out.

## M6 – Speaker-attributed memory

- [x] Discord delivers one Opus stream per participant (bot side).
- [ ] Transcript lines labelled with the speaker reach the brain.

## LB – Live Brain Engine

Full brief and checkboxes: [LIVE_BRAIN.md](LIVE_BRAIN.md).

- **LB0 – Event foundation:** [x] transactional outbox in the store, [x] monotonic seq, [ ] dispatcher, [x] SSE on the [bridge](BRIDGE.md) (`/api/brain/events/stream`; pull endpoint `/api/brain/events` also exists), [ ] Rust consumer + reducer.
- **LB1 – Live views:** [ ] graph, [ ] person inspector, [ ] people, [ ] memory browser, [ ] timeline, [ ] activity stream, [ ] counters – all from one reducer state.
- **LB2 – Graph animation:** [ ] node reveal, [ ] edge reveal, [ ] update/delete/merge, [ ] stable layout, camera, selection and pinned nodes.
- **LB3 – Intelligence surfaces:** [ ] retrieval highlight, [ ] activity filters and click-through, [ ] toolbar and true live status, [ ] character evolution view.
- **LB4 – Performance and resilience:** [ ] batching/backpressure, [ ] frame budgeting and idle suspension, [ ] reconnect with replay and full resync.
- **LB5 – Proof:** [ ] tests A–H, [ ] three verification passes, [ ] definition of done, [ ] measured update latency (target < 100 ms).

## M7 – Motion polish

- [x] Reduced-motion support (Rune handles the system preference).
- [x] Hover/press feedback and presence transitions on the main controls ([UI.md](UI.md)).
- [ ] Dropdown stagger and the animated graph/edge reveals (part of [LIVE_BRAIN.md](LIVE_BRAIN.md)).

## Kiku Waifu – optional local viewer

See [Kiku Waifu setup and controls](KIKU_WAIFU.md).

- [x] Embed the local viewer in Companion, Overview and Call with an optional window.
- [x] Drive the model from Kiku's outgoing voice level and Cascade gestures.
- [x] Keep camera controls separate and verify the service with local test exports.
- [x] Keep the optional call preview inside Kiku Waifu with a tinted background, two framings and a shortcut back to the avatar controls.
- [ ] Check the full camera and speech path in a live Discord call.
