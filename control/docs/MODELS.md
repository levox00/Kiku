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

## Kiku Nerve and upgrades

New installations fetch three pinned model repositories. Kiku verifies the
file sizes and SHA-256 digests. The total is 9.9 GB before Python libraries
and the llama.cpp runtime. `KIKU_INSTALL_NERVE=0` skips this installer step.
A saved selection, an existing installation or a configured dialogue, ASR
or SOV-Omni override also skips the automatic download.

| Selector | Default | Runtime |
| --- | --- | --- |
| Speech recognition | Nemotron 3.5 ASR Streaming 0.6B · native | Python 3.12, CUDA BF16 or CPU FP32 |
| Conversation | Qwen3 0.6B FP32 | llama.cpp, CPU when set to Auto |
| Voice | VoxCPM2 | Python 3.12, BF16-capable NVIDIA GPU |

For an upgrade, stop Studio and run the command below with Node.js and
Python 3.12 x64 installed. Rebuild and reopen Studio, then select the
three models separately. Saved preferences are preserved.

```powershell
powershell -ExecutionPolicy Bypass -File setup/install-nerve.ps1
```

Use `-RuntimeOnly` to install the runtimes and download weights later in
**Models**. Each component also has its own setup script under `setup`
(`install-nemotron.ps1`, `install-nerve-dialog.ps1`, `install-voxcpm2.ps1`).
The [Brain service](../../Brain_Cascade_Starter/README.md), CPU memory
model and embeddings remain separate. The default download includes none
of these optional components.

### Switching models

- End the call before switching components. Select another supported
  conversation model or an installed voice in the language you need.
  Qwen3-TTS Base needs a WAV and transcript. [Voice setup](TTS.md)
- Native Nemotron accepts a single live microphone. Select Parakeet v3
  for multiple speakers. The older Nemotron Q8 version uses speech.cpp.
- With native Nemotron, Kiku can privately generate text and prepare the
  first sentence for a solo speaker. It needs a Studio-managed dialogue
  model and a local Brain endpoint. The recognizer considers silence,
  recent speech and transcript changes. Only a matching final turn with
  the same context may use the draft.
- Set `KIKU_NERVE_DRAFT=0` in `.env` and restart to disable this early
  generation. `KIKU_NEMOTRON_DEVICE=cpu` leaves more VRAM for the voice.
  Other device values are `auto` and `cuda`.
- A configured `HARU_DIALOG_URL` takes precedence over local conversation
  models. Configure any `HARU_DIALOG_KEY` in the same source as that URL.
  External dialogue endpoints only receive confirmed turns.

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
