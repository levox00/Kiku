# Models – Roster and Swapping

**Goal:** One roster of every local model the interface can load, grouped by role, swappable at runtime without restarting the bot.

**Related documentation:** [PIPELINES.md](PIPELINES.md) (`which roles a pipeline needs`), [BRIDGE.md](BRIDGE.md) (`activate endpoint`), [UI.md](UI.md) (`model cards`), [ROADMAP.md](ROADMAP.md).

Open **Models** from Overview or the Tools group in the sidebar to browse the library. In cascade mode, the first three groups match the selectors in Test Center. The microphone marks **Speech recognition**, the speech bubble marks **Conversation** and the speaker marks **Voice**. Brain and embedding components follow those groups.

Use **Loaded models** in the library to inspect running workers and available unload actions in Test Center. Use **Models** there to return to the library.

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
- [x] Moshiko 7B – experimental `s2s` option for English. The on-demand BF16 download is converted to Q4_K by moshi.cpp on first load. Inference is unverified in Kiku. [Setup and storage](../../VOICE-MODELS.md#moshiko-7b)

### External audio models

- Salesforce SOV-Omni-1-Mini (Apache 2.0) is a manual download for external vLLM.
  Configure the vLLM endpoint to use it for English Cascade turns. Kiku sends
  completed audio segments and speaks the text reply with the selected TTS voice.
  [Setup and storage](../../VOICE-MODELS.md#salesforce-sov-omni-1-mini)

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

In **Settings → Runtime → Dialog Runtime**, open **Dialog model backend** and select **Auto**, **CPU**, **CUDA** or **Vulkan**.
The CPU preset runs local dialogue with two generation threads, four prompt
threads, and below-normal process priority. It keeps dialogue off the GPU.
The **GPU offload** menu offers **Full**, **12 layers**, **22 layers** and **26 layers**. Switching to CPU hides this menu and preserves your previous choice. [CPU replay results](../../docs/BENCHMARKS.md#cpu-dialogue-runtime-comparison)
The control app saves the runtime and GPU offload selection for the next local
llama.cpp load. Select **Full**, **12 layers**, **22 layers** or **26 layers**.
A layer limit places the remaining dialog layers on the CPU. End the call
and unload the dialog and Brain models before changing these settings.

For an explicit CUDA or Vulkan device, Kiku checks the free VRAM reported
by the runtime. When the catalog estimate exceeds available memory for a
partial offload, Kiku can use the installed `llama-fit-params` utility to
estimate the model, context and compute allocations for the selected
layer count. Kiku includes the configured reserve in both checks.
[llama.cpp memory estimation](https://github.com/ggml-org/llama.cpp/blob/b13075/tools/fit-params/README.md)

[Offload benchmarks](../../docs/BENCHMARKS.md#gpu-offload-with-the-integrated-cascade-profile)

Windows Vulkan setup uses the pinned
`setup/install-llama-vulkan.ps1` installer. Put the compatible Windows CUDA
build and its libraries under `vendor/llama.cpp`. Explicit runtime selection
checks that the corresponding device is available in that build.
These settings apply to Kiku's local model, while externally managed servers
use their own startup arguments. [llama.cpp build 13075](https://github.com/ggml-org/llama.cpp/releases/tag/b13075)

In an eligible solo call with local Qwen3.5 4B, Kiku prepares the
spoken conversation history when the caller starts speaking again.
This primes the prompt cache while the caller speaks. A finalized
transcript takes priority over an unfinished preparation.
[Prompt preparation benchmarks](../../docs/BENCHMARKS.md#prompt-threads-and-speech-start-history-preparation)

### Experimental Q6 multi-token prediction

Load the local **Qwen3.5 4B Q6_K** model, add `KIKU_DIALOG_MTP=1` to
the local `.env`, and restart Kiku. The model contains the prediction
head. Choose one of these profiles under **Settings → Runtime → Dialog Runtime**.

- **CPU.** The main and draft contexts stay on the CPU. Kiku checks that
  llama.cpp advertises the required options before enabling up to two
  proposed tokens. The local replay measured about 216 MiB more peak
  RAM and higher CPU time with MTP.
  [CPU voice-loop benchmark](../../docs/BENCHMARKS.md#q6-multi-token-prediction-on-cpu)
- **CUDA**, **26 layers.** Kiku checks VRAM for the draft context before
  enabling up to two proposed tokens. Standard decoding is used when
  there is room for the main context alone. The local replay measured
  about 228 MiB of additional dedicated VRAM at startup.
[Matched voice-loop benchmark](../../docs/BENCHMARKS.md#q6-multi-token-prediction-at-26-cuda-layers)
