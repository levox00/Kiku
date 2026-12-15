# kiku-bot (Rust)

Opt-in Rust Discord bot runtime. The JavaScript Studio, local microphone mode,
setup/updater flow and API-key helpers remain in place. In Discord mode the
launcher starts this runtime when `KIKU_RUST_BOT=1`; otherwise Kiku keeps the
existing JavaScript bot. Local microphone mode always uses the JavaScript path.

## Status

`cargo test` passes **453 library tests plus 4 fake-process integration tests**
(Moshi/Torch launches and the Lab JSON-lines bridge). Bot startup resolves its
user ID from the existing token, enforces the configured listening allow-list
and server mute state, and Studio voice join/leave go through the control API.

Ported and tested:

- `setup/config.mjs` → `src/config.rs`, `src/env.rs`, `src/tools.rs`
  - `.env` parsing (BOM, quotes, spaces, no shell evaluation)
  - token, guild and operator validation
  - voice/runtime flags and defaults
  - `HARU_DIALOG_URL` and `SOV-Omni` endpoint validation
  - `setup/tools.json` loading with optional Python
  - child-process environment allowlist
- `src/models/sov-omni.js` endpoint rules → `src/sov_omni.rs`
- `src/store.js` → `src/store.rs` (SQLite schema, profiles, prefs, items,
  history, events, account bonds, moderation scores, people, memories,
  personality, backups, snapshots)
- `src/power-settings.js` → `src/settings.rs`
- `src/spoken-reply.js` → `src/spoken.rs`
- `src/audio.js`, `src/opus.js`, `src/asr-timeline.js` → `src/media.rs`
- `src/models/catalog.js`, `src/models/speech-catalog.js`, text/ASR catalogs → `src/model_catalog.rs`
- `src/brain-client.js`, `src/brain-graph.js`, `src/brain-retrieval.js` → `src/brain_client.rs`
- `src/moderation-rules.js`, `src/moderation-permissions.js` → `src/moderation_rules.rs`
- `src/models/embedding.js` → `src/embedding.rs`
- `src/call-questions.js` → `src/call_questions.rs`
- `src/models/voice-preview.js` → `src/voice_preview.rs`

Synced with upstream **v0.48.0** (`bd723ba`): automatic call memory now
defaults on for guest scopes, and `/callstatus memory:<bool>` toggles it.
- `src/brain.js` → `src/brain.rs`
  - normalisation, decay, reinforcement, ranking, MMR, core memory
  - reconcile (NOOP/MERGE/SUPERSEDE/ADD), merging, linking, reflection
  - memory/person briefs, friendship bond, personality brief
  - heuristic memory extraction
- Discord connection and voice join/leave → `src/discord.rs`, `src/live.rs`
  - Serenity 0.12 + Songbird 0.6 (`receive` + decoded voice ticks)
  - guild commands `/join`, `/leave`, `/callstatus`
- Runtime wiring → `src/runtime.rs`: Store, ModelManager, ASR, TTS, Cascade,
  TextModels and the live call graph that `studio-host.mjs` used to build.

## Commands

```powershell
cargo check --manifest-path bot/Cargo.toml
cargo test --manifest-path bot/Cargo.toml
cargo run --manifest-path bot/Cargo.toml -- check
cargo run --manifest-path bot/Cargo.toml
```

`check` validates configuration and tool paths without connecting to Discord.

## Next modules

1. `src/models/manager.js`, `src/asr.js`, `src/tts-voices.js` (core audio stack, in progress)
2. `src/models/*` catalogs and manager, speech.cpp worker protocol
3. `src/audio.js`, `src/opus.js`, `src/preview.js`
4. `src/studio.js`, `src/live.js`, `src/cascade.js`, `src/asr.js`,
   `src/tts-voices.js`, moderation and integrations
5. `setup/studio-session.mjs`, `setup/control-bridge.mjs`,
   `setup/studio-update.mjs`, `setup/launch.mjs` and the `.cmd`/PowerShell
   entry points
6. Delete `src/*.js`, `setup/*.mjs`, `package.json` and `node_modules` usage