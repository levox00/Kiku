# Kiku Discord Studio on Windows

[Back to the README](../README.md) · [Getting started](#getting-started) · [Kiku Nerve](#kiku-nerve) · [Desktop tour](#desktop-tour) · [Discord integrations](#discord-integrations) · [Voice moderation](#voice-moderation) · [How a reply works](#how-a-reply-works) · [Benchmarks](#benchmarks)

## Getting started

### Windows installer

Download **Kiku-Studio-Setup-vX.Y.Z.exe** from [GitHub Releases](https://github.com/levox00/Kiku/releases/latest). Open it to install Studio, Brain and the Rust Discord gateway for the current Windows user. Choose **Yes** for the default voice models or **No** to select models later. Setup uses Node.js, npm and FFmpeg and needs internet access. Installation is separate from Git checkouts. Open **Kiku Studio** in Windows Start. The app installs under `%LOCALAPPDATA%\Programs\Kiku Studio`.

If your checkout reports local edits, keep it intact. Close the old Studio and its bot before starting the installed copy. A fresh installation has its own profile. Do not copy an open database or run two bots on the same token. Installed copies update via the verified Windows asset.

### Developer checkout

Use 64-bit Windows 10 or 11 with a discrete NVIDIA GPU and a current driver
with Vulkan support. Install Git, Rust and the Windows C++ build tools. Keep
room for **9.9 GB of model files** plus two Python environments and their CUDA
libraries. The default VoxCPM2 voice requires CUDA with BF16 support. Setup can
use WinGet to install Node.js 22.13 or later, FFmpeg and Python 3.12 x64.

> [!TIP]
> To choose your own models from the start, set `$env:KIKU_INSTALL_NERVE='0'`
> in PowerShell before running the installer. Existing installations and
> configured external endpoints skip the default download automatically.

1. Clone the repository and run the installer in PowerShell.

   ```powershell
   git clone https://github.com/levox00/Kiku.git
   cd Kiku
   .\INSTALL.cmd
   ```

2. Skip this step for [local microphone](#local-microphone) calls.
   For Discord, create and install a bot in your server with the `bot` and
   `applications.commands` scopes. Give it **View Channel**, **Connect** and
   **Speak** in the voice channel you plan to use. Get the token from your
   application's **Bot** page in the [Discord Developer Portal](https://discord.com/developers/applications).
   [Discord bot setup](https://docs.discord.com/developers/quick-start/getting-started)

3. Build the Windows app from the repository root.

   ```powershell
   cargo build --locked --manifest-path control/Cargo.toml
   ```

4. Fresh installations start with [Kiku Nerve](#kiku-nerve), a local Cascade
   preset. To use a different stack, see **Alternative Cascade setup with
   llama.cpp and Piper** or **Duplex models and voices**.

5. Search Windows Start for **Kiku Studio** or open **`KIKU-CONTROL.cmd`**. Choose **Use microphone** for a local call.
   With a saved token, Studio starts the bundled bot automatically unless you
   disabled startup. To connect it, paste the token into **Connect Discord** and
   choose **Save and connect**. Leave **Server ID** blank for one server.
   If the bot belongs to several, enter the ID of the server for slash commands.
   You can return through **Settings → Connection → Discord bot**.
   Kiku checks the token and server with Discord before saving. Keep the
   local `.env` private because it holds the token in plain text.

6. Choose the model and available quantization in **Models**. All variants
   use the same launcher. Haru-4B uses Q6_K. Previous Haru selections for
   Q4, Q5, Q8 and PyTorch map to Q6_K.

**Upgrading to v0.29.1** · After your call, close Studio and the bot. Rebuild as in step 3 to update both audio pickers. Saved references and the `wavPath` setting still work.

**Upgrading to v0.33.0** · Rebuild Studio as in step 3 after closing the application. Existing setups require no migration. [Kiku Lab](../control/docs/MODELS.md#kiku-lab) appears only on Windows accounts with a local preview catalog. The **Voices** tab also offers a Lab preset browser when the catalog contains compatible builds. Compatible local runners can now import [reference voices](../control/docs/MODELS.md#add-a-personal-reference-voice). The active call voice stays unchanged until you choose **Save & use** or [Use](../control/docs/MODELS.md#use-a-lab-voice-in-calls). This requires a compatible local call worker.

**Upgrading to v0.28.0** · Finish your call and close Studio and the bot. Update the source and build once as in step 3. Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\setup\start-menu.ps1` to add **Kiku Studio** to Start. Future stable releases appear in the [Studio updates dialog](../control/docs/UI.md#studio-updates).

**Upgrading to v0.16.0** · End calls and close Studio and the bot. Update the source, rebuild as in step 3 and reopen `KIKU-CONTROL.cmd`. Keep your data. [Autonomy](../control/docs/AUTONOMY.md) starts off. It only tracks new actions after you enable timers.

**Upgrading to v0.27.0** · After your calls finish, close Studio and the bot. Update the source, rebuild the desktop as in step 3 and reopen `KIKU-CONTROL.cmd`. Keep your existing models, settings, memories and voice presets. Existing Drama 3 registrations stay on the model drive. [A second SSD](#optional-ssd-cache) is optional.

**Upgrading to v0.14.0** · Finish any call, close Studio and stop any
separate bot process. Update the source, rebuild as in step 3 and reopen
`KIKU-CONTROL.cmd`. Your rules, points and friendships carry over. Choosing
a server in **Discord → Moderation → Rules** opens its
[permission report](../control/docs/UI.md#actions-and-permissions). Viewing
the report requires no extra moderation privileges.

<details>
<summary>Upgrade notes for older versions</summary>

**Upgrading to v0.12.0** · Finish any call, close Studio, stop any old
`START.cmd` session and rebuild as in step 3. Keep your `.env`, models and
data. Open `KIKU-CONTROL.cmd` once. To run the bot separately, switch off
**Start with Studio** or set `KIKU_DISCORD_AUTOSTART=0` before launch.
`START.cmd` remains available for manual startup and console diagnostics.
[Setup and startup controls](../control/docs/UI.md#connect-discord)

**Upgrading to v0.11.0** · Keep your data directory, restart the bot and
rebuild Studio as in step 3. Reopen `KIKU-CONTROL.cmd`. Your rules, points
and friendships carry over. The new integrations start off. Direct mentions
work with the default intents. [Optional intents and model setup](../control/docs/DISCORD.md)

**Upgrading from v0.10.0 to v0.10.1** · Close Studio, rebuild it as in step 3
and reopen it. The new Kiku Waifu backdrop uses your existing appearance
settings. You can leave the bot running.

**Upgrading to v0.10.0** · Keep your data directory, restart the bot and
rebuild Studio as in step 3. Existing voice rules keep their actions and
enabled state. Select **Points** under **Serious action** to try escalation.
No new Discord permissions are required unless you use new actions.

**Upgrading to v0.9.1** · Close Studio, rebuild it as in step 3 and reopen it.
If you are upgrading from before v0.9.0, restart the bot as well. A connected
call now shows the large avatar only inside **Kiku Waifu**. If you are working
in another tab, you stay there. Your **Auto call view** preference carries over.

**Upgrading to v0.8.2** · Keep your data directory, restart the bot, rebuild
Studio as in step 3 and reopen it. On first startup Kiku combines previous
friendship scores and call totals by Discord account. If you disabled banter
on any server, it stays off across all servers on this installation.
Check your **Funny** threshold in preview. The combined score can qualify
someone who was below the minimum on an individual server.

**Upgrading to v0.8.0** · Restart the bot and rebuild Studio as in step 3. The
[optional Kiku Waifu viewer](../control/docs/KIKU_WAIFU.md) runs only after you
choose a local model and start its service. Existing voice setups need no viewer.

**Upgrading from versions before v0.3.1** · Point existing bot shortcuts to `START.cmd` and
desktop shortcuts to `KIKU-CONTROL.cmd`. Keep your existing `.env`,
`data` and `models` directories in place. [Windows quick start](../START_HERE.txt)

</details>

<details>
<summary>Alternative Cascade setup with llama.cpp and Piper</summary>

The launcher installs speech.cpp for speech recognition. For a fresh Vulkan
llama.cpp and Piper setup, install Python 3.12 and run these commands from the
repository root after `INSTALL.cmd`.

```powershell
powershell -ExecutionPolicy Bypass -File setup/install-llama-vulkan.ps1
py -3.12 -m venv .venv
.\.venv\Scripts\python.exe -m pip install piper-tts==1.9.0
```

After launching Kiku, choose **Vulkan** in **Settings → Runtime → Dialog Runtime**.
In **Models**, download and select **Nemotron 3.5 ASR Streaming 0.6B** and
**Qwen3.5 4B Q6_K**. In **Voices**, choose a Piper voice for your language. **Kristin (Piper)**
is an English option. End the call and unload the dialogue and Brain models
before changing the dialogue runtime or GPU layers.
[CUDA and GPU offload settings](../control/docs/MODELS.md#dialog-gpu-offload) · [Other models and voices](../VOICE-MODELS.md)

Rerunning `INSTALL.cmd` with an existing `.venv` triggers the optional Haru
PyTorch setup.

</details>

<details>
<summary>Experimental options for solo Cascade</summary>

With CPU **Parakeet v3**, the continuation profile can join consecutive pieces
of speech across a short pause. The **Cohere Transcribe 2 Nano** profile runs on
CPU for German and uses Parakeet as its fallback. Both profiles are opt-in for
solo calls. The Test Center uses the recognizer selected for the speed test.
[Parakeet continuation setup](../control/docs/ASR-SIDECHANNEL.md#experimental-continuation-profile) · [Cohere Nano setup](../control/docs/ASR-SIDECHANNEL.md#experimental-cohere-nano-profile)

With Cohere Nano and local **Qwen3.5 4B Q6_K**, the optional dialogue draft
can use a tentative transcript to prepare a reply for German speech regions
from 350 ms to 8 seconds. Playback waits for confirmation.
[Dialogue draft setup](../control/docs/ASR-SIDECHANNEL.md#experimental-local-dialogue-draft) · [Local replay results](BENCHMARKS.md#integrated-local-dialogue-draft) · [Longer speech regions](BENCHMARKS.md#preparing-dialogue-for-longer-speech-regions)

</details>

<details>
<summary>Duplex models and voices</summary>

For Duplex, choose **Haru-4B Q6_K** in **Models**. Its weights are 5.61 GB and a
launch with Duplex enabled can download them if needed. PersonaPlex, Moshika
and Moshiko are English-language alternatives. Moshiko is experimental and uses
a manual 15.8 GB download of Kyutai's original weights. **Use** builds the
local Q4_K cache on first load. Reference-based voices have their own
requirements. [Model and voice guide](../VOICE-MODELS.md)

**External audio models** offers Salesforce SOV-Omni-1-Mini as an optional
62.8 GB download for a separate vLLM server. In English Cascade calls,
Kiku can send completed speech turns to that server and read the reply
using the selected Cascade voice. The BF16 deployment documented by
Salesforce uses an 80 GB GPU.
[External runtime setup](../VOICE-MODELS.md#salesforce-sov-omni-1-mini)

</details>

For an offline Cascade check, open **Test Center → Voice speed test** and choose
a local voice. Use **Choose test audio** to select a recording up to 120 seconds. [Test Center guide](../control/docs/TEST_STUDIO.md)

<details>
<summary>First Discord call checklist</summary>

- [ ] Join a voice channel where the bot can connect and speak.
- [ ] Run `/join`, say a short sentence and listen for Kiku's reply.
- [ ] Run `/leave` to end the session.

</details>

## Kiku Nerve

Under **Models → By task**, choose what you want to change. **Speech recognition** listens, **Conversation** answers, and **Voice** reads the reply. Choose **Brain builder** for organizing memories. A conversation model can answer with retrieved memories without being the builder. **Discord tools** lets you choose which model interprets requests and links to the server permissions. Tool execution depends on structured output and server settings. **Library** opens the full catalog.

For multiple people in Discord, [compare Parakeet models](../control/docs/MODELS.md#parakeet-for-discord-groups) and tell participants before enabling recognition. The first call loads
the selected workers. Allow extra time for the voice to warm up.

| Stage | Fresh installation | Another option |
| --- | --- | --- |
| Speech recognition | Nemotron 3.5 ASR Streaming 0.6B · native | Parakeet v3 for multiple speakers |
| Conversation | Qwen3 0.6B FP32 on CPU with Auto | Qwen3.5 4B Q6_K with a compatible llama.cpp backend |
| Voice | VoxCPM2 on CUDA | Qwen3-TTS 1.7B Base with a reference and its transcript |

In a solo call, native Nemotron can start a local answer while it checks
whether you have finished speaking. Kiku holds the first spoken sentence
until the final words, audience, model choices and Brain context match.
Other recognizers can still run the usual Cascade. Brain has its own
[setup](../control/docs/MODELS.md#kiku-nerve-and-upgrades).
[How the prototype was timed](BENCHMARKS.md#nerve-pause-prediction)

Kiku can continue a spoken explanation after a brief “mhm”, “I see” or “ah, okay”. With Parakeet, this works in local and Discord calls, including groups. Native Nemotron supports it in private calls. A correction like “mhm, but I meant the other one” still interrupts. [When playback resumes](../control/docs/PIPELINES.md#short-listener-responses)

In **Voices**, use the built-in Voice Design, save a new description or
select **Reference audio** and import an authorized 1–30 second clip up to 20 MiB.
Both modes use the same VoxCPM2 download. FFmpeg and FFprobe create and verify
a local 16 kHz mono WAV copy for VoxCPM2. The original stays unchanged. Use a single audio track
without video. [Formats and per-model requirements](../control/docs/TTS.md).
This preview uses synthetic workspace data.

[![VoxCPM2 reference audio importer showing automatic conversion while Voice Design remains active](media/kiku-reference-audio.png)](media/kiku-reference-audio.png)

<details>
<summary>Design a voice from a description instead</summary>

[![VoxCPM2 Voice Design editor with a selected example preset](media/voxcpm2-voice-design.png)](media/voxcpm2-voice-design.png)

</details>

### Local S2-Pro

**Built with Fish Audio** · [S2-Pro checkpoint](https://huggingface.co/fishaudio/s2-pro/tree/1de9996b6be38b745688de084d87a5633f714e4e) · [Fish Audio Research License](../licenses/fish-audio/S2-Pro.md) · [Notice](../NOTICE)

The local S2-Pro voice runs in Cascade without a Fish API key. The model license permits research and non-commercial use. Commercial use requires a separate license from Fish Audio. Review the terms before downloading. The [Fish Audio API](#speech-apis) is a separate hosted service.

[![S2-Pro in the local voice selector with memory requirements, using sample data](media/kiku-s2-pro.png)](media/kiku-s2-pro.png)

1. Allow **10.25 GiB on disk** for the model files including the codec. Leave **8 GiB free VRAM** and **10 GiB available RAM** before starting. Use NVIDIA CUDA with BF16 support. Budget separately for the Python environment, speech recognition and dialogue.
2. Install the [Fish Speech checkout and CUDA Python dependencies](#local-drama-3) described in steps 2 and 3 of the Drama 3 setup. You can reuse that environment. Skip the Drama 3 registration and weights if you only want S2-Pro.
3. From the Kiku folder, register the environment for S2-Pro. Change the example paths to match your installation. Use `--packages` for any additional trusted dependency folders.

~~~powershell
node setup/configure-drama3.mjs --model s2-pro --python .venv-drama3/Scripts/python.exe --fish vendor/fish-speech
~~~

4. Restart Studio and the bot. In **Voices → Choose local voice**, download **Kiku Wave Pro · S2-Pro**. For an existing checkpoint, add `--weights "D:/Models/s2-pro"` to the registration command and skip the download. If the identical codec is already in another directory, add `--codec "D:/Models/drama-3/codec.pth"` together with `--weights`. The helper checks file hashes before saving the configuration. The remaining S2-Pro files occupy about 8.51 GiB when the codec is shared.
5. In **Voices → Choose local voice**, select **Kiku Wave Pro · S2-Pro → Use**. Test a short English or German sentence with **Models → Speed test**. The first request loads the worker. Use **Loaded models** to unload it when finished.

The generator runs in FP16 with a BF16 audio decoder. All 36 main layers and four fast layers run on CUDA. Kiku keeps the weights of 15 main layers in system RAM and transfers about **2.82 GiB per generation step** to the GPU. The same buffer is reused. PCIe speed affects synthesis time. After loading, Kiku does not explicitly page S2-Pro weights from SSD. The worker returns a complete clip. It supports up to 400 characters, 256 prompt positions and 256 generation steps. Use short sentences. A missing end marker discards the clip. Voice design, reference recordings and live streaming are unavailable for this local adapter.

**Validation** used a local copy of the pinned checkpoint. A CPU check matched all 4,561,852,416 parameters by key and shape and tokenized three prompts. The adapter processed 92 recorded audio frames and their end markers with the sampler replaced by a replay. Isolated tests exercised layer swapping and rejected invalid frames. The new worker has not been tested end to end on CUDA or in a Discord call. In an earlier, separate RTX 5070 lab run with the same FP16 placement, a warm English clip took about 2.9 seconds to generate per second of audio. The lab used a different playback path.

### Local Drama 3

**Built with Fish Audio**. Kiku runs the [40-layer Drama 3 checkpoint](https://huggingface.co/fishaudio/drama-3) on demand. The [Fish Audio Community License](https://huggingface.co/fishaudio/drama-3/blob/78e5ab79e49aa9a25abe8799eff2c4d73a1c3216/LICENSE) applies to the separately obtained Fish materials. Review it before downloading or using the model. Kiku ships its own adapter and does not bundle Fish code or weights.

[![Local voice picker showing the separate Drama 3 and API choices, using sample data](media/kiku-drama-3.png)](media/kiku-drama-3.png)

The **Local** option works offline after setup. It supports short English and German text in Cascade. The worker keeps all 40 layers, reads the selected FP8 experts from a fast SSD and runs the BF16 decoder on CUDA. It returns a complete clip. It has no reference input, voice design, API fallback or streaming playback. The voice can change between sentences. For live calls, keep the default VoxCPM2 voice.

**SSD offloading** means that the worker continues to request weights while generating speech. Its RAM cache holds up to **4.5 GiB** of experts. Replaying four English and German routing traces through the Studio cache logic with an empty 4.5 GiB cache per clip produced **17–44 GiB of logical reads** for clips lasting about 1–3.5 seconds, including text processing. These estimates count requested weight bytes. Windows caching can reduce physical SSD reads, and less available RAM can increase requests. This traffic does not increase the size of the model on disk.

1. Allow **41.5 GB** for weights, plus space for the separate runtime and cache. Use an NVIDIA GPU with FP8 support (SM 8.9 or newer), about **9 GiB free VRAM** and at least **10 GiB available system RAM** before starting the voice. Leave room for the rest of the pipeline. Choose **Loaded models** to release unused workers.
2. Install a trusted [Fish Speech checkout](https://github.com/fishaudio/fish-speech/tree/0f8a12e8a651062fdee9c33a894bdccd3a8513f1) and a separate CUDA Python environment. Pin the checkout shown below. The tested Windows environment used Python 3.12, PyTorch and torchaudio 2.11.0+cu128, Triton Windows 3.6.0.post26, Hydra Core 1.3.8, descript-audio-codec 1.0.0, tokenizers 0.22.2 and psutil 7.2.2. Windows needs a compatible Triton build. Installing only the model files is insufficient.
3. From the Kiku folder, register your environment with the local helper. Adjust the example paths to your Python executable and Fish Speech source folder. The helper checks imports and CUDA FP8 support. Supply any separate dependency directories with repeated `--packages` arguments. Only point it at trusted local code.

~~~powershell
git clone https://github.com/fishaudio/fish-speech.git vendor/fish-speech
git -C vendor/fish-speech checkout --detach 0f8a12e8a651062fdee9c33a894bdccd3a8513f1
node setup/configure-drama3.mjs --python .venv-drama3/Scripts/python.exe --fish vendor/fish-speech
~~~

4. Restart Studio and the bot. In **Voices → Choose local voice**, download **Kiku Echo Studio · Drama 3**. Kiku fetches only the pinned weights, configuration, tokenizer and license and checks the SHA-256 digests. If you already have the original files, append `--weights "D:/Models/drama-3"` to the registration command before restarting and skip the download. The helper verifies the existing directory and leaves its files in place. Re-run registration without that option to return to managed downloads. A custom Studio data directory can be passed via `--data`.
5. Select **Voices → Choose local voice → Kiku Echo Studio · Drama 3 → Use**. Test it alone with **Models → Speed test**. For a full Cascade test select the same voice in **Test Center**. The first request loads the worker. Requests are limited to 400 characters, 256 prompt rows and 256 generated frames (about 11.9 seconds). If the end marker is missing the clip is discarded. Cancelling an in-flight request releases this worker. **Loaded models → Unload** frees the idle worker.

**Validation** on an RTX 5070 with 12 GB and 32 GiB of system RAM used the local voice worker and existing external weights. One cold run of the voice speed test sentence took 42.48 seconds to return 3.48 seconds of audio, including process startup and loading. This is a single isolated worker measurement. With the same seed, “Found it.” and “Gefunden.” produced identical codes and 44.1 kHz PCM samples to the warmed full-model references before Kiku resampled the output to 24 kHz. This checks two short clips. A fresh installation, a complete new download and an end-to-end Discord call were not tested.

### Optional SSD cache

After selecting **Kiku Echo Studio · Drama 3**, open **Voices → SSD offloading**. By default all experts come from the model drive. Windows can offer another healthy fixed SSD when the storage provider identifies both physical disks and reports enough free space. A second partition on the same disk is ineligible. Leave at least 23 GiB free for roughly 20 GiB of data, checksums and a 2 GiB reserve.

![An example offer to create a cache on drive E or defer it](media/kiku-fish-ssd.png)

1. Choose **Not now** to keep using the model drive. **Check SSDs** repeats detection. Discovery creates no cache. The offer can return after restarting Studio.
2. Outside a call or preview, choose **Create cache on** with the drive letter you want. Kiku checks the physical drive again, copies the gate and up projections for 10,240 experts and verifies the new file with SHA-256. Keep Studio open until verification finishes. The source weights stay in place.
3. Choose **Split reads** to read each expert from both SSDs. **Model drive** reverses the selection. Changing the drive mode releases the idle Drama 3 worker. A missing, incomplete or corrupt cache falls back to original weights. A cache can reduce read latency, but verification and parallel I/O also cost time. No speedup is guaranteed.

The cache contains licensed weight data. Keep it private. On the local app data drive the folder is `%LOCALAPPDATA%/Kiku/Drama3/ssd`. For another destination look for `Kiku-SSD-Cache` at the drive root. Switching modes retains the cache. To reclaim the space, return to **Model drive**, close Studio and its host, and remove only the matching `.stripe` file listed in the profile's `drama3-local.json`. Run the original registration command again after removing the file to reset the registration.

For manual setup, append `--ssd E:/KikuCache` to the Drama 3 registration with `--weights`. Use existing folders on separate local SSDs. Adding a second `--ssd F:/KikuCache` splits the extra data into roughly 10 GiB per drive. This three-drive layout has been tested with synthetic files only. The setup command itself authorizes creation of those files.

**Validation** used a full verified cache on a second physical NVMe SSD. Reading 160 sampled experts across all 40 layers produced 480 MiB identical to direct reads. Synthetic tests cover missing and damaged files. These checks cover storage integrity. End-to-end speech performance with this new Studio reader and live Discord calls remain unmeasured.

### Fish text compatibility

![Separate Conversation and Brain building preferences with the current fallback models, using sample data](media/kiku-fish-settings.png)

**Conversation** and **Brain building** each save a preference per local Fish voice. **Dedicated** keeps the configured text model. **Share if verified** records a preference for a compatible version. It defaults on for conversation and off for Brain building. The current speech checkpoints have no enabled shared text route. Selecting either preference leaves the existing text models and endpoints intact. Kiku does not send prompts to the Fish API as a fallback.

In isolated local tests, Drama 3 and S2-Pro each passed **0 of 28** short text checks. Seven prompts covered instructions, arithmetic in English and German, a supplied fact, memory extraction, a greeting to ignore and a Brain tool request. Four prompt variants used greedy decoding with up to 24 output tokens. The test required a correct short answer or equivalent JSON and an end marker. A separate experimental S2-Pro Fast worker passed **0 of 14**. These results apply to the tested checkpoints and prompts. They do not measure voice quality. A model serving both text and speech would still need concurrent listening and speaking to support full duplex.

### Slang and inside jokes

A definition can come up in conversation without a teaching command. Try “Nee, bei uns bedeutet Waffel einfach Feierabend” or “Gurkenzeit ist unser Insider für die lange Ladepause.” With voice memory enabled and a working Brain builder, Studio saves supported proposals for review. The model evaluates free-form explanations. A second check catches common German and English patterns on Studio-routed models. Both the expression and meaning must be present in the same transcribed utterance. A fragment, question, simple request to repeat a word or joke without an explanation may produce nothing.

- Open **Brain → Kiku → Vocabulary → Slang** to see a term and its local meaning.
- Open **Brain → speaker → Communication → Inside jokes** to see that speaker's references.
- Select a pending memory, click **Review suggestion**, check **Source**, then click **Approve memory** to permit recall. A correction can produce a new suggestion. Review it separately.

The vocabulary view keeps the original speaker, evidence and audience restrictions. It does not publish definitions to other profiles. The desktop graph only loads memories from the authorized scope. A guest profile icon alone does not grant access to that guest’s memory. A live receipt may still show the category of an eligible caption. There is no automatic approval or retroactive import.

[![Demo of Kiku’s vocabulary, a speaker’s inside jokes and a German source in the review panel](media/kiku-brain-vocabulary.png)](media/kiku-brain-vocabulary.png)

### API models

In **Models → By task**, choose **Conversation**, **Brain builder** or **Discord tools**, then open **API models**. Only that task starts selected. Opening **API models** from the model overview starts with no task selected. For Brain and tools, **Choose model** also offers **Installed** local text models. See [task settings](../control/docs/MODELS.md#conversation-tasks) for CPU memory use and privacy.

When idle, filter the current catalog and click **Test latency**. Check the request count first. Each match across all pages receives one short request for “OK” without speech, prompts from your profile, tools or memories. Up to three requests run at once. Studio requests reasoning off where supported and allows 12 seconds per model. The provider may charge for each request, including requests already sent when you choose **Stop test**.

Studio ranks valid replies by total milliseconds. **First text** measures the first visible output, which can arrive much earlier. HTTP errors, timeouts and incomplete or unexpected replies cannot win. Run each provider separately to compare its fastest result. Switching providers stops an unfinished run. A single measurement depends on current load. A long prompt, tool request or speech synthesis can take longer. Test results leave task assignments unchanged.

Kiku labels participants inside the conversation prompt so that people with the same display name can correct their own statements. The temporary labels do not change anyone's Discord nickname. API replies are checked before voice playback. Empty responses and incomplete generations count as failures. Three consecutive dialogue failures pause replies for 15 seconds. [Rehearse a call with synthetic participants](CALL-REPLAY.md).

In Discord groups, API replies that take at least 1.2 seconds to start speaking get up to 1.6 seconds of opening speech protected from ordinary interruptions. An early interruption also protects the immediate replacement. Kiku keeps the newest eligible follow-up for up to 12 seconds and rechecks the audience before answering. This protection ends after 18 seconds at most. A direct stop or a change of listeners can still cancel the reply. The existing group address filter still decides what deserves an answer.

Kiku checks names against the current roster, aliases and clear English or German introductions. Corrections can replace a spoken label. Matching names are hints for dialogue only. Ambiguous mentions may need clarification. Changing listeners or ending the call clears the temporary labels.

When natural requests are enabled, Kiku can prepare a preview locally for explicit requests such as “Make a poll with these choices: Tea, Coffee, Water.” Existing permission checks and confirmation still apply. In voice moderation, recognized reports and quotations do not add points. If safety review is enabled, a matching report may appear in its history. Recognition depends on the transcript, including punctuation.

Under **Apply model to**, each task shows its current model. Set one or more tasks to **Apply**. Tasks on **Keep** retain their models, even when replacing a previously shared API reply model. To set three different models, repeat the selection once for each task. Review the provider and data disclosure before saving. Speech recognition, voice and permission settings stay in place.

1. For the recommended [9Router](https://github.com/decolua/9router) option, start the gateway on `127.0.0.1:20128` and connect TokenRouter in its dashboard. If your gateway requires authentication, put its gateway key in `KIKU_9ROUTER_API_KEY` in the local `.env` and restart Studio. Direct **OpenRouter** uses the key in **Settings → API keys**.
2. Opening the page fetches the provider's catalog. Select **Fetch models** to refresh. Search for `tokenrouter` or `deepseek`. **Free only** matches model IDs ending in `-free` or `:free`. This label is a search aid. Check pricing and fallback settings with the gateway or provider.
3. Choose a row and check the full route under **Selected**. Selecting a row only changes the draft. When idle, confirm with the button for the tasks you selected. For example, **Apply to Brain** leaves replies and Discord tools unchanged. To restore local replies, use **Models → By task → Conversation → Use local replies**.

Under **Selected**, use **Thinking** to configure the draft. **Auto** leaves the choice to the provider. **Off** requests no reasoning where available. **On** shows the available **Strength** options. Some OpenRouter models offer token budgets alongside effort levels. Choose one option. Higher settings can increase latency and cost, including hidden tokens. Routes without reported controls keep their defaults.

To change the thinking setting, select the same model and apply the new setting to the intended tasks. Studio remembers reply preferences by provider and model. Legacy TokenRouter DeepSeek Free profiles keep their fast **Off** request. Select **Auto** to restore the provider default. For provider behavior and limitations, see [Thinking in API conversations](CONVERSATION-API.md#thinking-in-api-conversations).

[![Sample 9Router timing results with first text, total latency and one rate limit](media/kiku-conversation-api.png)](media/kiku-conversation-api.png)

> [!IMPORTANT]
> A local gateway can forward text to external services. This includes dialogue, participant names, personality instructions, relevant Brain facts and tool context. The same applies to the transcript in Voice speed test. Check the provider's terms and the consent of participants before using this in a call. Kiku does not switch providers on a request failure. Gateway routing rules still apply.

Model support for streaming and structured replies varies. A configured SOV-Omni or external dialogue endpoint takes precedence. The [persona editor](#persona-prompt) shows the current conversation route, including the provider when one is selected. The screenshot uses a small synthetic catalog. See the [isolated conversation checks](CONVERSATION-API.md) for what was tested.

### OpenCode

On Windows, install a supported OpenCode v2 CLI or desktop sidecar and connect your providers in OpenCode. Studio looks in standard user, npm and desktop installation folders when it starts and when you fetch the list. Detection reads file metadata. Open **Models → API models → OpenCode** to load the catalog. Search by **standard/**, **dev/** or **rune/** to narrow the results to OpenCode, OpenCode Dev or OpenCode Rune. The remainder of each ID names the provider and model. A model can appear under multiple installations.

Studio starts a private, authenticated loopback server for each detected edition when loading the catalog and reuses it across requests. It shuts down after three idle minutes or when Studio exits normally. Saved assignments reconnect to their original edition. Kiku sends text to the selected provider through OpenCode's [stateless generation API](https://opencode.ai/docs/build/api). This does not start a coding session or grant the model filesystem or shell tools. Discord actions still require Kiku's regular permission checks. Connected providers may charge for use and receive the same approved context as other hosted models.

**Auto** keeps the provider default. **Off**, **On** and effort levels depend on [model variants](https://opencode.ai/docs/models/). Use **Test latency** on a narrow selection before assigning tasks. OpenCode returns complete replies, so first text and total time usually match. A listed model may be unavailable to the generation endpoint or out of quota. Check the installation, update it or choose a different route if a test fails.

For streaming providers, Kiku stops reading at the stream's completion marker. When a local Piper voice is already warm, Kiku can prepare the opening sentence during generation. Playback still waits for the full reply to pass validation.

### Speech APIs

Cascade can stream speech from these providers without loading a local TTS model. The default stays local. Speech recognition, dialogue and Brain keep their existing settings. Duplex uses its own audio model.

| Provider | Private setting in `.env` | Model choices | Voice ID |
|---|---|---|---|
| [Fish Audio](https://docs.fish.audio/api-reference/endpoint/openapi-v1/text-to-speech) | `KIKU_FISH_API_KEY` | S2 Pro, Drama 3, S2.1 Pro, S3 Pro, S3 Pro Free | `reference_id` |
| [ElevenLabs](https://elevenlabs.io/docs/api-reference/text-to-speech/stream) | `KIKU_ELEVENLABS_API_KEY` | Available TTS models plus built-in Flash v2.5, Multilingual v2 and Turbo v2.5 | `voice_id` |
| [OpenRouter](https://openrouter.ai/docs/guides/overview/multimodal/tts) | `KIKU_OPENROUTER_API_KEY` | Live PCM models with a supported voice or provider default | `voice` when applicable |

1. Open **Settings → API keys**. Paste your key under Fish Audio, ElevenLabs or OpenRouter and choose **Save key**. Studio writes the key to the local `.env` file in plain text. Keep this file private. **Saved** indicates presence only. Saving does not contact the provider.
2. Open **Voices** and select the provider. The first visit with a key retrieves its library. **Fetch** refreshes it. Choose a speech model, then search by name, group or ID and click a voice you have permission to use. The **Provider voice ID** field fills automatically. Fish Audio and ElevenLabs also accept manual IDs.
3. Choose **Use API voice** to activate it. To switch back, choose **Choose local voice**, then **Use** on a local voice. Applying a local setup in **Compare setups** also replaces the API selection.

Fish Audio lists [your voices and the public catalog](https://docs.fish.audio/api-reference/endpoint/model/list-models) up to its visibility limit. The speech models in the table are built in. ElevenLabs supplies [available voices](https://elevenlabs.io/docs/api-reference/voices/search) and [speech models](https://elevenlabs.io/docs/api-reference/models/list). Catalog access requires read permissions. Fetching sends no speech text and generates no audio. Kiku stores names, IDs, groups, model choices and a key fingerprint locally under `data/companion-studio`. Keep that folder private.

With Fish Audio and ElevenLabs, **Preview** plays up to eight seconds of a sample already supplied by the provider. **Stop** ends playback. Only voices with a compatible sample show this button. Leave any active call first. Playback uses the default computer output and leaves the selected voice unchanged. Samples are decoded in memory. Kiku sends no TTS request for a preview.

Opening **Voices → OpenRouter API** refreshes the public catalog without a key. **Fetch models** refreshes both the [speech model and voice list](https://openrouter.ai/api/v1/audio/speech/models) and [public prices](https://openrouter.ai/api/v1/models?output_modalities=speech) without sending credentials or generating speech. Studio also checks the [public model page](https://openrouter.ai/models?output_modalities=speech) for batch variants. These are labeled separately and cannot be activated in live calls. **Free only** shows models with a published zero rate, including free variants with their own model IDs. Availability and rate limits can change. Studio saves the list locally. Use **Name**, **Lowest cost** or **Highest cost** and filter by model or provider. Sorting leaves the active voice unchanged.

Each row shows the listed rate and an estimated cost in USD for one example minute. Kiku applies the [billing unit](https://openrouter.ai/collections/text-to-speech-models) for that model to 900 characters, 900 UTF-8 bytes, 225 input plus 1,500 output tokens, or 60 seconds of audio. Your language, pace and tokenization affect the final bill. Models without a recognized rate or unit appear last in either cost order. If a price refresh fails, saved estimates are marked and the voice list remains usable.

[![OpenRouter model search with sample rates, lowest cost selected and a separate voice picker](media/kiku-openrouter.png)](media/kiku-openrouter.png)

The preview uses fictional models and prices. Verification covered a live public catalog refresh and simulated price outages. No paid synthesis was requested for this comparison.

Choose a model before picking a voice. Switching models clears the draft voice. The key is required to synthesize speech. Kiku requests 24 kHz mono PCM playback and rejects other declared sample rates. For OpenRouter Fish Audio models with no preset list, leave the ID blank to request the provider default or enter an authorized 32-character Fish Audio voice ID. Other supported prompt-based routes omit the voice field. A listed route can still reject the request depending on the provider and account.

Cascade removes marked reasoning before speech. For API voices, it checks the complete generated reply before sending its text. This can increase the delay to first audio. Free-form commentary without a recognizable marker can still be spoken.

A failed refresh keeps the last usable list. Check the popup for connection, permissions or quota errors. During playback Kiku also reports empty, silent or invalid streams and timeouts. **Dismiss** closes the message. Check the selected model and voice before trying again.

Use **Replace key** or **Remove** to change a saved key. The bundled host reloads it for the next request. If the host is offline, it reads the file on startup. A system environment variable takes precedence and is read-only here. Removing the key leaves the selected voice in place. Choose a local voice before removing an active provider's key to keep speech available.

[![Settings showing the Studio version, a saved Fish Audio key and an empty ElevenLabs field with synthetic data](media/kiku-api-keys.png)](media/kiku-api-keys.png)

The provider receives spoken reply text, the model and the voice ID. This includes any memories in replies, spoken integration messages and generated replies in **Test Center**. Provider terms, data retention and fees apply. Let participants know before using an online voice. Kiku sends no microphone audio, local reference files or speculative replies through these TTS requests. Interruption cancels the stream but cannot undo a request already sent. Errors leave the selected provider in place.

For a fresh install without the default model bundle, set `$env:KIKU_INSTALL_NERVE = "0"` in PowerShell before running `.\INSTALL.cmd`. Install the speech recognition and conversation models you want separately.

The preview uses synthetic data. Verification covered live Fish Audio and OpenRouter catalog fetches and simulated speech streams for all three providers. ElevenLabs authenticated discovery used simulated responses. Existing public samples from Fish Audio and ElevenLabs were retrieved and decoded. Audio quality was not evaluated.

[![Voices with the optional Fish Audio, ElevenLabs and OpenRouter controls, a searchable voice library and Preview buttons](media/kiku-voice-api.png)](media/kiku-voice-api.png)

<details>
<summary>Add Nerve to an existing installation</summary>

Close Studio, install Python 3.12 x64 and run this from the repository root.

```powershell
powershell -ExecutionPolicy Bypass -File setup/install-nerve.ps1
```

Rebuild Studio as in step 3 above. The installer verifies existing files
and keeps saved selections. Choose the components in **Models** and **Voices** to
switch over. [Runtime settings and alternatives](../control/docs/MODELS.md#kiku-nerve-and-upgrades)

</details>

## Desktop tour

Kiku starts in black and white. **Overview** brings the call controls,
voice pipeline, Brain and GPU memory together. The sidebar marks your page
with a vertical line. An underline marks the current section in Settings
and Test Center. Use **Alt + Left** or **Alt + Right** to revisit pages
and sections. The two arrows beside the logo do the same thing.

[![Overview showing the call controls, three voice stages, Brain counts and GPU memory](media/kiku-overview.png)](media/kiku-overview.png)

**Overview** and **Call** put the same call action in the same place.
**Set target user** opens the Discord user ID field. With a valid ID,
**Join user** connects to that person's channel. To pick a channel yourself,
choose **Browse channels**. The **Refresh** button next to **Voice channels**
updates the list. Drag the wave in the banner to move it and release to let it settle.

### Local microphone

After updating to v0.26.0, rebuild the desktop as in step 3 and restart Studio and its host after your call. No model or token migration is required.

1. Open **Workspace → Call → Local microphone**. Without a saved token this is the default. **Use microphone** or **Esc** dismisses the initial bot setup. If **Prepare voice** appears, use it to start the local service.
2. Choose **System default** or a specific Windows endpoint for both **Microphone** and **Playback device**. Studio remembers both. **Refresh** detects a newly plugged-in device. If a saved device disappears, pick another one. Windows must allow desktop apps to use the microphone.
3. Choose **Start conversation**. Wait for **Listening**, then check the input level as you speak. The status shows when Kiku recognizes speech. **Output level** shows audio sent to the device. If the meter moves and you hear nothing, check the selected device and Windows volume mixer. Headphones help prevent echo.
4. The mode button in the title bar returns to **Call**. Use **Leave call** before changing devices or modes. Closing the window that started a local call ends it.

**Settings → Connection → Target user** sets the microphone owner at the start of each call. Use your own Discord user ID. With a configured server, local calls use that server profile and its personal **Auto memory** setting. Use `/callstatus` to check your server setting. With no server, the ID stays in a local profile. Clearing the ID selects the private local profile. For either private profile, turn on **Local microphone memory** here if you want to save future transcripts for Brain. A single microphone attributes every voice it picks up to its owner. Prior entries stay where they were.

The local call uses Cascade. It does not join a Discord channel or route speech to Discord actions. A connected bot can stay online. Configured external dialogue and speech providers can still receive data. For on-device inference, select local models for all three stages.

[![Call in local mode with the microphone off, the Windows input selector and Start conversation](media/kiku-local-call.png)](media/kiku-local-call.png)

### Kiku Waifu

Use [Kiku Waifu](https://github.com/levox00/Kiku-Waifu) for Creator and Feature Studio.
Build [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer) in release mode
and link the `viewer.py` file at the root of its Rust checkout.

Open **Companion → Kiku Waifu** to link a trusted local viewer, choose a
Live2D model and start it inside Studio. **Test movement** works offline.
During calls, Kiku can drive mouth movement and choose gestures. Use
**Open window** for a second view of the same model. Camera output starts off.

During a call, **Kiku Waifu** shows the live model against a dark backdrop
inside the tab. The light follows your interface tint. Turn off **Idle animations**
in **Settings → Appearance** to keep the backdrop still while the avatar moves.
The sidebar and title bar stay available. Switch between **Full view** and
**Close-up**, or press **Esc** to show the avatar controls while you talk.
**Call view** on Overview or Call takes you straight to the preview.
For manual entry only, turn off **Auto call view** in **Settings → Appearance**.
[Setup and controls](../control/docs/KIKU_WAIFU.md#call-view)

<details>
<summary>Avatar setup</summary>

[![Kiku Waifu setup with Auto call view on and the camera off](media/kiku-waifu.png)](media/kiku-waifu.png)

</details>

<details>
<summary>Call controls and channels</summary>

[![Call page with the same target user button and three fictional voice channels](media/kiku-call.png)](media/kiku-call.png)

</details>

Use **Models** to browse the library and **Loaded models** to inspect
running workers. The microphone, speech bubble and speaker identify
**Speech recognition**, **Conversation** and **Voice** across Overview,
Models and Test Center. These desktop previews use synthetic workspace data.

### Change models during a call

Choose **Voices → Live voices** for local voice downloads or speech APIs. **Voices → Lab voices** contains experimental voices and presets. Choose the model writing the reply in **Models → Conversation**. A verified shared Lab voice handles this role directly until you switch voices. Check **Loaded models** to see which worker actually started. A worker launched with automatic placement may report Auto until its placement is known.

When a managed local dialogue model repeats its last substantial answer to a different question from the same speaker, Kiku can try once more before speaking. The retry leaves the triggering exchange out of that request. It keeps the current question and its authorized memory context. Short replies, answers containing digits and explicit English or German requests to repeat are exempt. A second generation can still give the same answer. A retry can add latency. External dialogue services and direct memory replies are excluded.

1. In **Loaded models**, select **Unload** beside the worker you want to stop. The top bar's **Unload** stops all managed models. The current reply stops and the Discord call stays connected.
2. In Cascade, choose **Resume models** to use the same stages or choose replacements in **Models** and **Voices**. If a voice needs a recording, add one in **Voices** before resuming. Recognition and voice workers start on demand. A paused voice or conversation model can leave transcription running.
3. In Semi-full-duplex, load a speech-to-speech model in **Models** to resume speech. To switch between architectures, leave the call first. Finish calls before benchmarking.

[![Connected Cascade call with VoxCPM2 paused, two workers loaded and Resume models available](media/kiku-call-models.png)](media/kiku-call-models.png)

### Rank conversation models

Select **Models → Conversation → ↓ Kiku rating**. Each edition has its own card. The ranking respects **All models**, **1–3B** and **Mixture of Experts**. Click **Speakers** to prioritize tracking people, **Corrections** for revised plans, **Facts** for known and missing details, or **Dialogue** for natural replies that follow the request. **Overall** gives all four the same weight.

Use **Show more editions** to expand the list. Click **↓ Kiku rating** again to return to the grouped cards. Filtering and sorting leave the active model alone. **Use** activates the installed edition on that card. See [the evaluation and its limits](CONVERSATION-RATING.md).

### Small conversation models

The **1–3B** filter under **Models → Conversation** groups twelve options into four cards. Select a variant to check its publisher, size and installation status. Click the arrow to download that file, then choose **Use** to activate it. The [download guide](../control/docs/MODELS.md#small-conversation-models) links each source.

### LFM3 1.7B

Go to **Models → Conversation → All models**. The [LFM3 card](../control/docs/MODELS.md#lfm3-17b-for-conversation) offers **Original**, **Abliterated** and **Uncensored**. Each choice updates the source, size and download or **Use** action. Select **Use** to activate the installed edition.

### Mixture of Experts

Open **Models → Conversation → Mixture of Experts** to compare five families. Pick **Original**, **Unsloth** or **Abliterated** before using the download arrow. **Use** activates the installed edition. Check the [file sizes and memory estimates](../control/docs/MODELS.md#mixture-of-experts-for-conversation) before running alongside a voice worker.

### Compare setups

Open **Models → Compare setups** and select **Balanced**, **Fast replies**, **Voice quality** or **Gaming**. Use **Filters** to keep a stage, choose one or several microphones and check voice capabilities. In this example, **Fast replies** keeps VoxCPM2 and shows how much memory a change in speech recognition could use.

[![Model comparison showing three options with VoxCPM2 pinned, estimated memory per stage and Use next call](media/kiku-model-advisor.png)](media/kiku-model-advisor.png)

This preview uses a synthetic workspace and simulated memory readings. **Use next call** saves all three Cascade choices. **Load model** switches a Duplex model immediately. [How Kiku ranks setups and uses local speed tests](../control/docs/MODELS.md#compare-setups).

### Appearance and navigation

In **Settings → Appearance**, hover over a swatch to preview a tint across
the app. Click to keep it or move away to restore the previous color. You can
also drag the hue strip and color field or enter a six-digit hex value.
**Reset** restores black and white. Turning off **Idle animations** stops
the decorative motion. Kiku saves both preferences locally.

[![Appearance with Auto call view enabled and a pink tint preview over the saved white accent](media/kiku-appearance.png)](media/kiku-appearance.png)

### Group call profiles

In **Settings → Connection**, **Listen to everyone** automatically connects eligible microphones and creates a local profile for each person in a Discord group call. Tell participants about transcription and any online services before starting. Switch it off to stop automatic guest subscriptions and use the listening list. Kiku checks the channel at connection, on later joins and when the list changes. It skips bots and people muted by the server. An empty profile contains a name and a Discord identifier for that server. Rejoining uses the same profile.

1. For several microphones, select **Parakeet** under **Models → Speech recognition**. Native Nemotron currently supports the caller's microphone only. Parakeet supports up to eight active recognition streams by default. When someone joins an active solo Cascade call with everyone enabled, Kiku clears private context before continuing as a group.
2. Guests can opt out with `/leave` for the rest of the session, including after rejoining the channel. Explicit `/join` resumes sharing. In list mode eligible guests use `/join`.
3. **Voice memory starts on** for new Discord participants and guests whose old preferences only tracked call time. Tell everyone that Brain stores eligible transcripts. Each speaker can check their setting privately with `/callstatus`. Use `/callstatus memory:false` to stop future storage or `/callstatus memory:true` to resume. The setting persists on this server and is also available in `/memory studio`. Changes during a call affect only that speaker's microphone.

Older versions wrote an off value even when an automatic guest had never chosen a preference. Kiku recognizes those guest records on the next call. Older configured profiles with memory off keep that setting. Revoked profiles remain blocked. No prior speech is imported. A name in the roster alone never starts capture. Standalone local profiles, channel debugging and text capture retain their previous defaults.

In Discord Cascade calls, each speaker has a separate Discord subscription, decoder, audio buffer, recognizer stream and timing history. Final transcripts retain their speaker IDs. Leaving discards the old stream. The shared conversation still includes what other people in the room said. Microphone echo can cause the same voice to reach two physical microphones. The native semi-full-duplex audio bridge mixes incoming audio.

[Group replies](../control/docs/AUTONOMY.md#conversation) considers actual playback, recent speakers and names. The same rules apply to local and remote Cascade dialogue models. In channel debugging, `address-bot`, `address-followup` and `address-room` indicate possible responses. `address-other`, `address-listen` and `address-unclear` indicate listening. `brain-private` means the current listeners lack access to a private memory. Kiku keeps the full audience check.

With Parakeet, the speech indicator can light up before a reply is interrupted. After a detector onset, Studio waits for about 200 ms of audible input on that microphone. Playback can pause while Kiku waits for a final transcript. A short recognized answer like “yes” still reaches the normal turn handler. A pending group API response can survive an aside that the group filter marks as listening only. This reduces interruptions from short sounds. Sustained noise and sounds recognized as words can still interrupt.

If Brain builder reports **HTTP 429**, the provider has limited requests. Check quota and retry availability or choose another provider between calls. No automatic provider change occurs. Consented transcripts and reviewed memories are separate. A failed batch can be pending or suspended after repeated failures. Private hosted batches identify one speaker only. A mention of another person cannot create a verified relationship across profiles.

During Discord calls Kiku supplies the current display name and participant names to the dialogue model. A short in-memory window keeps recent interrupted or unanswered remarks available alongside completed exchanges. It clears on a change of audience or at call end. Memories pending review remain outside normal retrieval.

The default desktop **Brain** overview can show other allowed profiles on the same server by name and picture. Their private memories stay in their own Brain. Changing the listening list controls which additional names appear. Explicitly scoped or audience-filtered views keep their existing access rules.

### Channel debugging

Open **Settings → Debug** before a Discord Cascade call. **Log Discord voice conversations** is off by default. Inform participants before using it. Local microphone calls, Discord text chat and native duplex calls are outside this feature.

1. Enable logging. If you are the sole configured operator, **Include my operator account on every call** remembers your own preference for that server and account. Only select this for your own account.
2. Each other participant can use `/callstatus debug:true` to include their contributions. Use `/callstatus debug:false` to stop. Guest choices expire when their microphone disconnects. Listening permissions and Brain memory are separate.
3. **Show recent** displays up to 25 recent events, newest first. Hiding them does not stop logging. After a restart the viewer reads the latest file. Match events by session and turn number.

![Settings showing a synthetic conversation trace with one input and a playback start](media/kiku-channel-debug.png)

| Event | Meaning |
|---|---|
| input | Final recognized text, speaker name and model selection |
| listen-only / integration | The turn was routed away from normal dialogue |
| reply | A spoken text segment was sent for synthesis |
| playback-start | The output queue began that segment. This cannot confirm anyone heard the complete sentence. |
| generated / interrupted / failed / no-reply | Turn outcome, with timing and Brain hit counts where available |

The files are plain-text JSON Lines under `data/companion-studio/channel-debug/`. Keep them private. Inputs and replies may contain personal details and references to other people. The logger does not store raw audio, model prompts or separate reasoning fields. Recognizable credentials are masked on a best-effort basis. Review the text before sharing. Kiku does not upload traces or reuse them as Brain memories.

The host removes trace files older than seven days at startup and periodically while running. Stopping logging leaves existing files intact. **Clear traces → Delete all traces** removes these files without modifying Brain.

### Memory folders

In **Brain**, check the bottom bar during a call for the conversation model, reply progress and recent interruptions or errors. The status stays visible when you hide captions.

During a call, [Live captions](../control/docs/UI.md#live-captions) shows speech under each person’s name in the graph. Use **Open transcript history** to see earlier lines. The temporary view is separate from stored memory. A new review proposal can appear several seconds after the speaker finishes. When the graph updates first, Studio waits up to three seconds for matching evidence from the call. If it arrives in time, the new point appears at the end of the moving thread. Without a match, Studio shows the point without waiting any longer. This affects the graph display only.

**Branches** gives each person an area around Kiku. Folders and individual memories expand outwards into that area. When labels compete for space, zoom in or select a node. Use **Graph controls → Layout** to switch views. Pinned nodes keep their position and may still overlap.

Select a person in **Brain** to see their largest topics first. Open a folder
such as **Projects**, then **Kiku**, to read the individual memories. Use
**Back**, Esc or the path at the top to move up. Counts include items in
review. A hollow point and the **In review** label identify a proposal
that still needs approval before retrieval.

[![A sample project folder with three linked facts, one in review, and a path back to the person](media/kiku-brain-folder-detail.png)](media/kiku-brain-folder-detail.png)

With automatic memory on, common filler-only replies and microphone checks
skip the memory service. Other eligible speech can still be stored locally as
source evidence. Brain checks new proposals for relevance, quotes and
duplicates. These checks are tuned for English and German and can miss
useful information or keep an irrelevant proposal. Existing entries keep
their review status. Folder names come from memory types, supported topics
and local rules. No extra model download is needed.

With **Auto memory** enabled and a local Brain, Kiku groups eligible Discord transcripts for about 15 seconds before requesting CPU processing in the background. The normal scheduler handles remaining work. The activity bar in the default desktop overview checks the current profile every three seconds. **Pending** counts unprocessed transcripts. **Stalled** means at least one batch is blocked after repeated failures. Check the Brain worker in Models. A processed batch can yield no memories.

[![Demo Brain graph with three transcripts pending and one memory in review](media/kiku-queue.png)](media/kiku-queue.png)

Verification used simulated Discord subscriptions, real Opus codecs and two simultaneous synthetic German recordings with local Parakeet. Late results, profile access and queue states were also tested with simulated services. The preview uses fictional data.

Update the Brain service together with Studio and the bot. Build it from
the repository root with `cargo build --release --locked --manifest-path Brain_Cascade_Starter/Cargo.toml` while the service is stopped. Older services can still display direct memory links.

In **Brain**, hover over a portrait or a name in **Inspector** to reveal
nearby memories. Click a line to pin a preview, then select either end.
Drag the zoom percentage left or right to adjust the view. Double-click
it to return to 100%. Hollow markers indicate items in review.
**Graph controls → Animation → Connection glints** switches off moving
highlights independently.

The bot loads Discord pictures for people in the current graph. Right-click a
person and select **Change picture…** to pick an image or the first frame of a
video. Right-clicking a name in the inspector opens the picker directly.
**Use Discord** restores the automatic picture.
[More about the interface](../control/docs/UI.md)

[![Hovering over Alex in the inspector highlights linked memories on the lavender Brain graph](media/kiku-inspector.png)](media/kiku-inspector.png)

### Persona prompt

Open **Personality → Character** and type a few notes under **Persona prompt**. For example, try “friendly, a little sarcastic, short replies, no jokes when things get serious.” The counter uses the existing 350-unit traits limit. Some emoji take two units.

- Select **Save personality** to keep your own wording. This works without a downloaded model.
- For a second draft, check the model shown beside **Improve prompt** and click the button while no call or model job is running. Compare the suggestion with your original. **Use suggestion** puts it into the editor for further changes. **Discard** keeps the original. Only **Save personality** updates the saved profile.
- Choose a model under **Models → Conversation**. The editor uses the selected local model, starting a temporary CPU worker if needed. A verified shared Lab model can also handle the draft. If the selection changes or is unavailable, check the selection and retry. Manual editing stays available.
- With an API or configured endpoint selected, clicking **Improve prompt** sends the draft and editing instructions to that endpoint. Provider charges may apply. The editor leaves call history, Brain memories and separate character descriptions out of the request. Provider routing was tested with simulated responses.
- **Description** edits the active Discord character’s biography (650 UTF-16 units). **More character fields** shows the name, speaking style and remaining fields. Select a different active character with `/character` in Discord. The next refresh shows that selection. Discord character history keeps earlier card versions.

Set the server and **Settings → Connection → Target user** to use the same profile in Studio, local microphone calls and Discord. The prompt edits the stable **Traits** field in `/personality`. Existing default prompts remain visible where inherited. Clear and save to silence the default for that profile. **History → Revert** restores an earlier personality. Users and servers keep their own profiles. Without a linked account Studio edits the local microphone profile.

Studio refreshes saved changes from Discord while the editor is clean. A save checks the selected account, active character and previous revision before writing. Copy any unsaved text before choosing **Discard edits** to reload after a conflict.

Kiku asks the conversation model to answer in the latest speaker’s language, including after a switch. This applies to voice calls, Discord chat and the voice speed test. A mixed-language question follows its main language. Recognition accuracy, model compliance and the selected voice’s supported languages still matter. Fixed commands and application notices have their own localization.

[![Synced Discord character with an editable description and a draft suggestion from the selected conversation model](media/kiku-personality.png)](media/kiku-personality.png)

The screenshot uses synthetic examples. Local generation was tested with German and English notes on Qwen3.5 4B Q6_K. Profile persistence and voice prompt assembly were checked with an isolated database, without a live call.

### Server profile

In **Personality → Server profile**, choose a connected Discord server. The page shows the current **Discord name** and **Conversation name** separately.

1. Enter a **Server nickname** of up to 32 characters. To edit or clear it, the bot needs **Change Nickname** in that server.
2. Select **Choose picture** to preview a PNG or JPEG up to 8 MiB and 4096 pixels per side. Studio crops the center locally and sends a 256 × 256 PNG to Discord when you save. For an existing picture, Studio shows whether the server uses its own avatar or the global one.
3. Enable **Use Discord name in conversations** if the bot should use that name when speaking or writing. You can enable this without changing an existing Discord nickname.
4. Choose **Save** for the selected server. **Cancel** drops unsaved edits. **Reset nickname** and **Reset picture** let you restore the corresponding Discord defaults independently.

With the switch on, the bot follows changes to its own nickname on this server. If it has no nickname, it uses its Discord display name. Chat and Cascade use the name on the next reply. Rejoin a Duplex call to update the character card. Mention the bot as usual in chat. Both the inherited name and “Kiku” work for spoken commands in transcribed calls. How reliably a model follows the name in free conversation depends on the model.

The switch starts off. Turning it off restores the usual conversation identity and leaves the Discord profile in place. The global bot profile, saved characters, voice selection and other servers keep their settings.

[![Server profile showing a Discord nickname, server picture controls and the conversation name switch](media/kiku-server-profile.png)](media/kiku-server-profile.png)

<details>
<summary>Character settings</summary>

</details>

The preview uses synthetic data. Tests used a simulated Discord connection and local image processing. No live server was edited during verification.

### Discord integrations

Start with **Discord → Chat**. Select a server and one channel, enable **Chat**
and **AI replies**, then **Save**. Load a text dialogue model under **Models**.
Mention the bot at the beginning of a message. In a transcribed call, say
“Kiku” before a voice command. Each page has its own switch.

| Open in Studio | What you can configure |
| --- | --- |
| [Chat](../control/docs/DISCORD.md#chat-and-recaps) | AI replies, emoji reactions, reading your message aloud and temporary summaries with consent |
| [AI Actions](../control/docs/DISCORD-ACTIONS.md) | Access by role, private voice rooms, teams, voluntary moves, polls, reminders, a cosmetic role and temporary nicknames |
| [Gaming](../control/docs/DISCORD-SOCIAL.md#gaming) | Game suggestions, optional presence lookup, match diaries, challenges, achievements and [image requests](../control/docs/DISCORD-VISION.md) |
| [Events](../control/docs/DISCORD-SOCIAL.md#events) | Greetings, conversation starters and mini events after a quiet spell, with a cooldown and a limit per call |
| [Soundboard](../control/docs/DISCORD-SOUNDBOARD.md) | Three Discord sounds with request names, automatic phrase reactions and friendship thresholds |
| [Moderation → Safety](../control/docs/DISCORD.md#voice-safety) | Channel exceptions, review of possible jokes, conflict warnings and optional moderation history |
| [Companion → Autonomy](../control/docs/AUTONOMY.md) | Group turn-taking, initiative, voice style and timers to undo Kiku’s own voice actions |
| [Companion → Relationships](../control/docs/DISCORD-SOCIAL.md#relationships) | Opt-in names, birthdays, moods, familiar groups, inside jokes and gentle roasts |

[![Chat page with AI replies, emoji reactions and temporary recaps enabled in a fictional game-night channel](media/kiku-chat.png)](media/kiku-chat.png)

For example, enable **AI Actions → Chat mentions** and **Discord polls**.
An authorized member can ask `@Kiku Umfrage Spiel? | Minecraft | Valorant`.
Kiku shows the proposed action in Discord. The requester has 90 seconds to
confirm. Each person chooses whether to move for team and group requests.
The model cannot execute commands. [Setup, privacy and bilingual examples](../control/docs/DISCORD.md)

### Voice moderation

Open **Discord → Moderation → Rules** in the Studio sidebar. Choose a server and switch **Funny** and
**Serious** on independently. Both start off. For jokes only, enable Funny.
It matches an entire spoken phrase such as “Kiku Abflug”. Serious looks for
whole words anywhere in a speech segment and takes priority when both match.
Both rules can move the speaker to a chosen voice channel, disconnect them,
server mute them or server deafen them.

Selecting a server opens its Discord permission report. Choose
**Check permissions** to open it again.
The dialog puts enabled rules first. It checks each point step, the
current voice channel and the destination of a move. **Refresh** reads
the bot's current roles again. A warning keeps your draft open so you can
change the destination or try the rule in preview.
[Permission report and limits](../control/docs/UI.md#actions-and-permissions)

For insults, enter specific phrases under **Serious**. Pick a fixed action
or choose **Points**. The starter rules work as follows.

| Points | Action | Discord permission |
| --- | --- | --- |
| 1 | Ping the speaker with a warning in the current voice channel's text chat | Send Messages |
| 2 | Time out the speaker for five minutes, then reset their points | Moderate Members |

Change the warning, timeout, point thresholds and expiry, or add up to eight
steps. Each non-overlapping match adds one point. Two hits in one utterance
trigger only the higher step. Live points persist per member on this server.
They expire after 24 hours without a match by default. **Active points** lets
you reset a member's total. Kick and ban are available only in Serious and
require explicit confirmation when saving live rules.

**Who can trigger Funny** sets the minimum friendship level. Choose Anyone,
Acquaintances (10+), Friends (30+, default) or Close friends (60+).
Your Discord account has **one friendship across all servers using this
Kiku installation**, even if your nicknames differ. Active conversations
on any server add points when you leave. After three days away, the score
gradually falls. Each server keeps its own moderation rules and cooldowns.
Private conversations and saved memories stay on their original server.

Use **`/personality bond`** on the configured Discord command server to see
your score, reset it or turn off banter across servers. From 30 points Kiku can gently tease you when you play
along. Turning off banter blocks Funny actions at every level and tells Kiku
to avoid teasing. On a Serious match, Kiku can sound more familiar with friends.
By default everyone follows the same Serious rule. **Safety** can hold
possible quotes, friendly banter or all Serious matches for human review.
Held matches receive no points or automatic punishment.

Leave **Preview only** on, click **Save rules**, try a phrase in a transcribed
call and click **Refresh** to see the last match. Preview uses separate test
points. Quotes and recognition errors can trigger a rule. The dialogue model
cannot choose a target or action.

[![Moderation selected under Discord in the sidebar with a one-point warning, a two-point timeout and separate moderation and friendship totals](media/kiku-moderation.png)](media/kiku-moderation.png)

For live actions, give the bot only the corresponding Discord permissions
and put its role above the members it may moderate. **Move Members** covers
moving and disconnecting. **Mute Members** and **Deafen Members** set server
flags that a moderator must clear in Discord. Turn off **Preview only** and
save again. [Access checks, cooldowns and limitations](../control/docs/UI.md#voice-moderation)

### Runtime and voice test controls

In **Settings → Runtime**, choose a dialog backend and GPU offload level.
The highlight follows the pointer while a check mark shows the current
selection. Use the arrow keys to browse, **Enter** to choose or **Esc** to
cancel. Buttons and menus pick up your interface tint.

[![Dialog backend menu with Auto selected and CUDA highlighted](media/kiku-runtime-settings.png)](media/kiku-runtime-settings.png)

**Test Center → Voice speed test** uses the same menus for speech recognition,
conversation and voice. This preview uses demo models.

[![Test Center with Choose test audio below the three model selectors](media/kiku-test-center.png)](media/kiku-test-center.png)

<details>
<summary>Models by task</summary>

[![Models by task with local recognition, conversation, voice, Brain builder and Discord tools](media/kiku-model-tasks.png)](media/kiku-model-tasks.png)

</details>

<details>
<summary>Earlier desktop previews and recorded offline test</summary>

These captures show the previous interface. The navigation and colors have changed.

<details>
<summary>Navigation demo</summary>

![Short recording of navigation in the Kiku desktop app](media/kiku-tour.gif)

</details>

</details>

## How a reply works

**Cascade** transcribes Discord speech, passes the text to a dialogue model and
synthesizes its reply. **Duplex** uses a speech-to-speech model such as Haru-4B
Q6_K on Vulkan.

```mermaid
flowchart TD
    accTitle: Kiku voice pipelines
    accDescr: Cascade runs speech recognition, optional memory lookup, dialogue and speech synthesis. Duplex uses a speech-to-speech model. Both send audio back to Discord.
    Voice["Discord voice input"] --> Mode{"Voice mode"}
    Mode -->|Cascade| ASR["Speech recognition"]
    Mode -->|Duplex| Duplex["Speech-to-speech model"]
    ASR --> Brain{"Brain context available?"}
    Brain -->|Yes| Search["Retrieve memories allowed for the audience"]
    Brain -->|No| Dialog["Dialogue model"]
    Search --> Dialog
    Dialog --> TTS["Text-to-speech"]
    TTS --> Reply["Audio back to Discord"]
    Duplex --> Reply
```

The optional Brain service uses a local database. In Cascade, Kiku can use
embeddings to rank memories permitted for the current audience and fall back
to keyword search while the embedding worker starts.
[Brain setup](../Brain_Cascade_Starter/README.md) · [Memory and consent](../control/docs/LIVE_BRAIN.md)

## Benchmarks

| Method | What it measures |
| --- | --- |
| Voice speed test | Stage timings from a completed recording through recognition, dialogue and synthesis |
| Local Opus replay | Time from the end of replayed speech to the first audible decoded frame at a local UDP receiver |

The report records hardware, model settings, sample sizes and answer checks.
For comparisons, keep the input and measurement method consistent.
[Full benchmark report](BENCHMARKS.md) · [German speech pauses](BENCHMARKS.md#german-conversation-pauses) · [GPU offload comparison](BENCHMARKS.md#gpu-offload-with-the-integrated-cascade-profile) · [Compare on your system](BENCHMARKS.md#compare-on-your-system)
