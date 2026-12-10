# Models – Roster and Swapping

**Goal:** One roster of every local model the interface can load, grouped by role, swappable at runtime without restarting the bot.

**Related documentation:** [PIPELINES.md](PIPELINES.md) (`which roles a pipeline needs`), [BRIDGE.md](BRIDGE.md) (`activate endpoint`), [UI.md](UI.md) (`model cards`), [ROADMAP.md](ROADMAP.md).

## Roles

| Role | Meaning | Used by |
|---|---|---|
| `s2s` | Speech in → speech out (semi-full-duplex) | Pipeline B ([PIPELINES.md](PIPELINES.md)) |
| `asr` | Speech → text with timestamps | Pipeline A and the side channel of B |
| `tts` | Text → speech | Pipeline A |
| `brain` | Text reasoning / personality / memory | Pipeline A, side channel of B |

## Roster

### Already local (bot)

- [x] Haru-4B Q6_K – `s2s`, speech.cpp on Vulkan, German, voice cloning. Saved selections for retired Haru variants open with Q6_K.
- [x] PersonaPlex 7B Q4_K – `s2s`, moshi, English only.
- [x] Moshika 7B Q4_K – `s2s`, moshi, English only.

### Chosen for the interface (first two)

- [ ] **Parakeet TDT 0.6B** – `asr`, ONNX via sherpa-onnx, English + fast, tiny VRAM. Why: speaker-attributed transcripts for the brain and the cascade.
- [ ] **Kokoro 82M** – `tts`, ONNX, Apache-2.0, very fast, small. Why: cheapest natural voice for the cascade; German via the multilingual voice pack where available.

### Later

- [ ] Piper (German voices, CPU) – `tts`.
- [ ] Qwen3-TTS – `tts` (quality tier).
- [ ] Qwen3-ASR 0.6B / Nemotron streaming ASR – `asr` alternatives.
- [ ] A text LLM for the cascade brain (Qwen3.5-4B class) – `brain`.

## Swap rules

- [x] A swap is `POST /api/models/activate` and reuses the bot's manager (rollback on failure, live swap during a call).
- [x] The UI shows installed / loaded / active and the VRAM estimate per model.
- [ ] Role slots: exactly one model per role is active per pipeline; switching a slot never touches the others.
- [ ] Downloads happen in the bot's model directory with size + SHA checks (existing manager behaviour).

## Dialog GPU offload

In **Settings → Dialog Runtime**, select **Auto**, **CUDA** or **Vulkan**.
The control app saves the runtime and GPU offload selection for the next local
llama.cpp load. Select **Full**, **22 layers** or **26 layers**. A layer limit puts
the remaining dialog layers on the CPU. The model's VRAM check still uses its
catalog estimate and the configured reserve. End the call and unload the
dialog and Brain models before changing these settings.

Windows Vulkan setup uses the pinned
`setup/install-llama-vulkan.ps1` installer. Put the compatible Windows CUDA
build and its libraries under `vendor/llama.cpp`. Explicit runtime selection
checks that the corresponding device is available in that build.
These settings apply to Kiku's local model, while externally managed servers
use their own startup arguments. [llama.cpp build 13075](https://github.com/ggml-org/llama.cpp/releases/tag/b13075)
