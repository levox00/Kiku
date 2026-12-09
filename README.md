<p align="left"><img src="assets/kiku-mark.svg" alt="Kiku geometric mark" width="64" height="64"></p>

# Kiku Discord Studio

[![Windows](https://img.shields.io/badge/platform-Windows-555555)](#quick-start)
[![Node.js](https://img.shields.io/badge/Node.js-%3E%3D%2022.13-555555)](#quick-start)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-555555)](LICENSE)


Kiku is a local Discord voice companion. Cascade mode uses separate speech
recognition, dialogue and speech synthesis models; speech-to-speech models,
including the upstream Haru-4B, remain available as alternatives. Discord
carries native Opus. Audio is processed in memory; optional consent-based
transcription and memory are described in [VOICE-MODELS.md](VOICE-MODELS.md).
The current overhaul progress, verified tests and remaining integration work
are recorded in [docs/OVERHAUL-STATUS.md](docs/OVERHAUL-STATUS.md).

The Discord host is JavaScript and the interface is Rust/Rune. Some optional
TTS, embedding and speech backends require Python and their own local runtimes.
This project is under active development; compatibility varies by model.

## At a glance

- **Choose a voice architecture:** combine speech recognition, a dialogue model and text-to-speech in Cascade, or select a speech-to-speech model.
- **Browse models locally:** see approximate VRAM per model and an always-visible estimate for the selected voice stack. Estimates include current GPU use and remaining unloaded models; they are not a guarantee of fit or model compatibility.
- **Manage loaded workers:** open Test Center → Loaded models (or use the pinned sidebar shortcut) to inspect Kiku-owned processes, unload an individual model outside a call, and distinguish measured GPU memory from estimates and unknown values. Some Windows drivers do not expose per-process VRAM.
- **Configure voices:** open Voices from the sidebar or Voice presets on a compatible TTS card. Save named reference recordings or voice-description prompts per supported model; the WAV used by the speed test is a separate input.
- **Test a voice stack:** open Test Center → Voice speed test to run speech recognition, dialogue and speech synthesis sequentially on a local WAV. This measures local processing, not end-to-end Discord network or recording latency. See [the speed test guide](control/docs/TEST_STUDIO.md).
- **Explore memory:** use the Brain graph with local storage and separately configured memory and embedding components.

The mark above is the project's original SVG logo. UI previews should be captured from a verified build with synthetic or anonymized data; the [repository maintenance skill](.agents/skills/kiku-github/SKILL.md) describes how to keep them current.

## Quick start

1. Install Rust/Cargo, then run `INSTALL.cmd` once. It installs or checks Node.js >= 22.13,
   FFmpeg/FFprobe and the npm packages. The installer provisions the optional
   Haru PyTorch backend only when requested (`HARU_INSTALL_TORCH=1`); Python
   environments for Qwen TTS and other optional adapters are separate.
2. Fill `DISCORD_TOKEN` and `DISCORD_GUILD_ID` in `.env`. Optional:
   `DISCORD_OPERATOR_IDS`, `HF_TOKEN`, `BOT_ENTRY`.
3. Build the interface with `cargo build --manifest-path control/Cargo.toml` and
   the Brain service with `cargo build --release --manifest-path Brain_Cascade_Starter/Cargo.toml`.
   A fresh source checkout contains no prebuilt binaries, model weights, voice
   recordings or database. See [VOICE-MODELS.md](VOICE-MODELS.md) for additional
   runtimes and model setup. A Brain database must be initialized/migrated
   separately; the launcher never silently migrates an existing database.
4. Run `KIKU-START.cmd`. It validates `.env`, restores speech.cpp 0.12.0 (SHA-256
   checked), detects the Vulkan GPU and starts the Discord host. Cascade
   components are selected or downloaded from Models; they are loaded as
   needed. See [VOICE-MODELS.md](VOICE-MODELS.md) for the current model setup.
5. Open `KIKU-CONTROL.cmd`. In the server: `/voice upload` (permitted single-speaker reference),
   `/join` in a voice channel, talk. `/leave` stops.

`START.cmd` and `START-Q8.cmd` remain compatibility launchers.

## Commands

| Command | Purpose |
|---|---|
| `/join` | Live full-duplex conversation. No args. |
| `/leave` | Stop your microphone or disconnect Kiku. |
| `/callstatus` | Show the live voice connection state. |
| `/dashboard` | Overview, voice setup, live controls, Model Studio, backup. |
| `/model` | Model Studio: switch, download, reload, remove, benchmark. |
| `/character` | Character Studio and character cards. |
| `/personality` | Humor, slang, sarcasm, teasing, emotion, roleplay style. |
| `/settings` | Settings supported by the active runtime. |
| `/voice` | Voice Studio: upload, preview, compare, native guidance. |
| `/memory` | Memory Studio: review, approve, import, export. |

All commands are guild-scoped and replies are ephemeral. Cascade mode uses
transcription for replies; persistent memory is separately opt-in.

## Memory brain

The brain uses local SQLite. An optional CPU embedding worker can rerank
scoped results; see [VOICE-MODELS.md](VOICE-MODELS.md) for its limits. The
sections below also describe legacy deterministic memory features.

- **Write path (Mem0):** every new fact is reconciled against neighbours.
  Exact duplicate = NOOP, close paraphrase = MERGE, changed person-linked fact =
  SUPERSEDE (the old row stays as history), otherwise ADD. Facts about different
  people never merge.
- **Time (Zep):** `validFrom`, `validTo` and `supersededBy`. Retrieval ignores
  rows that are no longer valid; superseded rows remain inspectable.
- **Decay and reinforcement (MemoryBank):** strength is measured in days,
  importance sets the base, a recall multiplies it (capped at 365 days), and
  forgetting is exponential instead of a fixed cutoff.
- **Recall (Generative Agents):** relevance with BM25-style IDF, importance,
  recency and usage; MMR removes near-duplicates; pinned and boundary rows are
  always injected as core memory (Letta).
- **Reflection (Generative Agents):** `/memory reflect` turns repeated
  category+person patterns into an insight candidate. Nothing is auto-trusted.
- **Linking (A-MEM):** write-time links connect related rows; `/memory` shows
  them under Related.
- **Heat (MemoryOS):** `/memory` → Weak lists the rows with the lowest heat.
  Eviction is a suggestion, never automatic.
- **Personality decay:** learned traits carry confidence and evidence; `Prune
  stale` removes only traits with no new evidence for 45 days. The stable
  foundation, voice and memories stay untouched.
- **Isolation:** memory stays per server and user. Group calls receive only rows
  marked Shared, labelled by participant.

### Friend, not assistant

Every live session prompt starts with an explicit role rule: the model is a
friend in a voice call, not an assistant. It must not offer help, ask "How can
I help?" or list options; it reacts, teases, disagrees, jokes and uses filler.
Familiarity changes the behavior: strangers get curiosity without invented
shared history, friends get callbacks and disagreement, close friends get
shorthand and comfortable silence. Mood and bond are injected with the same
prompt, and remembered facts are phrased as "what you remember about your
friend", never as a service database. `/personality` -> **Friend prompt** shows
the exact role, familiarity stage and memory context that goes into the call.

`/memory` exposes stats, reflect, consolidate, weak review, settings, people,
core memory, categories, search, briefing preview, import and export. Every
page is one Components V2 container with separated fields and action rows
inside it; no legacy embed or plain-content reply is sent.

## Model Studio

`/model` needs no arguments. It lists:

- current model, load state, switch state, backend and quantization
- GPU used/total and utilization
- installed and downloadable catalog with download size
- languages, licence, voice cloning, character cards, full duplex
- estimated VRAM from the catalog and measured VRAM/latency from the last run
- side-by-side comparison of installed models and their measurements
- blocked models with the exact reason they cannot run here
- the saved (preferred) model, the model actually loaded, and why they differ
- automatic fallback state with an on/off control

Actions are authorized for the bot operator or a server administrator.
Downloads and removals run inside Discord with progress edits. A switch:

1. refuses while a live/preview session is active (`/leave` first)
2. refuses a second switch while one is running
3. unloads the current model and verifies VRAM release
4. refuses to load if free VRAM cannot hold the new model
5. loads and verifies the new model
6. persists `data/companion-studio/model-state.json`
7. reloads the previous model on failure and reports the rollback
8. never modifies characters, voices, memories or personality profiles

The persisted selection is never silently replaced. If the saved model is
missing or blocked, the host starts unloaded and `/model` explains why.

### Automatic fallback

Automatic fallback is on by default and can be toggled in `/model`. It keeps
real-time audio stable when another program (a game, a browser, Wallpaper
Engine) takes VRAM while the bot is idle. It runs only on the 15 s idle
monitor and once before `/join`; it never changes models during an active
call or a manual switch.

- Pressure means free VRAM below 1024 MiB, or GPU utilization at 90% or more
  with less than 2048 MiB free. The idle monitor needs two consecutive
  samples; `/join` acts on one.
- The fallback loads the largest installed Haru quantization that is smaller
  than the loaded model and fits with a 512 MiB reserve. It never selects a
  higher quantization than the saved selection, even when more VRAM is free.
- `model-state.json` keeps the selection in `preferred`; `active` may be a
  smaller model. The saved selection is never overwritten by an automatic
  switch. `/model` shows both and the reason for the difference.
- Before a call, the saved model is restored only when it fits with 1024 MiB
  still free. Restoring is not attempted on the idle monitor, so a busy
  machine does not thrash between models.
- Startup uses the same rule: if the saved model does not fit, the host loads
  the largest smaller installed quantization and stays online.
- After a degrade, automatic switches pause for 2 minutes; after a restore,
  1 minute.
- Env overrides: `HARU_AUTO_DEGRADE=0` disables automatic switching,
  `HARU_VRAM_RESERVE_MB` and `HARU_MIN_FREE_VRAM_MB` change the reserve and
  pressure thresholds.

A model load that degrades still reports success and stays loaded; switching
to a quantized model below the saved one does not alter characters, voices,
memories or personality data.

## Supported models

| ID | Quantization | File | Status |
|---|---|---:|---|
| `haru-q8` | Q8_0 | 6.62 GB | supported, default |
| `haru-q6` | Q6_K | 5.61 GB | supported |
| `haru-q5` | Q5_K | 5.05 GB | supported |
| `haru-q4` | Q4_K | 4.52 GB | supported |
| `haru-torch` | bf16 | 10.54 GB | experimental, optional Python |
| `personaplex` | Q4_K | 4.71 GB | supported, English only, voice via WAV reference |
| `moshika` | Q4_K | 4.33 GB | experimental, English only, no voice prompt |

PersonaPlex and Moshika run on the bundled `moshi.cpp 0.8.0` Windows build.
The binaries only open SDL audio devices, so the backend passes them named
pipes through SDL's disk driver: microphone PCM is written into a capture pipe
and the reply is read from a playback pipe, all at 24 kHz mono and in memory.
Both models run on **Vulkan**; the CUDA build is 4-14x slower on this GPU
(PersonaPlex 2.89 frames/s, Moshika 0.87 frames/s) and is never selected.

Duplex behavior is measured live, not with `-b`: PersonaPlex held
12.49 frames/s over 20 s and 12.42 frames/s over 90 s with 0 underruns,
Moshika 12.46 frames/s over 20 s. Both sit on the 12.5 frames/s clock, so they
keep pace with no measured headroom. English only, one short system prompt,
no character cards, no transcript.

Blocked models are kept in the catalog so the UI states the blocker instead of
offering a broken download:

- **Saturn-Duplex-5B-DE** - gated ~11.8 GB bf16; the published GGUF path uses
  a Linux-only custom kernel; CC-BY-NC-ND-4.0 forbids derivatives.
- **MiniCPM-o 4.5** - ~18 GB bf16 and no verified 12 GB Windows full-duplex
  runtime.

## Measured on this PC

RTX 5070 12 GB, driver 621.47, speech.cpp 0.12.0 Vulkan, 3200-sample model
frames (133 ms), 80 output frames (10.8 s audio), same authorized German
reference WAV. Reproduce with `scripts/bench-q8.mjs`, `scripts/bench-all.mjs`,
`scripts/bench-repeat.mjs` and `scripts/real-switch.mjs`.

| Model | RTF | First audio | Frame p50 / p95 / p99 | GPU peak |
|---|---:|---:|---:|---:|
| Q8_0 (clean run) | 0.241 | 751 ms | 21.7 / 22.8 / 23.3 ms | 9406 MiB |
| Q8_0 (warm, loaded GPU) | 0.493 | 916 ms | 49.7 / 53.1 ms | 9797 MiB |
| Q6_K (warm, loaded GPU) | 0.311 | 910 ms | 26.1 / 29.0 ms | 9890 MiB |
| Q5_K (cold, loaded GPU) | 0.816 | 6830 ms | 22.2 / 25.5 ms | 10088 MiB |
| Q4_K (clean run) | 0.551 | 4367 ms | 18.2 / 18.8 ms | 7428 MiB |
| Q4_K (warm, loaded GPU) | 0.288 | 1091 ms | 22.8 / 25.0 ms | 9833 MiB |

Q6/Q5/Q4 show a multi-second cold first response after a fresh process load
(Vulkan dequantization kernel warm-up); a second dialogue starts in about 1 s.
Q8 had the best clean first response and the lowest clean frame interval.
Fortnite and Wallpaper Engine were using the GPU for part of the session, so
these numbers are indicative, not a clean-room comparison. A uniform rerun
with all GPU apps closed is pending. Full results are in
`data/companion-studio/model-benchmarks.json` and `TEST_RESULTS.txt`.

GPU release was verified on every switch: VRAM returned to the idle level
(~1.4 GB) before the next model loaded. Q8 -> Q4 took 2.3 s total; Q4 -> Q8
took 2.8 s.

## Audio pipeline

- Discord 48 kHz stereo Opus <-> 24 kHz mono model PCM entirely in memory.
- Native `@discordjs/opus` is used when available, with OpusScript fallback.
- Playback runs on a drift-corrected 20 ms clock. Model frames are 133 ms and
  are buffered asynchronously; the clock never waits for the model.
- An adaptive jitter buffer re-primes after a gap instead of chopping frames.
  Intentional model silence and underruns are counted separately.
- No per-frame FFmpeg, no temporary WAV files, no blocking disk I/O in the
  live path.
- Input pressure drops the oldest microphone audio instead of stalling the
  model.

## Runtime contract

`ModelManager` in `src/models/manager.js` is the universal facade:

```js
install(id, { onProgress })   // download, SHA-256 verify, reuse existing files
remove(id)                    // inactive models only
activate(id, { onProgress })  // unload, release check, load, persist, rollback
load(id) / unload()
list() / detail(id) / current() / health()
benchmark(id, { bytes, card, personality, voice, frames })
setAutoDegrade(on)           // persist the /model fallback toggle
enforceHeadroom({ immediate }) // idle/pre-join pressure check; may switch down
```

Adapters expose `ready()`, `session(args)`, `preview(args)`, `benchmark()`,
`unload()` and `inputDrops`. `SpeechWorker` speaks speech.cpp protocol 4 and
validates architecture, task, sample rate, frame size and device instead of
assuming Haru Q8. `TorchBackend` starts the optional Python server.

`/model` talks only to `runtime.models`; the live engine reads only
`studio.haru.session()` and `ready()`. Backend details stay in the adapter.

## Data

```
data/companion-studio/
  studio.sqlite                  profiles, memories, settings, history
  voices/references/<uuid>.wav   authorized reference recordings
  model-state.json               persisted active + preferred + autoDegrade
  model-benchmarks.json          measured results
  backups/                       private local backups
```

`/dashboard` exports a personal backup. Full offline backup/restore:
`node scripts/backup.js backup <data> <destination>` and
`node scripts/backup.js restore <backup> <new-data>`.

Uploads are limited to 20 MiB, restricted to Discord attachment hosts, byte
counted, container checked, converted to 24 kHz mono and checked for duration,
level and clipping. Speaker counting is heuristic; the uploader must confirm a
single speaker and permission. Voice cloning is never simulated from a text
description.

## Tests

`npm test` runs the Node test suite (119 tests): config/installer checks,
catalog and manager download/hash/reuse, persisted selection, activation
rollback, Studio pages including blocked models, SQLite isolation, memory,
voice conversion, backup and interaction limits.

Real hardware verification performed here:

- Q8 and Q4 real inference benchmarks with the same reference recording
- real Q8 -> Q4 -> Q8 switch, VRAM release and persistence
- real speech.cpp load/unload via `scripts/model-selftest.mjs`

See `TEST_RESULTS.txt` for the complete run log, measured numbers and the
remaining live-Discord acceptance step.

## Limitations

- Live Discord `/join` audio must be accepted by ear in a real channel; the
  automated suite cannot assert perceived audio quality.
- Additional model adapters are described in [VOICE-MODELS.md](VOICE-MODELS.md).
  An adapter or catalog entry does not guarantee a particular model works on
  every machine. Blocked models remain blocked until a suitable runtime exists.
- AMD/Intel GPUs, CPU-only and WSL are not supported by this launcher.
- Benchmark numbers are local measurements, not vendor claims.

## License

Project-authored code is available under the [PolyForm Noncommercial License 1.0.0](LICENSE).
For commercial use outside its terms, contact the owner for a separate agreement.
Third-party packages, tools, voices, datasets and models retain their own licenses.
See [LICENSING.md](LICENSING.md).
