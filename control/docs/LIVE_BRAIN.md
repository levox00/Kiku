# Live Brain Engine – Real-Time Memory Visualization

**Goal:** The Brain view must never be a static picture of stored data. Every persisted change of the AI's memory appears on screen immediately, in every dependent view, without a refresh, reopen or restart.

**Index:** [PLAN.md](../PLAN.md) · related: [BRIDGE.md](BRIDGE.md) (`event transport`), [UI.md](UI.md) (`visual language`), [MODELS.md](MODELS.md) (`which model produced the event`), [PIPELINES.md](PIPELINES.md) (`where conversations come from`), [ROADMAP.md](ROADMAP.md) (`phases LB0–LB5`).

**Hard requirement:** live behaviour is the product, not a cosmetic extra. No simulated feed may stand in for the real integration.

## 1. Existing building blocks (survey first)

- [x] SQLite brain in `src/store.js` (reconciliation, supersession, links, retrieval, decay).
- [x] Node host owns the database (`setup/studio-host.mjs`); the Rune app is a client.
- [x] Local control bridge (`setup/control-bridge.mjs`) with token auth – the transport to extend.
- [x] Discord per-user Opus streams (speaker attribution is available at the source).
- [x] Transactional outbox in the store (`brain_event`, same transaction as the write, seq via AUTOINCREMENT).
- [ ] No event bus in the Node host yet (only `EventEmitter` for Discord/voice events).
- [x] SSE event stream on the bridge (`GET /api/brain/events/stream`, [BRIDGE.md](BRIDGE.md)); the Rune UI consumer/reducer is still in progress.

## 2. Architecture decision

```
Discord / voice / Studio action
        │
        ▼
Store mutation (SQLite, one transaction)
        │  same transaction
        ▼
brain_events outbox row  ──►  dispatcher (Node)
                                  │
                                  ├─► SSE / WebSocket on the control bridge
                                  │        │
                                  │        ▼
                                  │   Rune UI (Rust): event queue → reducer → state
                                  │        ├─ Knowledge Graph
                                  │        ├─ Person Inspector
                                  │        ├─ People View / Memory Browser
                                  │        ├─ Timeline / Live Activity
                                  │        └─ Counters
                                  └─► in-process subscribers (memory briefing, tests)
```

- The database is owned by Node, so the durable log lives in SQLite and the Rust side consumes a versioned stream – the Rust channel/broadcast requirements apply on the UI side (`std::sync::mpsc` → Rune task queue → reducer).
- Events are written in the **same transaction** as the mutation (transactional outbox), then dispatched; rolled-back writes can never emit.
- Every event carries a monotonic `seq`; the UI keeps `last_seq` and asks for `since=last_seq` after reconnects. Full resync when the log no longer reaches back far enough.

## 3. Event contract

```json
{ "seq": 42, "id": "evt_...", "type": "MemoryCreated", "at": 1796671209366,
  "entity": "person:alex", "memory": "mem_...", "character": "haru",
  "person": "Alex", "source": "discord:voice", "changed": ["content", "category"],
  "refs": ["mem_...", "topic:rust"] }
```

- [ ] Event types: `EntityCreated`, `EntityUpdated`, `EntityDeleted`, `MemoryCreated`, `MemoryUpdated`, `MemoryDeleted`, `MemoryArchived`, `MemoryRetrieved`, `RelationshipCreated`, `RelationshipUpdated`, `RelationshipDeleted`, `CharacterUpdated`, `ConversationSummarized`, `ConflictDetected`, `MemoryConsolidated`.
- [ ] Metadata: id, seq, timestamp, type, entity, memory, character, person, authorized source, changed properties, references.
- [x] Retention: bounded log – `src/store.js` prunes every 512th event and keeps the newest ~5000, the reconnect window.
- [ ] Multiple writers (bot process, any future sidecar) all go through the same outbox.

## 4. Views that must stay consistent

- [ ] Knowledge Graph
- [ ] Person Inspector
- [ ] People View
- [ ] Memory Browser
- [ ] Timeline
- [ ] Live Activity
- [ ] Memory Counter
- [ ] Related relationships
- All views read the same reducer state – no per-view fetching.

## 5. Graph behaviour

- [ ] New memory: find its person/character/topic, reserve free space, reveal the node (200–350 ms), draw the real edge (250–450 ms), nudge neighbours, highlight for 1–2 s, update counters, add an activity entry.
- [ ] New relationship: edge reveal along its real curve with progress/opacity/thickness parameters.
- [ ] Update: subtle highlight, smooth text swap, metadata refresh, history entry.
- [ ] Delete: fade out, remove edges, local layout adjustment, all dependent views update.
- [ ] Merge: visual merge preserving sources.
- [ ] No abrupt appearance, no full re-layout, no camera auto-zoom.
- [ ] Stable node ids, preserved selection, inspector state, camera and pinned nodes.
- [ ] Batch/group animations when many events arrive at once.

## 6. Retrieval visualization

- [ ] Highlight the memories actually selected by retrieval, briefly.
- [ ] Show mechanism, found count, chosen results, duration, relevance, people and topics when the system provides them.
- [ ] Only observable operations – never private chain-of-thought.

## 7. Live Activity stream

- [ ] Entries only from real events (`20:14:32 — New memory stored`).
- [ ] Click an entry → select node, open inspector, optional camera focus, show authorized sources.
- [ ] Filters: New Memories, New People, Character Changes, Relationships, Retrieval, Conversations, Errors, Database Operations.
- [ ] Virtualized list, bounded in-memory history.

## 8. Toolbar and status

- [ ] Live Mode, Pause Visualization, Follow New Memories, Follow Selected Person, Auto Focus, Highlight New Nodes, Animate New Relationships, Show Retrieval Activity, Show Character Updates, Animation Speed, Animation Intensity, Reduced Motion.
- [ ] Pause stops only the visualization; resume applies the current state.
- [ ] Auto Focus never moves the camera by default.
- [ ] Status: Live, Synchronizing, Paused, Reconnecting, Offline, Error – never show Live when sync is broken.
- [ ] Show last successful update, last seq, pending updates, failed syncs, measured latency.
- [ ] Reconnect: detect, show, retry, replay missing events, dedupe, check revision, full resync if needed.

## 9. Rendering and shaders

- [ ] Reusable WGSL functions: node reveal, edge reveal, temporal highlight, selection outline, directional specular, distance-based pointer interaction, smooth opacity, SDF geometry, analytic AA, activity visualization.
- [ ] Integrate into the monochrome design of [UI.md](UI.md): material contrast, precise contours, subtle lighting.
- [ ] Forbidden: galaxy, rainbow, colour slop, permanent particles, excessive glow, invented data streams.

## 10. Performance

- [ ] Event batching, backpressure, incremental GPU buffer updates, instancing, viewport culling, spatial indexing, LOD, animation culling, frame budgeting, adaptive FPS, idle suspension.
- [ ] Data state wins over animation: coalesce or skip animations under load, never drop events.
- [ ] No graph work when the view is hidden; idle when nothing changes.

## 11. Tests (synthetic and reproducible)

- [ ] **A** single new memory through the real memory API → node, edge, profile, counter and activity update without refresh.
- [ ] **B** new person through the normal path → one entity, no duplicates, profile opens.
- [ ] **C** open profile while adding memories → live updates, selection kept, no scroll jump.
- [ ] **D** 10 / 100 / 1 000 / 10 000 changes → no lost or duplicated events, UI stays responsive, consistent state.
- [ ] **E** disconnects, failed transactions, duplicates, out-of-order, missing events, concurrent writes, restarts → final UI equals persisted state.
- [ ] **F** 30/60/120/144/165/240 Hz, variable frame times, sudden drops, interrupted animations → time-based and interruptible.
- [ ] **G** end-to-end: Discord test message → AI processing → memory extraction → DB transaction → brain event → graph → animation → profile → timeline.
- [ ] **H** delete a synthetic person/memory → gone from graph, inspector, browser, search index, embedding index, retrieval, derived relations, caches.

## 12. Triple verification

- [ ] Pass 1 – functionality, compilation, data integration, correct events.
- [ ] Pass 2 – races, lost/duplicate events, revisions, reconnects, resource release, privacy.
- [ ] Pass 3 – visual quality, animation, shaders, frame times, CPU/RAM/GPU/VRAM with live inference running.
- [ ] Reproducible test protocols saved under `control/docs/protocols/`.

## 13. Definition of Done

Taken verbatim from the brief; each line is a checkbox in [ROADMAP.md](ROADMAP.md) under LB5:

- [ ] Real memory changes are detected automatically.
- [ ] Every relevant view updates without refresh.
- [ ] New memories appear animated in the graph.
- [ ] New relationships are drawn animated.
- [ ] Open user profiles update live.
- [ ] Actual retrieval use is visualized.
- [ ] No event is silently lost.
- [ ] Duplicate events never create duplicate nodes.
- [ ] Failed writes are handled correctly.
- [ ] The graph stays stable during changes.
- [ ] The camera never jumps uncontrolled.
- [ ] Animations are professional and smooth.
- [ ] No unnecessary decorative effects.
- [ ] GPU resources are used efficiently.
- [ ] Local inference and voice communication are not needlessly impacted.
- [ ] All end-to-end tests passed.
- [ ] Visible update within 100 ms of a successful save (measure and document the real latency).

## Suggestions from conversation

After a successful extraction, Studio checks complete first-person statements and explicit expressions in the new transcripts. “Mira and I are a couple” can yield a review item for the speaker with the literal partner name. An introduction in a group supplies a temporary label. Neither operation grants access to another person's memories or maps the name to an account.

A later correction or denial from that speaker can suppress the older proposal in the same batch. A separate “just kidding” must immediately follow a recognized statement from the same speaker within eight seconds and have reliable timestamps. These rules cannot revise earlier approved memories. Each new suggestion retains its own original evidence. Check **Review suggestion** before approving it for later recall.

## Reply recovery and partner questions

After repeated dialogue failures Studio can keep one new eligible utterance during the 15-second pause. Recovery rechecks the call, audience, speaker stream and memory scope. A newer eligible utterance replaces the pending one. Ending the call or saying “Kiku, stop” discards it. No failed request is resubmitted and no transcript is ingested twice. In a private call a direct partner question in German or English can retrieve an approved partner entry for that speaker even when E5 is off. Semantic results keep their predicate so the dialogue model can distinguish a partner from the speaker.
