# Models – Roster and Swapping

A checkmark and an accent outline mark the model selected for its role. When inspecting another edition, look for the checkmark on the selected variant. Browsing does not switch models. Loading and unloading are separate from selection.

## Conversation tasks

Open **Models → By task** and choose **Conversation**, **Brain builder** or **Discord tools**. Open **API models**. For Brain and tools, **Choose model** opens the same picker with an additional **Installed** tab. Select a model, check **Thinking** where available and review **Apply model to**. Each row shows the current model. Only the task you came from starts on **Apply**. Turn on more tasks to assign the same model to them. **Cancel** discards the draft. Studio stores independent Brain and tools choices in the profile’s conversation-tasks.json file. Keys stay in the regular credential store.

The [OpenCode picker](../../docs/STUDIO.md#opencode) lists the installation, provider and model together. The same model can use different thinking strengths when assigned independently.

To compare API response times before assigning a model, use [Test latency](../../docs/STUDIO.md#api-models). The short reply test measures provider speed. Evaluate tool support and extraction quality separately.

When Studio routes Brain through an assigned text model, a successful batch gets a second check for explicit English and German self-introductions and a limited vocabulary of favorite colors, games and hobbies. Only new lines can supply evidence. The same permission, exact quote, duplicate and review checks apply. The extra pass never substitutes for failed extraction.

![Brain builder with a sample OpenCode list and task-specific confirmation](../../docs/media/kiku-task-picker.png)

- **Use Conversation** shares the current reply model. When changing API replies, leave a shared task on **Keep** to pin its previous model as a separate assignment. A pinned local text model uses a separate CPU worker. If a shared Lab voice cannot run independently, choose a separate text model for that task first or include it in the change.
- **Installed** lists local text weights, including those normally used for replies. Each independent local task starts its own CPU worker on demand. Allow RAM for each copy. Brain uses loopback port 8095 and tools use 8096. The regular local builder on 8082 remains available through **Local builder**. Workers are listed separately in **Loaded models**.
- A missing provider key or local file blocks that assignment. A request failure never switches the task to another model. A catalog entry alone does not guarantee structured output. Hosted extraction includes an explicit JSON example with the required fields. Discord planning uses the existing structured action format.
- Studio checks assignments across Overview, Call, Models, Voices, Test Center and Brain. Chat, AI Actions, Events and Autonomy show the Discord planning warning. A selected model can stay unloaded between calls. Missing files, missing runtimes and provider configuration issues require attention.
- Discord planning needs a text route and usable structured output. Server permissions, opt-in and action confirmations still apply. Explicit commands and ordinary chat remain available with planning off.
- Sharing for Brain requires the Brain service started by Studio. Start the selected local model or a verified dual-role Lab voice before processing. An independently started service keeps its own builder. An audio-only model cannot take these text tasks.
- The API receives permitted transcript text and recent transcript context, including pending work. Studio substitutes a speaker alias and excludes profile names, server and session identifiers and stored memory history from the structured input. Text can still identify people. Hosted extraction handles a single consenting speaker per scope. The service validates source quotes, permissions and the cursor before committing. A failed request does not switch to a different provider or advance the batch.
- Select **Local builder** to resume the ordinary builder or **Turn off** in Discord tools to disable model planning. Retrieval and optional embeddings remain independent.

## Kiku Lab

An interactive Windows installation with a trusted local preview runner shows **Models → Lab builds** for text experiments and the archive. **Library** returns to the regular model roster. The red **Not optimized yet** warning applies to every lab entry. An incomplete entry can be inspected without launching it. Opening the Lab starts no downloads and sends no messages to Discord.

Open **Voices → Lab voices** to choose a voice and open **Voice presets**. The family tabs show the number of entries. Studio remembers the preset and GPU budget for each model. **Live voices** returns to the regular voice picker. A lab preview leaves the active voice unchanged. The Echo Studio shortcut opens Echo Tiny, which has its own presets.

The **Backbone** line lists the roles a build can share. On the active Lab voice it shows the roles currently routed through the worker. **Voice only** means Kiku still needs a Conversation model. A shared role requires a compatible build and a successful runtime check. The voice must declare the role and answer the corresponding chat probe. A shared Conversation route releases the dedicated text worker and keeps the selected model as a fallback. Shared Brain alone still needs Conversation. A saved selection does not indicate allocated VRAM.

**Overview** shows which roles share the voice. **Check on load** means validation is pending. **Dedicated fallback** means a separate worker is needed. **Loaded models** shows running workers. External endpoints are left alone.

![Overview with a simulated Lab worker handling both speech synthesis and conversation](../../docs/media/lab-routing.png)

This preview simulates a verified Conversation route. Tests used a simulated worker and local HTTP requests. It does not certify any installed voice as a chat model.

![Three Echo model cards comparing disk, memory, first token, first audio and RTF in a demonstration catalog](../../docs/media/kiku-lab.png)

### Use a Lab voice in calls

1. Choose **Cascade** for a Discord call or a local microphone session.
2. Open **Voices → Lab voices**. Each compatible card has a **Use** button for its last saved preset and GPU budget. To change either, open **Voice presets**. Fixed Echo Studio uses the installed local Drama 3 voice.
3. Read the red warning and select **Use**. The button changes to **Active**. The selection persists across restarts. You can also switch voices during a connected Cascade call. Kiku stops the previous reply and clears its queued audio.
4. Choose another voice under **Live voices** to switch back. Exploring presets or generating a preview leaves the active voice unchanged. **Overview → Voice** follows the selected voice across both tabs. Conversation and Brain keep their existing models unless the voice worker passes the checks for that specific role.

Experimental workers can take a minute to load, use substantial GPU memory or fail to produce audio. Kiku warms the selected voice when joining Cascade and discards the warm-up audio. Switching during a call can delay the next reply while the new model loads. A missing runtime or recording requires you to restore it or choose another voice. Kiku never substitutes a speech API. Save new recordings and run previews outside calls.

### Add a personal reference voice

1. Open **Voices → Lab voices** and choose **Voice presets** on a compatible card.
2. Select **Add reference audio** and choose a local recording you have permission to use. Choose a file up to 20 MB. **Start at** accepts seconds, including fractions. **Preview clip** plays up to ten seconds starting there. Choose a section with at least two seconds of clear speech from one speaker. The local Fish runner detects the format from the recording and converts it to mono 44.1 kHz PCM. Common inputs include WAV, MP3, FLAC, M4A and Ogg.
3. Enter a voice name and the exact words in the selected clip. **Save reference** adds it to **Saved references**. **Save & use** also activates it for calls. The first import can take several seconds. The selected reference becomes available to compatible Lab models on this Windows account.
4. Type a short sentence and choose **Generate sample**, then **Play sample**. **Play reference** plays the saved recording. Choose a built-in preset to switch back. Each model remembers its choice.

The local reference runner stores a converted clip, transcript and encoded voice under `%LOCALAPPDATA%\Kiku\Lab\references`. **Edit** lets you rename the recording or correct its transcript without re-encoding it. Use **Save changes** or **Save & use**. **Delete → Remove reference** deletes the entry across the Lab. Your original file and previously generated samples remain. Reference controls are hidden for incompatible runners, fixed voices and archived models. Switch away from the active call reference before removing it.

**Conversation** supports a manual prompt, adaptive style or a hybrid of both, plus adapter strength. Adaptive mode ignores the saved manual prompt until you switch back. **Voice** uses a reference preset and a GPU budget. Generate a short sample, then use **Play sample** to listen. Cold starts can take a minute. End any call and use **Unload** if other models occupy the required memory. The runner must enforce its own resource and call checks.

<details>
<summary>Voice preset editor and benchmark definitions</summary>

![Voice preset editor with a saved recording, Edit, Delete, GPU budget and Use](../../docs/media/kiku-lab-voice.png)

- **Package** counts the variant's own weights. **With base** includes required shared weights once, in decimal GB. A shared runtime profile needs no additional checkpoint. These numbers exclude caches and temporary files.
- **VRAM** shows the range of peak worker reservations. **RAM** shows the range of sampled worker memory in GiB. System usage, additional programs and the free memory needed to start a worker may be higher. Logical reads can include cache hits.
- **TTFT** measures the first text token for conversation or the first generated audio code for synthesis. **First audio** measures the first PCM block before playback. **RTF** divides generation time by audio duration. Values below 1 indicate faster than real time.
- Cards show medians across the recorded runs on the named device, excluding model loading. **n** counts observations. The editor uses measurements for the selected budget when available. **Estimate** uses a related configuration and **—** indicates missing data. Model cards read local benchmark summaries without running inference. Screenshots show a demonstration catalog.

</details>

The local library calls Drama 3 **Kiku Echo Studio** and S2-Pro **Kiku Wave Pro**. Existing voice selections and download paths carry over. Lab builds with a fixed memory or reference profile hide the corresponding control.

Studio saves the active lab tab, selected entry, mode, prompt, strength, preset and budget in the Windows user's local preferences. Settings are plain text. Keep credentials out of the prompt. Clear session discards the in-memory context, input and response. Voice runners can keep local text and audio files for diagnostics. A missing model cannot silently select another one.

### Local runner contract

Studio looks for `catalog.json` and `preview.ps1` in `%LOCALAPPDATA%\Kiku\Lab`. Only install a runner you trust. It executes as your Windows user when you request a preview. The catalog cannot supply executable paths. It contains a `models` array with unique IDs, names beginning with `Kiku `, a kind of `conversation` or `voice`, descriptive detail and a boolean `ready`. Restart Studio to pick up changes.

A row can supply a short `family` and `format`, `weightBytes` including dependencies, and `ownBytes` for the package. An optional `presets` array contains pairs of `id` and `name`. IDs use ASCII letters, digits and hyphens. The selected ID is sent as `voice`. Set `reference` to false for fixed voices or provide an empty list. Older catalogs with reference support and no preset list keep IDs 1 and 2. Set `budget` to false to hide GPU budget selection.

A runner with a reference bank can opt in using `customReference: true` on a ready voice with built-in presets. Reserve IDs of the form `ref-` followed by 32 lowercase hexadecimal characters. For a version 1 request with `action` set to `import-reference`, validate `model`, `name`, `transcript` and the local `path`. Publish a completed `references/<id>/metadata.json` with `id` and `name` before returning `message` and `reference` (the ID). Store all audio locally. For `play-reference` and `remove-reference`, resolve only a known `voice` ID within the reference bank. Return `message` and, on successful removal, `removed` (the ID). Normal synthesis passes the saved ID as `voice`. Reject missing IDs and unsupported models.

#### Optional local call worker

Only enable `calls: true` on a ready voice with a compatible `call.py` next to the catalog. Studio uses the configured local VoxCPM2 Python environment and invokes the worker with `-u -I -B`, followed by the script path, model ID, voice ID and budget in GiB. The fixed worker must independently verify its local packages, available resources and reference IDs. Supported preset IDs are the digits 0 through 6 when listed by the entry. A custom recording uses the opaque ID documented above. A fixed budget ignores the last argument. The public source includes the adapter. Model-specific research workers and weights are separate.

Read one UTF-8 JSON object per line from stdin with `id` and `text`. Write one JSON response per line on stdout with the same `id`, `device` set to `cuda`, `rate` set to 44100 and `pcm` containing base64 mono signed 16-bit little-endian samples in whole 2,048-sample frames. Return `split: true` to retry an overlong phrase in smaller parts before playback, or an `error` string for a failed request. Keep diagnostic output on stderr and exclude private text and audio. Calls use short completed phrases. Card timings measure the underlying research runs and do not predict end-to-end call latency.

Isolated CUDA checks used Echo Tiny with an imported synthetic recording and Wave Fast with a built-in preset. Simulated tests cover a mid-call switch and cancellation. These checks did not place a Discord call or record a microphone.

#### Saved recordings and shared text roles

For `preview-clip` and `import-reference`, accept a local `path` and nonnegative `clipStart` in seconds. Use the same audio window for both. The preview is temporary. For `edit-reference`, accept only a known recording ID in `voice` plus `name` and `transcript`. Preserve the recording and code files. Replace metadata atomically and return the same `reference` ID. The next synthesis reads the updated transcript.

Opt in only after validating each text role with the actual checkpoint. A compatible catalog entry and its warmed worker both declare `sharedRoles` as an array containing `dialog`, `brain` or both. Each role must pass a JSON request over the same process pipe. Requests include `op` set to `chat`, a unique `id`, `role`, `messages`, `temperature`, `max_tokens` and optional `response_format`. Return the matching ID and role, a string `content` and `finish` set to `stop`. Support cancellation by ID and isolate context between requests.

Kiku serves verified roles locally on the existing loopback chat ports, 8081 for conversation and 8082 for Brain. Explicit external conversation endpoints keep priority. An active shared role appears in Overview and uses the voice process in place of its dedicated model. A failed capability check leaves that role on the dedicated path. The current Echo and Wave call workers are voice-only. A separate conversation adapter does not qualify them for sharing. Both roles were tested with a simulated worker. No hardware savings are claimed.

Optional `stats` contains `device`, `estimated`, `count`, two-element ranges `vram` and `ram` in GiB, `ttft` and `pcm` in milliseconds, `rtf` and optional logical `reads` in MiB. The optional `budgets` object maps 4, 6 or 8 to summaries with the same fields. Only set `estimated` to false when the measurements match the profile.

The local runner reads a single UTF-8 JSON object from standard input with `version` 1, `model`, `mode`, `prompt`, `strength`, `voice`, `budget`, `text`, `context` and `play`. Return one JSON object with a string `message` and optionally an opaque `context` or a local `audio` identifier. Playback requests pass the identifier in `play`. Validate all inputs and reject paths outside your own output directory. Return a failure exit code on errors. No runner, account data or model artifacts are bundled.

**Goal:** One roster of every local model the interface can load, grouped by role, swappable at runtime without restarting the bot.

**Related documentation:** [PIPELINES.md](PIPELINES.md) (`which roles a pipeline needs`), [BRIDGE.md](BRIDGE.md) (`activate endpoint`), [UI.md](UI.md) (`model cards`), [ROADMAP.md](ROADMAP.md).

Open **Models** from Overview or the Workspace group in the sidebar. In Cascade, the microphone marks **Speech recognition** and the speech bubble marks **Conversation**. Brain and embedding components follow those groups. Open **Voices** to download local voices, configure an API or change the voice preset.

Use **Loaded models** in the library to inspect running workers and available unload actions in Test Center. Use **Models** there to return to the library.

## Qwen3.5 4B Abliterated

Open **Models → Conversation → All models → Qwen3.5 4B** and select **Abliterated · Q6_K**. The download arrow installs the 3.46 GB GGUF in its own directory. Select **Use** to activate it. The standard Q6_K, standard Q8_0 and Heretic Q8_0 files and settings remain available. Selecting a chip only changes the card.

[Huihui](https://huggingface.co/huihui-ai/Huihui-Qwen3.5-4B-abliterated) modified the Qwen3.5 4B weights. [mradermacher](https://huggingface.co/mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF) published the [Q6_K file](https://huggingface.co/mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF/blob/9d3aebb998fcf084086a3d1c60c31035fcfbf8e1/Huihui-Qwen3.5-4B-abliterated.Q6_K.gguf) under Apache 2.0. Kiku pins the revision and checks SHA-256. This is a community model with modified refusal behavior. The full GPU estimate of 4.5 GiB is a planning value. Actual allocation depends on context and offload settings.

This edition requires manual selection and uses the ordinary llama.cpp Conversation path. The experimental multi-token prediction settings for standard Q6_K do not apply. See the [isolated conversation comparison](../../docs/CONVERSATION-RATING.md) for scores and limitations.

![Qwen3.5 4B showing the checkmark on Heretic Q8_0 while inspecting the source, GPU estimate and rating for Abliterated Q6_K in a demo workspace](../../docs/media/qwen35-editions.png)

## Conversation ratings

**Models → Conversation → ↓ Kiku rating** orders the current filter by overall score. Choose a skill to rank by its score out of nine. Ties use the overall score, then the model label and ID. A tested zero appears above **Unrated**. Studio matches each review to the catalog ID and GGUF checksum. Other quantizations keep their own results.

The scores ship with the catalog. Opening the ranking starts no inference or downloads. The tests cover English group dialogue with scripted speakers. They do not measure voice quality, latency, memory retrieval or Discord audio. [Review the scenarios and scores](../../docs/CONVERSATION-RATING.md).

## Small conversation models

Choose **Models → Conversation → 1–3B** for the four small model families. Pick an edition on its card, use the download arrow and choose **Use** after installation. The arrow applies to the selected edition only. The existing Ministral Q8 keeps its installation directory and saved ID. Switching filters does not switch the active model.

| Model | Downloads and pinned sources |
| --- | --- |
| LFM3 1.7B | [Original, Abliterated and Uncensored](#lfm3-17b-for-conversation) |
| MiniCPM5 2B | [Original · openbmb · 1.56 GB](https://huggingface.co/openbmb/MiniCPM5-2B-GGUF/tree/8ad02b786ab81e33d465e1c80562640c55ab2877) · [Abliterated · Abiray · 1.56 GB](https://huggingface.co/Abiray/MiniCPM5-2B-heretic-abliterated-GGUF/tree/c153cc60bed0471d7d26feb02f999a887851a81b) · [Heretic · saidutta69 · 1.56 GB](https://huggingface.co/saidutta69/MiniCPM5-2B-heretic/tree/fa1d11ea8c18392874f2801603a9a282ba31ab12) |
| Ministral 3 3B Instruct | [Original Q4 · mistralai · 2.15 GB](https://huggingface.co/mistralai/Ministral-3-3B-Instruct-2512-GGUF/tree/eb599d408350ea2bb60452cb86be7c7b2fc28227) · [Unsloth · unsloth · 2.15 GB](https://huggingface.co/unsloth/Ministral-3-3B-Instruct-2512-GGUF/tree/7564922f37fa5bbb62b87f09a55c12f1f91d7a6a) · [Abliterated · mradermacher · 2.15 GB](https://huggingface.co/mradermacher/Ministral-3-3B-Instruct-2512-BF16-3MPER0RR-abliterated-i1-GGUF/tree/4ccb377f6af1de36cc143f5a61bd60418a341ba9) · [Original Q8 · mistralai · 3.65 GB](https://huggingface.co/mistralai/Ministral-3-3B-Instruct-2512-GGUF/tree/eb599d408350ea2bb60452cb86be7c7b2fc28227) |
| Granite 4.2 3B | [Original · ibm-granite · 2.24 GB](https://huggingface.co/ibm-granite/granite-4.2-3b-GGUF/tree/c40945d71cd90f249a56985e8155551a9188dc30) · [Abliterated · mradermacher · 2.24 GB](https://huggingface.co/mradermacher/granite-4.2-3b-abliterated-i1-GGUF/tree/b9e85b59e0d52bdc9608acd4b6381d7ae771f353) |

New files use Q4_K_M or importance-matrix i1-Q4_K_M. The Unsloth option is the Ministral Instruct conversion. The two MiniCPM5 community files have different publishers and checksums. Granite 4.2 3B and Granite 4.0 H Tiny are separate families. Community model names do not guarantee a particular answer or tool behavior.

The card estimates GPU memory from the full file size and runtime overhead. Other workers need additional memory. Kiku verifies file sizes and SHA-256 digests on download. The links and digests were checked against Hugging Face metadata. UI tests select all twelve editions, and worker startup tests use simulated processes. The eight new downloads have not been benchmarked as a group.

![Studio showing four small Conversation families and their independent download options in a demo workspace](../../docs/media/kiku-small.png)

## LFM3 1.7B for Conversation

In **Models → Conversation → All models**, open the **LFM3 1.7B** card. Select an edition, click the download arrow and choose **Use** after installation. Each edition has its own file, checksum and installation status. Browsing these choices keeps the active conversation model unchanged. The **Mixture of Experts** filter hides LFM3.

| Edition | Pinned GGUF source | Quantization | Download |
| --- | --- | --- | --- |
| Original | [LiquidAI](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/tree/cd0c74c575b5c416f3011b5b4c298077f26ca8c2) | Q6_K | 1.43 GB |
| Abliterated | [Vortecks · Heretic Abliterated](https://huggingface.co/Vortecks/LFM3-1.7B-Heretic-Abliterated-GGUF/tree/d41a069845366e4770c12c104c1dff19ce7fe853) | Q6_K | 1.43 GB |
| Uncensored | [AtomicChat · Uncensored](https://huggingface.co/AtomicChat/LFM3-1.7B-Uncensored-GGUF/tree/3ad712542eb9de349dbd28f2739b69c925cdec7d) | AD-Q6_K | 1.59 GB |

Use a recent llama.cpp build with LFM3 support. The card estimates full GPU memory by rounding the download up to the nearest 256 MiB and allowing another 2 GiB for context and runtime. Other voice components use additional memory.

The two community editions use different weights. Their names describe the publishers' modifications and do not guarantee specific behavior. Review each provider's model card and the [Liquid license](https://huggingface.co/LiquidAI/LFM3-1.7B/blob/main/LICENSE) before using or redistributing the weights. Kiku only provides download links.

**Validation in v0.40.0.** All three pinned files passed SHA-256 verification. Each was loaded separately through Kiku's local CUDA text manager and answered two short English prompts through Cascade with a synthetic speaker. The Abliterated edition appended an extra speaker label in one reply. This check covered text streaming only. It did not assess Discord playback or Brain tool reliability.

![LFM3 edition buttons and the Use action in a Studio demo with synthetic installation state](../../docs/media/kiku-lfm3.png)

## Mixture of Experts for Conversation

In **Models → Conversation**, select **Mixture of Experts** to see just these five families. Select an edition, click the download arrow on that card, then choose **Use** after the download finishes. The filter only changes the view. Each edition has its own file, even when publishers use the same filename. A new installation keeps the existing default. These optional downloads require a recent local llama.cpp runtime.

| Family | Routed experts per token | Original | Unsloth | Abliterated |
| --- | --- | --- | --- | --- |
| Granite 4.0 H Tiny | 6 of 64 | [Q4_K_M · 4.23 GB](https://huggingface.co/ibm-granite/granite-4.0-h-tiny-GGUF/tree/240a43d5efe7bdcfa4205b0019bb95e4cc6e5315) | [Q4_K_M · 4.25 GB](https://huggingface.co/unsloth/granite-4.0-h-tiny-GGUF/tree/56b37fdc52891304726c4a0a8b140dd1fc1582d5) | [i1-Q4_K_M · 4.23 GB](https://huggingface.co/mradermacher/Huihui-granite-4.0-h-tiny-abliterated-i1-GGUF/tree/aa50e0d432f89b020a0d95a2684ce2d0741cf743) |
| LFM2.5 8B A1B | 4 of 32 | [Q4_K_M · 5.16 GB](https://huggingface.co/LiquidAI/LFM2.5-8B-A1B-GGUF/tree/49c14831707011e64d70b2ebd8462ba08d608434) | [UD-Q4_K_M · 5.32 GB](https://huggingface.co/unsloth/LFM2.5-8B-A1B-GGUF/tree/37563684c4a625e9958906fd924e15095cf9c896) | [i1-Q4_K_M · 5.16 GB](https://huggingface.co/mradermacher/Huihui-LFM2.5-8B-A1B-abliterated-i1-GGUF/tree/4cd84d7aa8abf9efd33e23602c7fd769150e9e8a) |
| LFM2.5 24B A2B | 4 of 64 | [Q4_K_M · 14.53 GB](https://huggingface.co/LiquidAI/LFM2.5-24B-A2B-GGUF/tree/d790f111166905bfb36a81e12a403701ac23a1ca) | [UD-Q4_K_XL · 14.88 GB](https://huggingface.co/unsloth/LFM2.5-24B-A2B-GGUF/tree/aacc77834f6aa568c93b4dbd6d295059736be98c) | [i1-Q4_K_M · 14.53 GB](https://huggingface.co/mradermacher/LFM2.5-24B-A2B-abliterated-i1-GGUF/tree/987332cd9fe316b7f593577e30a34e1660b24f26) |
| Gemma 4 26B A4B IT | 8 of 128 | [QAT Q4_0 · 14.44 GB](https://huggingface.co/google/gemma-4-26B-A4B-it-qat-q4_0-gguf/tree/d1c082be9cf3c8a514acf63b8761f4b41935842e) | [UD-Q4_K_M · 16.95 GB](https://huggingface.co/unsloth/gemma-4-26B-A4B-it-GGUF/tree/c099eb48e663fd284577b04978a94ffccb261841) | [i1-Q4_K_M · 16.80 GB](https://huggingface.co/mradermacher/Huihui-gemma-4-26B-A4B-it-abliterated-i1-GGUF/tree/00f632730d7c1b6999c86d4d6035fa0ce39483d8) |
| Qwen3 30B A3B | 8 of 128 | [Q4_K_M · 18.56 GB](https://huggingface.co/Qwen/Qwen3-30B-A3B-GGUF/tree/e4d4bafdfb96a411a163846265362aceb0b9c63a) | [Q4_K_M · 18.56 GB](https://huggingface.co/unsloth/Qwen3-30B-A3B-GGUF/tree/d5b1d57bd0b504ac62ae6c725904e96ef228dc74) | [Q4_K_M · 18.56 GB](https://huggingface.co/mradermacher/Qwen3-30B-A3B-abliterated-GGUF/tree/5eed9fdfc8dd2a614fa0f344befbb68d9e049978) |

**Original** is the model publisher's GGUF, already quantized. **Unsloth** is an alternative conversion. **Abliterated** uses community modifications distributed as GGUF by [mradermacher](https://huggingface.co/mradermacher). The latter can change refusals and answer quality. Check each repository's terms and upstream license before use, particularly [Liquid's LFM license](https://huggingface.co/LiquidAI/LFM2.5-8B-A1B). Kiku distributes a catalog and no weights.

Start with Granite or LFM2.5 8B on a 12 GiB GPU. MoE routing limits computation per token, but the full weights still need storage. The cards use decimal GB for downloads. The full GPU estimate rounds weights up to 256 MiB and adds 2 GiB for context and runtime. It excludes other workers and can vary with context length. For the three larger families, **Auto** uses CPU. Allow enough system RAM for the entire model plus context and other apps. A manual backend selection still takes precedence subject to memory checks.

All 15 file URLs, sizes and SHA-256 values were checked against Hugging Face metadata. Studio tests exercise edition selection and simulated worker launches. Generation quality, tool use, latency and actual memory consumption remain unverified.

![Studio showing the five Conversation families, selected editions and download sizes with synthetic status data](../../docs/media/kiku-moe.png)

## Compare setups

Open **Models → Compare setups** with the bot connected. Pick a profile, then compare **Best match**, **Option 2** and **Option 3** when available. Each tab shows the estimated extra VRAM. A row identifies the model, its device or device policy, installation state and any applicable local speed result. Studio refreshes the comparison about every 15 seconds while it is open.

| Profile | What moves a setup up the list |
|---|---|
| Balanced | Compatible selections already in use, followed by Nerve defaults and loaded models |
| Fast replies | Streaming, loaded models and saved speed tests. File transcription speed gets less weight because it omits the time saved by listening while someone speaks. |
| Voice quality | VoxCPM2, Voice Design, reference recordings and GPU synthesis. Listen to a sample to judge the result. |
| Gaming | Lower estimated GPU memory use. The comparison leaves at least 2 GiB free, rising to 3 GiB at 85% GPU utilization. A higher configured reserve still applies. |

**Filters** can limit results to installed models or to English or German. **Follow Studio** uses the configured language and per-model overrides. Every stage must share a language. Under Auto, a German-only voice may therefore appear alongside bilingual options. Checking a language here leaves your language settings unchanged.

### Keep the voice and change the rest

1. In Cascade, the first comparison keeps the installed GPU voice if no other model is pinned. Look for **Keeping VoxCPM2**. To compare voices, choose **Unpin**. To keep a different stage, use **Filters → Keep selection**.
2. Select **Multiple** for several microphones. This excludes the single-speaker native Nemotron worker. For a voice that accepts both descriptions and recordings, choose **Voice supports → Both**. Choose the active preset separately in **Voices**.
3. **GPU-capable voice** excludes CPU-only models and voices already running on CPU. A GPU-preferred worker can still fall back to CPU when it starts.
4. Choose **Use next call** to save recognition, conversation and voice together. This keeps Brain, voice presets and the active VoxCPM2 mode. No model is downloaded or started. The profile, filters and pin are temporary. Only the chosen models persist.

In Duplex the choices are individual speech models. **Load model** requests an immediate switch. Normal runtime and automatic memory safeguards apply. Keep using the model library for manual downloads and selections.

### Reading a comparison

**Extra VRAM** adds the estimates for components that have yet to load. **Left after reserve** subtracts that amount and the reserve from the latest free memory reading. The bar divides free memory into those three amounts. Loaded weights count once. Unloading another model never contributes hypothetical savings. Studio budgets 2,350 MiB for native Nemotron in Auto or CUDA and 6,656 MiB for VoxCPM2. Explicit CPU recognition uses zero VRAM in this estimate.

The fit count includes compatible choices with enough estimated memory even if some still need files or presets. Studio ranks ready setups first. A missing runtime, a pinned model, a language override or insufficient memory can leave no match. Review the explanation, change a filter or unload a conflicting worker via **Loaded models**, then refresh. Missing GPU measurements block applying a GPU setup. During calls, model changes and tests you can compare but cannot apply a new setup.

Speed tests are optional. A lower real-time factor (RTF) means less processing time per second of audio. Higher tokens per second mean faster text generation. First audio measures the voice worker when available. These values come from separate tests and cannot be added to predict call latency. A previous run may have used a different device. Gaming changes the comparison budget only. It does not detect games or guarantee a frame rate.

[Desktop example](../../docs/STUDIO.md#compare-setups) · [Local API](BRIDGE.md#model-recommendations)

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

- In a connected Cascade call, replace the recognizer, a Studio-managed
  conversation model or the voice. The current reply stops. **Loaded models**
  lets you unload a worker and **Resume models** restores the paused stages.
  Recognition and voice workers can start on the next turn. Set up any missing
  presets first. Qwen3-TTS Base needs reference audio and a transcript.
  [Voice setup](TTS.md) · [Call controls](../../docs/STUDIO.md#change-models-during-a-call)
- In Semi-full-duplex, load a compatible speech model to switch or resume.
  Change the architecture, run tests and apply entire setups between calls.
- Native Nemotron accepts a single live microphone. Select Parakeet v3
  for multiple speakers. **Models → Speech recognition** offers [Parakeet v3 for speech.cpp](https://huggingface.co/sakasegawa/parakeet-tdt-0.6b-v3-GGUF) in Q8_0 (668 MB) and F16 (1.26 GB). Both use CPU recognition on speech segments. Download and select the precision you want. Installing another variant leaves your current choice in place. The older Nemotron Q8 version uses speech.cpp.
- Both Parakeet files passed an isolated CPU transcription check on the same 5.17-second English clip. This check covers loading and transcription. It does not measure live Discord latency or compare recognition accuracy.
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

## Parakeet for Discord groups

Open **Models → By task → Speech recognition**. Run `.\setup\install-parakeet.ps1` from the installation folder if prompted. It reuses Studio's isolated Python 3.12 Nemotron environment. Download and select the desired checkpoint separately. Switching from an older Parakeet is optional. Kiku verifies downloaded files against pinned SHA-256 digests.

| Checkpoint | Speech in Studio | Files | Estimated GPU budget | During a call |
| --- | --- | --- | --- | --- |
| [Moondream Parakeet Ultra](https://huggingface.co/moondream/parakeet-ultra) | German and English | 1.26 GB | 2,400 MiB | Final transcript after a pause |
| [NVIDIA Parakeet RNNT 1.1B](https://huggingface.co/nvidia/parakeet-rnnt-1.1b) | English | 4.28 GB | 3,400 MiB | Larger English recognizer |
| [NVIDIA Multitalker Parakeet Streaming 0.6B v1](https://huggingface.co/nvidia/multitalker-parakeet-streaming-0.6b-v1) | English | 2.49 GB | 2,400 MiB | Interim text during speech and a final transcript after a pause |

These experimental adapters use CUDA when available and CPU otherwise. Set `KIKU_PARAKEET_DEVICE` to `cpu` or `cuda` to override automatic selection. For a CPU-only environment, run the installer with `-CpuOnly`. CUDA uses BF16 where supported and FP16 otherwise. CPU inference uses FP32. Allow additional memory for the conversation and voice models. The estimates cover one shared recognizer and vary with hardware and utterance length.

Discord supplies separate streams. Kiku keeps the audio, timing and transcript of each eligible microphone separate, up to eight, with one shared copy of the weights. This allows overlapping utterances. Each contributes its own final result. Group reply policy still controls when Kiku answers. **Listen to everyone**, personal opt-outs and existing memory permissions still apply. Tell participants before enabling speech recognition.

For Multitalker, Kiku reads the pinned NeMo checkpoint locally, maps its FastConformer and RNNT weights into the Transformers streaming architecture and applies both speaker kernels in single-speaker mode per isolated input. Kiku refreshes provisional text on bounded audio windows during speech. It does not use a separate diarization model, cache-aware NeMo inference or identify different people sharing one mic. All three adapters use a microphone level threshold, a 460 ms silence boundary and a 20-second utterance limit. Noise and quiet speech can affect segmentation. Cold start and overlapping speakers can add latency.

Ultra and RNNT weights are distributed under CC BY 4.0. Multitalker weights are subject to the NVIDIA Open Model License. No weights are bundled with Studio.

On an RTX 5070, all three checkpoints recognized the two distinct English phrases on the correct input streams in an isolated two-speaker test using synthetic speech. Multitalker also emitted partial hypotheses. Ultra separately transcribed a German sample. These checks cover model loading, stream routing and transcription. They do not measure conversational accuracy or establish a speaker limit for a given GPU.
