# Bridge – Bot ↔ Interface Control API

The local HTTP API exposes bot state and actions to Studio. The optional [Kiku Waifu viewer](KIKU_WAIFU.md) runs separately as a child of Studio. Its private pipe carries avatar frames and local controls.

**Index:** [PLAN.md](../PLAN.md) · related: [UI.md](UI.md) (`what is shown`), [LIVE_BRAIN.md](LIVE_BRAIN.md) (`event contract`), [MODELS.md](MODELS.md) (`model actions`), [PIPELINES.md](PIPELINES.md) (`call actions`), [ROADMAP.md](ROADMAP.md) (`when`).

## Speech APIs

The authenticated `GET /api/tts` lists online voices alongside local models. Online rows include `api.models`, `api.model`, `api.voice`, `api.keyName` and `api.configured`. The bridge never returns a credential. The bundled host reads provider-specific keys on startup and removes them from the worker environment.

To select a provider, use authenticated `POST /api/tts` with `{"action":"api","id":"api-fish","model":"s2-pro","voice":"demo-id"}` or the corresponding `api-elevenlabs` settings. The host validates the model and voice ID. The ordinary `model` action selects local voices only. Switching does not synthesize speech. Only the active provider appears in `GET /api/models` for Test Center. Local downloads, speed benchmarks and recommendations exclude providers.

## Model recommendations

`GET /api/models/recommend` returns the top-level `models`, `why` and `vramEstimateMb` for older clients, plus `budget`, `stats`, up to three `choices` and a `revision` for the desktop. It reads model metadata, saved benchmark metrics and current GPU telemetry. It starts no inference. The response omits voice descriptions, transcripts and local file paths.

| Query | Values |
|---|---|
| `pipeline` | `cascade` or `semi-full-duplex`, defaults to current |
| `profile` | `balanced`, `responsive`, `voice`, `gaming` |
| `language` | Studio language code or `auto`, defaults to current |
| `preferred` | Optional model ID to keep |
| `installedOnly`, `gpuVoiceOnly` | `1` or `0` |
| `speakers` | `solo` or `group` |
| `voiceMode` | `any`, `design`, `reference` or `both` |

For an explicit selection, send an authenticated `POST` to the same URL with the revision and the chosen option's ordered model IDs in a JSON body. The fields are `revision` and `models`. The host checks settings, current activity, availability and a fresh GPU reading before accepting a listed, ready choice. Refresh and review if the request fails. Cascade returns `selected: true` after saving the three roles for the next call. Duplex returns `started` with the requested model ID. Check model status for the result of that asynchronous load.

## Discord startup

The desktop calls `setup/studio-discord.mjs` through the installed Node executable. The helper receives JSON over stdin and returns setup state or fixed error codes. A saved Discord token stays out of Studio, command-line arguments and HTTP responses. The private local `.env` remains the source of credentials. This works before the bridge is listening.

For managed launches Studio generates a random 128-bit session key and supplies it to the bundled host via the launcher. Each process removes the session variables before starting unrelated workers. The session key is separate from the local bearer token. Studio sends both on status checks and only the owner can request shutdown. Manual launches have no owner. The host monitors the owner process and waits for active calls or jobs to finish before shutting down if the window closes.

## Local conversations

Studio starts the bundled host with `KIKU_LOCAL_HOST=1` when launching without Discord. The host reports `localOnly` and skips Discord login. A normal bundled Discord host also accepts local calls. Both use a single call lease.

Authenticated `POST /api/call/local` accepts `device` (the string `default` or a WASAPI endpoint ID) and the Studio process `pid`. Follow `join.pending`, `join.error`, `call.local` and `call.ready` through `GET /api/status`. Only authenticated reads include the microphone peak in `call.level`. The native worker exchanges 20 ms frames of 24 kHz mono PCM over child process pipes. Authenticated `POST /api/call/local/end` cancels setup or closes a local session. An optional PID limits this request to a specific window.

## Avatar control

In `GET /api/status`, `call.ready` indicates an established live voice session. It stays false during setup, voice previews and disconnects. Studio also checks `join.pending`, `call.inCall` and the first visible frame. It uses `call.startedAt` to keep a dismissed preview closed for the rest of that session. This works with AI control disabled.

Authenticated POST requests to `/api/waifu/drive` return only `inCall`, `mouth` (0–1), `gesture` (an allowed name or null) and `elapsed` (milliseconds). A request renews the avatar control lease for 1.5 seconds. The mouth level expires after 180 ms without playout. A gesture lasts up to 1.25 seconds. The endpoint accepts no camera, window or model commands.

## Shape

- Server inside `setup/studio-host.mjs`, bound to `127.0.0.1` only.
- Bearer token from `data/companion-studio/control-token` (generated on first start, never sent to Discord).
- JSON in / JSON out (the brain event stream is the one SSE exception); long operations return a job id that the UI polls.
- Studio sends no viewer or avatar file paths to the bot. It passes those paths directly to its local viewer helper.

## Endpoints

| Method | Path | Purpose | Status |
|---|---|---|---|
| POST | `/api/waifu/drive` | Read Kiku's current mouth level and gesture (bearer token) | [x] |
| GET | `/api/status` | GPU/VRAM, loaded model, call state, uptime | [x] |
| GET | `/api/discord` | Requires bearer. Returns `phase`, `ready`, `managed`, and `owned` for the optional `X-Kiku-Session` header. Ready requires registered commands and a connected gateway. | [x] |
| POST | `/api/discord/stop` | Requires bearer and matching `session` in the JSON body. Returns 403 for foreign sessions, 409 for active work or 200 when shutdown is accepted. | [x] |
| GET | `/api/models` | Catalog with installed/active/loaded flags | [x] |
| POST | `/api/models/activate` | Switch model (live swap during a call) | [x] |
| GET | `/api/models/resident` | Owned running model workers, optional process-level VRAM and required-model status (bearer token) | [x] |
| POST | `/api/models/resident/unload` | Start unloading one owned model, by ID (bearer token) | [x] |
| POST | `/api/models/resident/resume` | Resume the paused stages in this session (bearer token) | [x] |
| GET | `/api/live-timing` | Turn timing and aggregate output counters for the active call (bearer token) | [x] |
| POST | `/api/models/unload` | Begin unloading the app's managed models (bearer token) | [x] |
| GET | `/api/models/unload/status` | Read progress and any unload warnings | [x] |
| GET | `/api/servers` | Servers, voice channels and their members (Call page) | [x] |
| GET | `/api/moderation` | Servers, voice channels, permission reports, rules, friendships, active points and latest match per server (bearer token) | [x] |
| POST | `/api/moderation` | Replace one server's rules or clear one member's points (bearer token) | [x] |
| GET | `/api/integrations` | Server pages, control definitions, options, settings and recent activity (bearer token) | [x] |
| POST | `/api/integrations` | Save one integration page for one server with a revision check (bearer token) | [x] |
| GET | `/api/settings` | Runtime settings (descriptors + current values) | [x] |
| GET | `/api/power` | Idle unload / call idle minutes, call idle time, model loaded | [x] |
| POST | `/api/power` | Set idle unload / call idle minutes (0–240, bearer token) | [x] |
| GET | `/api/brain/live` | Authenticated current-call captions, evidence links and transient `reply` status (phase, input, model label, elapsedMs and coarse notice). No raw exceptions or generated text in `reply`. | [x] |
| GET | `/api/brain/avatars?ids=ID1,ID2&scope=S` | Static Discord pictures for up to four people in the scoped graph | [x] |
| GET | `/api/brain/events?since=N&limit=M&scope=S` | Durable brain event stream (seq, type, payload) | [x] |
| GET | `/api/brain/events/stream?since=N` | SSE push of the same events (replay + live; `Last-Event-ID` also honoured) | [x] |
| POST | `/api/call/join` | Join the authorized voice channel | [x] |
| POST | `/api/call/leave` | Leave or stop listening | [x] |
| GET | `/api/memory/stats` | Memory counts, bond, mood, personality summary | [ ] |
| GET, POST | `/api/personality` | Authenticated read of the target user's personality and active character. POST the returned `revision` with changed `character` fields, mode, stable traits or mood. A stale revision rejects the whole update. The host resolves the profile from local identity settings. | [x] |
| POST | `/api/personality/revert` | Revert a personality history entry by `id` and current `revision`. Character versions remain in Discord's character history. | [x] |
| POST | `/api/conversation` | Authenticated `fetch`, `use` or `local`. Activation requires a fetched provider/model pair and an idle session. GET `/api/models` includes the active route without credentials. | [x] |
| POST | `/api/personality/improve` | Authenticated rewrite of `{text,modelKey}` while idle. Use `personaModel.key` from `GET /api/models`. The host checks it against the current selection before sending the draft to that model. Returns `{ok,text,model}` or `{ok:false,code,error}` without saving | [x] |
| GET | `/api/log` | Tail of `data/run.log` (bounded, no secrets) | [x] |
| POST | `/api/bot/restart` | Restart the host (explicit confirmation) | [ ] |

Unload keeps an active Discord call connected while pausing its AI audio. Model
servers started by the project launcher are stopped only when their registered
process identity still matches; unregistered servers are reported, not killed.
Other applications can continue using GPU memory. Reload a speech model from
Models to resume an S2S call. For Cascade, resume the paused stages in
Loaded models or load compatible replacements.

`GET /api/live-timing` returns `playback` for the current call or `null`.
The counters cover 20 ms frames before resampling and Opus encoding.
`zeroFrames` counts digital silence from the model. `quietNonzeroFrames`
counts nonzero audio below 0.0015 RMS, which may include quiet speech.
`longestQuietMs` measures its longest continuous run. `fullScaleFrames`
counts frames touching either PCM limit. A full-scale sample alone does
not prove clipping. Check `underruns` and `dropped` separately. The counters
reset with each call and contain no samples or transcripts.

## Brain folders

The authenticated `GET /api/brain/snapshot` route merges pages with the same
revision before grouping each person's memories by `folder_path`. Folder IDs
are derived from the scope, parent and normalized label. A `has_folder` edge
points from the person or parent folder to its child. A `folder_memory` edge
points to the original memory. Folder weights count descendant memories,
including review proposals. Records without a path keep their direct links.
The raw service snapshot and retrieval still work with the original memory IDs.

## Discord integrations

Authenticated GET returns `{ok, servers: [{id, name, pages}]}`. Each page includes its ID, display text, sections of fields with defaults and choices, `settings`, `revision`, `rows` and `lastResult`. The available page IDs are `chat`, `actions`, `gaming`, `events`, `soundboard`, `relationships`, `autonomy`, `safety` and `profile`. The bridge never returns stored jokes, individual game diaries or reminder bodies here. Treat settings and recent moderation activity as private.

The [Autonomy](AUTONOMY.md) page accepts settings only. There is no client-supplied target, return job or moderation command. Its activity rows include pending counts and remaining seconds at read time. They omit the voice session, member IDs and speech.

POST `{guildId, page, revision, settings}` with the full flat values for that page from GET. The bot validates the fields against its current server schema and checks the revision. Reload on conflict. A missing channel or role keeps its unavailable selection until explicitly replaced. Loopback authentication applies to all pages. The request body limit is 64 KiB, with up to 530 KiB for the `profile` request. [Setup and permissions](DISCORD.md)

### Server profile

The `profile` page adds the bot’s current `displayName` and `conversationName`. An empty conversation name leaves the character settings in effect. The settings contain a string `nickname`, a boolean `inheritName` and the current `avatar` status (`custom` or `default`). To leave the picture unchanged, send back that status. Send `null` to reset it, or a `data:image/png;base64,` URI with a 256 × 256 PNG of up to 384 KiB to replace it. A blank nickname clears the server override.

Studio crops and re-encodes the source image locally. The bridge receives no file path. Discord edits and the local inheritance setting are separate operations. Refresh the server profile after an uncertain result before retrying.

## Voice moderation

Both methods return `{ok, servers}`. Each available server has `id`, `name`,
`voiceChannels` (ID and name only), `permissions`, `settings`, `bonds`, `points` and a redacted `lastResult`.

The read-only `permissions` object includes `actions` keyed by action, `channels` keyed by destination ID within each row, a `roles` check and `sourceChannelId` (empty outside voice). Checks contain `status` (`ok`, `limited`, `missing` or `unknown`), a list of required permissions and a short `detail`. The bridge evaluates the current voice channel when connected and summarizes potential voice channels otherwise.

Authenticated `GET /api/moderation?refreshPermissions=<guildId>` requests a fresh bot membership for one available server. Roles, channel overrides and voice state come from the gateway. A failed membership lookup yields unknown access. Studio applies asynchronous results only to the selected server and keeps draft settings intact. A report never authorizes Discord writes. Every live action still checks the current speaker and channel.

The read-only `bonds` array covers up to 50 recent speakers on that server.
The server determines membership, order and `name`. Each speaker's `score`,
`level`, `sessions`, `seconds` and `banter` follow their Discord account
across servers sharing this Studio database. The response excludes speaker
IDs and transcripts. Treat names, totals and preferences as private.

`points` lists up to 100 recently active, unexpired totals on this server.
Each item has a local display `name`, an integer `points` and an opaque `key`.
To clear one live total, POST `{"guildId":"111111111111111111","resetPoints":"<key>"}`
without `settings`. This also works while previewing. The key stops working
after a reset. Clearing points leaves Discord restrictions and friendships intact.

To replace one server's rules, send its ID and the complete `settings` object.
This example previews a speaker warning followed by a five-minute timeout.

```json
{
  "guildId": "111111111111111111",
  "settings": {
    "funny": { "enabled": false, "action": "disconnect", "channelId": "", "phrases": ["Kiku Abflug"] },
    "serious": {
      "enabled": true, "action": "points", "channelId": "", "phrases": ["du Idiot", "you idiot"],
      "warning": "Please be respectful. Points {points}.", "timeoutMinutes": 5,
      "resetMinutes": 1440, "resetAfterLast": true,
      "steps": [
        { "enabled": true, "points": 1, "action": "warn", "channelId": "", "timeoutMinutes": 5 },
        { "enabled": true, "points": 2, "action": "timeout", "channelId": "", "timeoutMinutes": 5 }
      ]
    },
    "funnyMinBond": "friend",
    "previewOnly": true,
    "cooldownSeconds": 60
  }
}
```

Use `enabled` to switch either rule off while preserving its configuration.
Legacy `off` rules stay disabled. Existing `move`, `disconnect`, `mute` and
`deafen` rules without an explicit switch stay enabled. Move requires a regular
voice channel on the selected server. The host checks the speaker, channel
and permissions again when acting. Supported cooldowns are 0, 10, 30, 60, 120
and 300 seconds. Enabled rules require 1–12 phrases for Funny or 1–50 for Serious.
Each phrase needs at least two letters or digits and at most 64 characters.
Commas separate phrases in the UI and cannot be part of a phrase.

Serious also supports `warn`, `timeout`, `kick`, `ban` or `points`.
Every save with a live kick or ban requires top-level `confirmDestructive: true`.
Use 1–8 steps with distinct integer thresholds from 1 to 1000 and a fixed action
per step. Enable at least one step when using points. The host sorts by threshold.
Set `timeoutMinutes` to 1–40320 and `resetMinutes` to 0–525600 (0 disables expiry).
Warnings accept 1–300 characters. The host replaces `{points}` with the total
or the current phrase count for a fixed warning. Only the speaker can be pinged.
See [Voice moderation](UI.md#voice-moderation) for how matches and cooldowns work.

`funnyMinBond` accepts `anyone` (0), `acquaintance` (10), `friend` (30) or
`close` (60). An omitted field defaults to `friend` on load and save.
The host checks the speaker's own score and banter preference before a Funny
action and again after the Discord lookup. A blocked match consumes no
cooldown if skipped before the lookup. Serious bypasses the friendship check.

The host replaces `moderation.json` in the studio data directory before activating
the new rules. A failed save keeps the previous settings active. Live points
are stored locally in SQLite by server and member. Results, cooldowns and
preview scores stay in memory. The endpoint cannot directly run a Discord action.

## Brain portraits

The avatar route requires the control bearer token. It applies the snapshot's scope and audience, checks the requested IDs against person nodes, then fetches individual guild members via the bot. It accepts no caller-supplied image URLs. The response maps IDs to hex-encoded PNG data under `avatars`. Unavailable images are omitted.

The bot requests static 128 px pictures from Discord's CDN, refuses redirects and caps downloads at 192 KiB per picture. Its in-memory cache holds up to 128 guild and user pairs for ten minutes, with a one-minute retry delay on failure. Local overrides stay on the desktop.

## Brain event stream

`GET /api/brain/events/stream?since=<seq>` polls the scoped Rust Brain service and exposes its events as Server-Sent Events. Implementation: `setup/brain-service-stream.mjs`; tests: `test/brain-service-stream.test.js`.

- With the local bearer token, `200` with `Content-Type: text/event-stream; charset=utf-8` and `Cache-Control: no-store`, then an initial `: connected` comment. Requests without the token receive `401`.
- Cursor: `since`; when it is absent, the `Last-Event-ID` header; otherwise `0`.
- Replay and polling use the same scoped service cursor as `/api/brain/snapshot` and `/api/brain/events`. The server polls at one-second intervals while a client is connected; a failed service request closes the stream so the client can reconnect.
- Frames contain `id: <seq>`, `event: brain`, and a JSON object with the service's event fields plus its scope and `source: brain-service`. Events carry IDs, not memory text: the UI refreshes its authorized snapshot for changes.
- Delivery pauses on socket backpressure and resumes on `drain`. Scope-filtered global sequence numbers can have gaps; a gap alone is not evidence of lost events.
- On a stream disconnect or scope reset the UI discards cached scoped graph and detail data, then asks for a fresh authorized snapshot. A temporary disconnect can therefore briefly clear the graph.
- The old JavaScript outbox remains in the project for legacy data but is not mixed into this service stream. Existing legacy memories are not automatically migrated by this change.

## Read-only sources (no bridge needed)

- [x] `data/companion-studio/model-state.json` – active/preferred model, auto-degrade.
- [x] `data/run.log` / `data/run.err` – bot stdout/stderr.
- [x] `nvidia-smi` – total/used/free VRAM and GPU load.

## Implemented

- [x] `setup/control-bridge.mjs` – localhost HTTP server with a timing-safe bearer check.
- [x] Token file `data/companion-studio/control-token` (generated on first start, mode 0600).
- [x] Rust client `control/src/bridge.rs` (plain HTTP on localhost, JSON via serde_json).
- [x] UI pulls at startup and via the **Refresh** control; the **Logs** page has **Reload log**.
- [x] Scoped Brain service events over SSE (`createServiceBrainEventStream`; tested in `test/brain-service-stream.test.js`).
- [x] Automatic polling: the Rune app polls one bridge route per second in rotation (status, events, power, models) in `control/src/main.rs` (`poll`).

## Resident model inventory

`GET /api/models/resident` returns the selected pipeline, active-call flag,
required component states and actual owned workers in `models`. The mandatory
ASR and TTS workers may load on demand; `configured` does not guarantee a
successful inference. A missing selection, files, runtime, unsupported model
or missing voice configuration is reported as `blocked`; a previously unloaded
text/speech model while idle is `standby`; an active paused call is `paused`.

Each resident model reports `memorySource`: `measured` only for an unambiguous
owned process with an available NVIDIA per-process measurement; `cpu` for an
explicit CPU worker; otherwise `unknown`. A `null` GPU measurement is not zero.
`estimateMb` is catalog metadata and is not a measurement. On Windows drivers
that return `N/A`, real per-process VRAM is unknown. Short-lived Piper workers
are listed only while they are actually running. External models and
unregistered servers are not attributed to Kiku.

`POST /api/models/resident/unload` accepts `{"id":"..."}` and returns an
asynchronous job; poll the inventory's `unloadJob` for `done` or `error`.
The route refuses call setup, previews and competing model actions. It leaves
external processes and shared workers alone. Unloading a required Cascade stage
pauses replies until the stage is restored. The inventory includes `pausedRoles`
and `canResume`. Send an empty JSON object to `POST /api/models/resident/resume`
and poll the same job. ASR and TTS workers can start on demand. A worker
whose termination could not be confirmed remains listed as stopping, and the
UI must not present VRAM release as verified.

## Rules

- [ ] Commands are authorized like Discord: operator or administrator, checked inside the bot.
- [ ] Every mutation goes through the same Studio methods as the Discord UI (no second code path).
- [x] The token is required for every non-GET call and for private brain, personality, member, log, server and live-timing reads; remaining GET routes are localhost-only.
