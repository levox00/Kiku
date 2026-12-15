# Rust bot status

This branch adds an **opt-in Rust Discord bot** in `bot/`. It does not remove
the JavaScript Studio, local microphone mode, setup/updater flow or API-key
helpers; those stay exactly as they are on `main`.

## Start

In Discord mode, `setup/launch.mjs` starts the Rust bot when `KIKU_RUST_BOT=1`
is set. Without it, the existing JavaScript bot starts. Local microphone mode
always uses the JavaScript host.

```powershell
cargo build --release --manifest-path bot/Cargo.toml -j 2
$env:KIKU_RUST_BOT='1'
.\START.cmd
```

## Implemented

- Discord startup with the bot user ID resolved from `DISCORD_TOKEN`.
- Songbird voice receive/playback, `/join`, `/leave`, `/callstatus`, Studio
  control-API join/leave, listening allow-list and server-mute enforcement.
- Cascade, ASR hub, TTS voices, local model catalogs, SQLite store, Brain
  memory, moderation, integrations, action tools, autonomy and voice recovery.
- 453 library tests plus 4 fake-process integration tests.

## Not covered / follow-up

- Studio updater, setup and API-key management remain JavaScript; a full
  Studio-to-Rust control path is not part of this bot-only revision.
- Real Discord, speech.cpp, CUDA, moshi.cpp and Lab/Python workers were not
  exercised in this environment. Fake-process tests cover command launching and
  the Lab JSON-lines protocol only.
- Local microphone mode stays on the JavaScript host.