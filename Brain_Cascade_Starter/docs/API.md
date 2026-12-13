# Brain Service API (localhost JSON)

Long-running brain service from the `brain-cascade` crate. It owns the single
writer connection to the SQLite brain, a pool of read-only WAL readers, the
scheduler worker and the retention worker.

- Transport: HTTP/1.1, one request per connection, JSON only
  (`Content-Type: application/json`), request body limit 1 MiB.
- Bind: `127.0.0.1:8766` by default. The service refuses a non-loopback bind.
- No external service is contacted; the only outbound call is to the local
  llama-server on `127.0.0.1:<brain port>`.

Start it with the CLI (all older admin commands still work):

```powershell
cargo run -- data/brain.sqlite serve [--port 8766] [--token T] [--tick-ms 5000] [--no-scheduler]
cargo run -- data/brain.sqlite prune 7          # delete transcripts older than 7 days + WAL truncate
cargo run -- data/brain.sqlite backup data/backups/studio-<timestamp>.sqlite
```

## Authentication

GET endpoints are open on loopback. When `--token` (or
`ServiceConfig::api_token`) is set, **every POST** requires
`Authorization: Bearer <token>`. Without a configured token, POSTs are open on
loopback too (local admin mode).

## Errors

Every response is JSON. Errors use:

```json
{"ok": false, "error": {"code": "bad_request", "message": "..."}}
```

| code | HTTP | meaning |
|---|---|---|
| `bad_request` | 400 | missing/invalid parameter or body |
| `unauthorized` | 401 | missing/invalid bearer token |
| `forbidden` | 403 | audience not consented / revoked |
| `not_found` | 404 | unknown endpoint or entity not in scope |
| `method_not_allowed` | 405 | wrong method for the endpoint |
| `db_error` / `db_unavailable` | 503 | SQLite failure or actor stopped |

Successful responses always carry `"ok": true`.

## Common parameters

| param | where | meaning |
|---|---|---|
| `scope` | query | authorized memory namespace, e.g. `1234:5678` |
| `users` | query | audience; repeatable (`users=a&users=b`) or comma-separated (`users=a,b`). Every user must be consented in the scope. |
| `limit` | query | page/result cap (clamped by the endpoint) |
| `cursor` | query | opaque integer from a previous `next_cursor` |
| `after` | query | last seen event `seq` (exclusive) |

## Endpoints

### `GET /` and `GET /health`

```json
{"ok": true, "db": "ok", "version": "0.1.0", "uptime_ms": 1234}
```

`/health` is 503 with `db_unavailable` when the database cannot be reached.

### `GET /status`

```json
{
  "ok": true, "version": "0.1.0", "uptime_ms": 1,
  "db": "C:\\...\\brain.sqlite",
  "brain": {"cpu_port": 8082, "gpu_port": null},
  "scheduler": {
    "last_tick_ms": 0, "last_decision": "idle", "pending_sessions": 0,
    "pending_tokens": 0, "processing": false, "last_error": null
  },
  "sessions": [],
  "voice": {"voice_busy": false, "call_ended": false, "remember_requested": false, "free_vram_mib": null},
  "last_commit_ms": null,
  "retention": {"last_run_ms": null, "last_report": null}
}
```

`sessions` lists only sessions with failures or quarantine, including
`failures`, `quarantined`, `next_attempt_ms`, `last_error`, `last_success_ms`.

### `GET /scopes`

```json
{"ok": true, "scopes": [{"id": "1234:5678", "epoch": 3, "people": 2, "memories": 10, "last_event_seq": 42}]}
```

### `GET /snapshot?scope=&users=&limit=500&cursor=`

Paginated graph projection (LOD). `limit` is clamped to 1..=2000.

```json
{
  "ok": true, "revision": 42,
  "nodes": [
    {"id": "person:discord:1", "kind": "person", "user_id": "discord:1", "label": "A"},
    {"id": "memory:7", "kind": "memory", "memory_id": 7, "subject": "discord:1", "memory_kind": "preference", "label": "Rust", "folder_path": ["Preferences", "Programming"], "status": "review", "origin": "self_report"}
  ],
  "edges": [{"id": "subject:7", "from": "person:discord:1", "to": "memory:7", "kind": "has_memory"}],
  "next_cursor": 7, "has_more": true
}
```

- Node ids are stable: `person:<user_id>`, `memory:<rowid>`.
- Edge ids are stable: `subject:<memory id>`, `object:<memory id>`.
- A memory's `folder_path` contains one or two display labels computed from
  its kind, predicate and value. The desktop bridge groups authorized pages
  by subject and path. Folders do not add independent facts to retrieval.
  Existing memories keep their IDs and acquire labels on the next snapshot.
  For a named project the model can propose a predicate like
  `kiku__uses_language`. The topic must be a short alphanumeric word
  present in both the value and the exact source quote.
- Memory nodes/edges are paged in ascending memory id order. Person nodes are
  repeated on every page (there are few); the UI dedupes by id.
- `revision` is the scope's last event `seq`; pass the same `cursor` sequence
  to get a consistent replay of the page.

### `GET /events?scope=&users=&after=0`

Replay contract, max 200 events per call. Loop with the last `seq`.

```json
{"ok": true, "events": [{"seq": 41, "kind": "memory_proposed", "entity_id": 7, "at_ms": 1760000000000}]}
```

Kinds: `person_changed`, `memory_proposed`, `memory_evidence_added`,
`memory_approved`, `batch_committed`, `scope_reset`. Event rows carry ids and
metadata, never raw transcript text. Gaps inside a scope are normal (other
scopes share the global sequence); a `scope_reset` means drop caches and
re-snapshot.

### `GET /pending`

```json
{"ok": true, "pending": [{"scope": "r", "session": "call", "rows": 3, "characters": 120, "oldest_ms": 1760000000000}]}
```

Unprocessed transcripts per scope/session (behind the checkpoint).

### `GET /search?scope=&users=&q=&limit=10`

FTS5 search over **active** memories only, scoped and audience-checked.

```json
{"ok": true, "memories": [{"id": 7, "subject": "discord:1", "kind": "preference", "predicate": "likes", "value": "Rust", "object_user": "", "status": "active", "origin": "self_report"}]}
```

### `GET /person/:id?scope=&users=`

```json
{"ok": true, "person": {"id": "discord:1", "name": "A"}, "memories": []}
```

The path id is the stable Discord user id. Unknown or non-consented ids are
404/403.

### `GET /memory/:id?scope=&users=`

```json
{"ok": true, "memory": {"id": 7, "subject": "discord:1", "kind": "preference", "predicate": "likes", "value": "Rust", "object_user": "", "status": "review", "origin": "self_report"}, "evidence": [{"transcript_id": 3, "speaker": "discord:1", "at_ms": 1760000000000, "quote": "Ich mag Rust."}]}
```

The local decoder selects a matching speaker, transcript ID and original
utterance together for sources up to 1024 bytes. A short utterance can
therefore appear in full in the evidence. Longer sources still require an
exact excerpt. The transaction rechecks the quote and authorization.
Evidence includes the exact quote, speaker and timestamp.

### `POST /process`

Manual drain. Serialized against the scheduler by an inference gate.

```json
{"scope": "r", "session": "call", "reset": true, "force": true, "max_batches": 4, "device": "cpu"}
```

All fields optional; `{}` processes every pending session up to
`max_batches`. `reset` clears backoff/quarantine for the given scope/session
(or everything when both are omitted). `force` ignores backoff. `device` is
`cpu` (default) or `gpu` (requires a configured GPU brain port).

```json
{"ok": true, "results": [{"scope": "r", "session": "call", "commit": {"cursor": 3, "created": 1, "evidence_added": 1, "review": 1, "filtered": 2}}]}
```

A result is `commit`, `commit: null` (nothing to do), `skipped`
(`backoff`/`quarantined`) or `error`.

`filtered` counts proposals skipped by the relevance and evidence checks.
The cursor advances past them. Invalid attribution, consent or quoted source
still invalidates the batch. Formatting variants of the same value add
evidence within the same scope, speaker, kind, predicate and relationship
target. A changed value remains a separate proposal for review. These
heuristics focus on English and German and can miss facts or admit noise.
Only active memories qualify for search.

### `POST /ingest`

The host skips common standalone acknowledgements, greetings and microphone
checks before calling this route from a voice session. Other eligible final
segments still enter the transcript queue under the retention policy. The
service keeps this endpoint idempotent and preserves the supplied evidence.
These changes neither delete earlier transcripts nor alter existing memories.

Finalized STT segment -> consented transcript store. Body is the exact
`Utterance` shape (the Node client's `ingest()` sends it):

```json
{"scope":"r","session":"call","speaker":"discord:1","external_id":"seg-1","at_ms":1760000000000,"text":"Ich mag Rust."}
```

```json
{"ok": true, "id": 3}
```

- The speaker must be consented in the scope (403 `forbidden` otherwise).
- `(scope, session, external_id)` is idempotent: a repeated identical segment
  returns the same `id`; the same external id with different data is a 400.
- Invalid ids/timestamps/empty text/over 4096 characters is a 400
  `bad_request`; unknown body fields are rejected.

### `POST /grant`

Trusted consent flow only (never reachable from model output):

```json
{"scope":"r","user":"discord:1","name":"A"}
```

```json
{"ok": true}
```

`name` is optional (max 100 characters) and only a UI label. The scope and user
are created/re-enabled and the scope epoch is bumped, invalidating in-flight
batches. Invalid ids are a 400 `bad_request`.

### `POST /approve`

```json
{"scope": "r", "id": 7}
```

Explicit human review only. Moves a `review` memory to `active` and writes a
`memory_approved` event. Never exposed to the model.

### `POST /revoke`

```json
{"scope": "r", "user": "discord:1"}
```

Revokes consent, deletes that person's memories/evidence-backed rows and
transcripts in the scope, bumps the scope epoch (invalidating in-flight
batches) and writes `scope_reset`. Physical destruction of backups/WAL is the
retention worker's job.

### `POST /voice`

Publishes voice/VRAM state for the scheduler. The audio path never waits for
this service.

```json
{"voice_busy": true, "call_ended": false, "remember_requested": false, "free_vram_mib": 6144}
```

`free_vram_mib: null` clears the reading; `reset: true` clears all flags.
Response: `{"ok": true, "voice": {...}}`.

## Scheduler semantics

- Tick: 5 s (`ServiceConfig::tick`).
- `Policy::decide` runs on pending tokens (estimated), oldest pending age,
  time since commit, voice state, VRAM and worker state.
- Default policy: 300 s interval, 2000 new-token threshold, max 600 s defer,
  CPU device. Voice-busy defers unless the defer limit, call end or remember
  forces it.
- At most `max_batches_per_tick` (default 4) brain batches per tick; a session
  keeps being drained while its backlog allows.
- Failed batches get exponential backoff (5 s, 10 s, ... capped at 15 min) and
  quarantine after 5 consecutive failures. Quarantine is cleared with
  `POST /process {"reset": true}`.
- No backlog means no inference; the model is never called for an empty batch.
- A GPU decision requires a configured GPU brain endpoint, otherwise the tick
  records an error and does nothing (no silent CPU fallback).

## Retention semantics

Defaults: transcripts 7 days, backups 7 days, events off (replay contract),
hourly interval, `secure_delete=ON`, `wal_checkpoint(TRUNCATE)` after pruning.
Backup dir defaults to `<db dir>/backups`. Backup files are created with
`backup` / `Store::backup_to` (compact `VACUUM INTO`, no WAL, no deleted pages).
`prune` deletes transcripts (evidence cascades), checkpoints the WAL and
truncates it; optional `VACUUM` rewrites the database.
