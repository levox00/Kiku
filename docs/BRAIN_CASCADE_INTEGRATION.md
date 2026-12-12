# Brain Cascade – Integration Plan

Sources (binding): `Brain_Cascade_Starter/AGENTS.md`, `GOAL.md`, `docs/ARCHITECTURE.md`, `docs/ACCEPTANCE.md`, `control/docs/BRAIN_GRAPH.md`.
Status: starter extracted, `cargo test` green (5/5), model download running.

Current implementation note: established calls now send ordered `/voice` start/end updates to the local Brain service without blocking audio. The service contract was checked against a real local service with a synthetic database and scheduler disabled; scheduler execution and a live Discord call have not yet been verified. The rest of this document remains an integration plan, not a claim that every item below is implemented.

## 1. Target architecture

```
Discord Opus per speaker (stable Discord id)
  -> VAD -> segmented STT (Parakeet v3 int8)
     -> conversation orchestrator (audience-scoped retrieval)
        -> dialogue LLM (Qwen3.5-4B Heretic Q8, GPU, llama-server :8081)
        -> streaming TTS (Piper, CPU) -> Discord out
     -> consented transcript store
        -> scheduler (300 s / 2000 tokens / call end / remember)
        -> brain LLM (Qwen3.5-2B Q8, CPU, llama-server :8082)
        -> validator -> atomic SQLite commit + event
        -> graph snapshot / event replay -> Rune UI
```

- Default pipeline = cascade. Haru (speech.cpp S2S) stays available but is not the default.
- Barge-in cancels tokens, TTS jobs and buffered frames. The audio path never waits for brain work.
- Dialogue on GPU, Brain on CPU, audio CPU-first. 12 GiB VRAM is a budget, not a throughput promise.

## 2. One persistent brain

- Single productive DB: `data/companion-studio/studio.sqlite` (existing app DB, WAL).
- Before any migration: checkpoint WAL, copy the DB (+`-wal`/`-shm`) to `data/backups/studio-<timestamp>.sqlite`, verify it opens, keep a rollback note.
- The starter schema (`scopes`, `people`, `transcripts`, `checkpoints`, `memories`, `evidence`, `events`, FTS5) is added to that DB by `brain_cascade::Store::open` in a transaction; existing app tables are untouched.
- Existing `items` memories are imported once with stable provenance (`import:item:<id>`), original scope, timestamps and a mapping table `brain_import(map_key, old_kind, old_id, new_memory_id)`. No duplicates on re-run.
- Scope = the existing `<guildId>:<userId>` namespace. Explicit audience grants are required before any transcript is ingested.
- Retention/deletion covers DB, WAL, backups and caches (starter has no retention worker yet - to implement).

## 3. Brain service (Rust, starter crate)

Add a long-running `serve` binary in `Brain_Cascade_Starter/` (owns the DB actor, one writer thread):
- HTTP JSON on 127.0.0.1:8766: `/health`, `/status`, `/snapshot`, `/events?after=`, `/pending`, `/process`, `/approve`, `/revoke`, `/person/:id`, `/memory/:id`, `/search`, `/scopes`.
- Scheduler worker inside the service: `Policy::decide` every tick (5 s), processes while budget/backlog allow, never while voice is busy unless defer limit forces it.
- llama.cpp brain client (`LocalLlama`) is already in the starter.
- Events are globally numbered per scope; snapshot + `events_after` is the replay contract. Push notifications: Node bridge polls or the service exposes SSE.

## 4. Node app integration

- `src/cascade.js`: per-speaker ASR -> orchestrator -> dialog LLM -> TTS, bounded queues, barge-in, failure isolation.
- `src/brain-client.js`: talks to the brain service (8766), ingest finalized segments with external ids, pending/process/approve/revoke, snapshot/events for the UI.
- `setup/studio-host.mjs`: wire the cascade as default, keep Haru S2S behind the architecture switch; bridge proxies brain endpoints to the UI; token auth for mutations.
- Migration command `node setup/migrate-brain.mjs` (backup -> schema -> import -> verify counts).
- Consent: explicit scope grants, notices updated, no raw audio persisted by default.

## 5. UI

- `control/`: Brain becomes the graph workspace (BRAIN_GRAPH.md): snapshot + incremental events, self/person/memory/topic nodes, review nodes clearly unconfirmed, inspector per person/memory, activity drawer, live states, resync on gap/scope_reset.
- The existing brain-rich scene stays dev-only.

## 6. Model/runtime setup

- Models: `Brain_Cascade_Starter/models/` via the shipped downloader (running now; ~8 GB).
- llama-server.exe: CUDA build for dialog (GPU) and CPU for brain - install under `vendor/llama.cpp/` (no git clone; release archive only).
- Piper (CPU TTS), sherpa-onnx (STT/VAD) - vendor binaries, verify with a real short utterance.
- Verify every file: size, SHA256 receipt, GGUF magic, `/health`, one real inference per model. No "loaded" from a filename alone.

## 7. Workstreams (file ownership)

| # | Owner | Files | First deliverable |
|---|---|---|---|
| A | Rust brain agent | `Brain_Cascade_Starter/**` | serve API + DB actor + scheduler worker + retention |
| B | Node cascade agent | `setup/**`, `src/**`, `test/**` in the app | migration + brain client + cascade pipeline |
| C | Rune graph agent | `control/**` | live graph workspace against the snapshot/events contract |
| D | Runtime (main) | `vendor/**`, `Brain_Cascade_Starter/models/**` | llama-server + piper + sherpa installed, models verified |

## 8. Release gates (GOAL.md)

1. All selected models present and loadable.
2. Cascade default after restart; real audio streaming and barge-in.
3. No mixing of persons or scopes.
4. Persistent cursor, atomic commits, restart without duplicates.
5. Live graph and person inspector update after a real commit.
6. Privacy/deletion tests pass, consent implemented.
7. Model quality evaluated on synthetic multilingual multi-speaker data.
8. Real measurements and known limits documented; no 100 % claims without proof.

## 9. Verification

- Starter: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`.
- App: `npm test`, Rune `cargo check/test`, headless renders + live run.
- Integration tests per ACCEPTANCE.md (real app, synthetic Discord, real models, benchmarks). No fake reports.
