<h1 align="center"><img src="docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <strong>English</strong> ·
  <a href="docs/i18n/README.de.md">Deutsch</a> ·
  <a href="docs/i18n/README.es.md">Español</a> ·
  <a href="docs/i18n/README.fr.md">Français</a> ·
  <a href="docs/i18n/README.pt-BR.md">Português (BR)</a> ·
  <a href="docs/i18n/README.ru.md">Русский</a> ·
  <a href="docs/i18n/README.ar.md">العربية</a> ·
  <a href="docs/i18n/README.zh-CN.md">简体中文</a> ·
  <a href="docs/i18n/README.zh-TW.md">繁體中文</a> ·
  <a href="docs/i18n/README.ja.md">日本語</a> ·
  <a href="docs/i18n/README.ko.md">한국어</a>
</p>

**Talk to Kiku through your microphone or in a Discord voice channel.** Kiku runs speech recognition, conversation and voice generation on your Windows PC by default. A one-on-one call needs no Discord account, bot token or camera.

**[Getting started](#getting-started)** · [Setup and upgrades](docs/STUDIO.md#getting-started) · [Models and voices](VOICE-MODELS.md) · [Desktop tour](docs/STUDIO.md#desktop-tour) · [Release](https://github.com/levox00/Kiku/releases/latest)

If you maintain local research builds, [Kiku Lab](control/docs/MODELS.md#kiku-lab) lists text experiments and archived builds under **Models → Lab builds**. Open **Voices → Lab voices** to compare size, memory use and speed, try a supported preset or [save your own reference recording](control/docs/MODELS.md#add-a-personal-reference-voice) with a compatible runner. Choose **Use** on a model card or **Save & use** after importing a recording to apply a compatible experimental voice to [Discord and microphone Cascade calls](control/docs/MODELS.md#use-a-lab-voice-in-calls). Previewing a voice leaves your call settings alone. The standard installation includes no research weights or Lab workers.

> **First call**
>
> In **Call → Local microphone**, choose your microphone and playback device, then select **Start conversation**. Speak when the banner says **Listening**. Use **Leave call** to close the microphone. In **Settings → Connection**, set your own Discord user ID to associate future microphone calls with your profile. Leave it empty for a private local profile. [Memory settings](docs/STUDIO.md#local-microphone)

[![Overview with sample data showing the call controls, three voice stages and GPU memory.](docs/media/kiku-overview.png)](docs/STUDIO.md#desktop-tour)

*Overview with sample data showing the call controls, three voice stages and GPU memory.*

## Getting started

Download **Kiku-Studio-Setup-vX.Y.Z.exe** from the [latest Windows release](https://github.com/levox00/Kiku/releases/latest). Open it and choose whether to download the voice models now. The installer includes Studio, the Rust Discord gateway and the Brain service. No Git checkout or Rust compiler is required.

Use 64-bit Windows 10 or 11 with an NVIDIA GPU and current Vulkan drivers. Setup needs internet access and can install Node.js 22.13+ and FFmpeg via WinGet. The optional Kiku Nerve setup adds about 9.9 GB of models plus Python 3.12 and CUDA runtimes. VoxCPM2 requires BF16 support. [Developer checkout and alternatives](docs/STUDIO.md#getting-started).

1. Search for **Kiku Studio** in Windows Start or run `KIKU-CONTROL.cmd`. Without a token, select **Use microphone** on first launch. Studio remembers this choice and keeps the mic off until you start a conversation.
2. For Discord only, create a bot in the [Discord Developer Portal](https://discord.com/developers/applications) and invite it with `bot` and `applications.commands`. Grant **View Channel**, **Connect** and **Speak**. Paste the token into **Connect Discord** and choose **Save and connect**. If the bot is on several servers, fill in **Server ID**. Keep `.env` private. It stores the token in plain text.
3. New installations use [Kiku Nerve](docs/STUDIO.md#kiku-nerve). Check Nemotron 3.5 ASR Streaming 0.6B and Qwen3 0.6B in **Models**, then VoxCPM2 in **Voices**. Allow extra time for the first reply while the models load.
4. Choose a [local microphone](docs/STUDIO.md#local-microphone) in **Call**, or join a Discord voice channel and run `/join`. On Discord, use `/leave` to disconnect.

Moving an existing profile? [Import a Brain and keep local models](docs/PROFILE-MIGRATION.md). The installer can import a trusted local profile into a new installation. Model directories stay linked to their original locations. Keep those folders in place.

**[Windows updates](control/docs/UI.md#studio-updates)** · Studio checks for stable GitHub releases at startup and hourly. Choose **Update now** to prepare the update, then **Restart and install**. Existing users can register the Start menu shortcut with `powershell -NoProfile -ExecutionPolicy Bypass -File .\setup\start-menu.ps1` from the project folder.

<details>
<summary>The bot stops before connecting on v0.15.0 or v0.16.0</summary>

Update to v0.16.1 or later and restart `KIKU-CONTROL.cmd` after your call. You can keep your saved token and installed voices. See [Discord startup troubleshooting](control/docs/DISCORD.md#startup-troubleshooting).

</details>

<details>
<summary>Kiku joins but stays silent</summary>

Check **Speak** in the channel and wait for the first model load. To isolate the voice pipeline, run **Test Center → Voice speed test** with a short recording such as an MP3 or FLAC. The [voice test](control/docs/TEST_STUDIO.md) reports timings without playing audio.

</details>

## Kiku Nerve

While idle, choose **Models → API models** and select **9Router**, **OpenRouter** or **OpenCode**, narrow the list and click **Test latency**. A short request goes to each match, including later pages. Charges may apply. Studio ranks completed replies and shows time to first text separately. [How to compare results](docs/STUDIO.md#api-models).

Open [Models → By task](control/docs/UI.md) and choose **Conversation**, **Brain builder** or **Discord tools**. The [API models](docs/STUDIO.md#api-models) tab keeps that task selected. Choose a 9Router, OpenRouter or OpenCode model. Set each task to **Apply** to use the selection or **Keep** to retain its current model. You can use three different models or share one across any combination of tasks.

Local models remain the default on new installations. To use a separate local text model for Brain or Discord, open that task and select **Choose model → Installed**. Review the provider before saving an API choice. It may receive dialogue, permitted memories or Discord context for the tasks you select. Server permissions and memory consent still apply.

Studio detects supported Windows installations of OpenCode, OpenCode Dev and OpenCode Rune. Open **OpenCode** to load connected text models. Each model shows its available thinking controls. [Setup and provider limits](docs/STUDIO.md#opencode).

[![Choosing an independent Brain model in Studio with a sample OpenCode catalog](docs/media/kiku-task-picker.png)](control/docs/MODELS.md#conversation-tasks)

[![Conversation with Discord tools on and Brain builder off in a synthetic setup](docs/media/kiku-conversation-tasks.png)](control/docs/UI.md#voice-and-models)

[![Models by task in a synthetic setup with local speech, reply, voice and memory models](docs/media/kiku-model-tasks.png)](docs/media/kiku-model-tasks.png)

For group calls, [Parakeet Ultra, RNNT 1.1B and Multitalker](control/docs/MODELS.md#parakeet-for-discord-groups) use one local worker with separate audio per participant. Choose Ultra for German. Multitalker shows interim English captions.

In live calls, Parakeet checks each microphone for sustained tones, noise bursts and isolated hesitation sounds before they interrupt a reply or enter Brain. The filter uses audio features across 20 ms frames and accepts any writing system. A direct “Kiku, stop” cancels speech without requesting another reply. During a temporary dialogue pause Studio can keep the latest eligible question until recovery if the call, audience and microphone are still current.

Native Nemotron listens to one speaker in English or German. For several microphones, choose **Parakeet v3** in **Models → Speech recognition**. Q8_0 uses a smaller file (668 MB). F16 provides 16-bit weights (1.26 GB). In **Voices**, describe a voice or choose **Reference audio** to import an authorized 1–30 second recording. Both audio pickers detect the format and convert a local copy for the selected model. Examples include WAV, MP3, FLAC, M4A, Opus, WMA and audio-only WebM. [Voice requirements](control/docs/TTS.md) · [Model settings and upgrades](control/docs/MODELS.md#kiku-nerve-and-upgrades)

**During a Discord call**, open **Loaded models** to unload a worker and free memory. Choose **Resume models** for paused Cascade stages or load a compatible replacement in **Models**. Switching interrupts the current reply and keeps the call connected. [See the controls](docs/STUDIO.md#change-models-during-a-call).

**[Kiku Wave Pro · S2-Pro](docs/STUDIO.md#local-s2-pro)** and **[Kiku Echo Studio · Drama 3](docs/STUDIO.md#local-drama-3)** generate short English and German clips on CUDA. Studio shows how much memory to leave free and where each model gets its weights. Both experimental voices finish each clip before playback. Keep VoxCPM2 for live conversations. **Built with Fish Audio** · [Licenses and attribution](NOTICE)

| Local voice | Model files | Free VRAM at startup | Free RAM at startup | During synthesis |
|---|---:|---:|---:|---|
| S2-Pro | 10.25 GiB | 8 GiB | 10 GiB | Transfers 15 layers from RAM to the GPU each step |
| Drama 3 | 38.65 GiB | 9 GiB | 10 GiB | Reads FP8 experts from a fast SSD with up to 4.5 GiB of RAM cache |

**Have a second SSD?** Select local Drama 3 under **Voices**. On supported Windows systems, Kiku asks before creating a [20 GiB cache](docs/STUDIO.md#optional-ssd-cache). Keep the model drive or choose **Split reads** after verification. Speed depends on the drives and workload. Conversation and Brain building still use their configured text models. [See the Fish text checks](docs/STUDIO.md#fish-text-compatibility).

<details>
<summary>See the local voice selector and resource estimates</summary>

[![Local S2-Pro voice and RAM requirements in Studio, using sample data](docs/media/kiku-s2-pro.png)](docs/STUDIO.md#local-s2-pro)

[![Local Drama 3 voice with SSD offloading and memory estimates, using sample data](docs/media/kiku-drama-3.png)](docs/STUDIO.md#local-drama-3)

[![Studio asking whether to create an optional cache on a second SSD, using sample data](docs/media/kiku-fish-ssd.png)](docs/STUDIO.md#optional-ssd-cache)

</details>

To free up GPU memory for other tasks, save a [Fish Audio, ElevenLabs or OpenRouter](docs/STUDIO.md#speech-apis) key in **Settings → API keys**, then open the provider in **Voices**. Choose a speech model and click a voice to fill its ID. **OpenRouter API** refreshes its catalog on opening. Use **Free only** for zero-priced models, **Fetch models** to refresh, or **Lowest cost** and **Highest cost** to compare estimates. Under Fish Audio and ElevenLabs, **Preview** plays an existing provider sample when available. **Use API voice** activates the selection. These optional APIs receive the text Kiku reads aloud, including any memories in a reply. Provider charges may apply.

Open **Models → [Compare setups](docs/STUDIO.md#compare-setups)** to compare up to three local setups and see how much GPU memory each would need. **Use next call** saves all three Cascade choices together.

During a spoken explanation Kiku can [pause and continue from the next audio frame](control/docs/PIPELINES.md#short-listener-responses) after a brief “mhm”, “I see” or “ah, okay”. This works with Parakeet in private and group calls, and with native Nemotron in private calls. Questions and corrections still take the floor.

[Research plan for a single full-duplex model (German)](docs/KIKU-FULL-DUPLEX-PLAN.md) · Proposed design for voice, Studio controls, Discord and Brain.

## How a reply works

**Cascade** transcribes speech, generates a reply and reads it aloud. **Duplex** handles audio directly, for example with Haru-4B Q6_K (5.61 GB). [Compare voice options](VOICE-MODELS.md).

With **Listen to everyone** on, Kiku automatically processes eligible participants’ microphones in Discord group calls. Tell everyone before starting. Parakeet keeps a separate audio stream for each speaker. [Group replies](control/docs/AUTONOMY.md#conversation) uses names and recent spoken replies to decide when Kiku should answer a question addressed to “you”. Guests can opt out with `/leave` and return with `/join`. **Voice memory is on by default** for new Discord profiles and previously unconfigured guests. Brain stores eligible transcripts separately per speaker. Each participant can use `/callstatus memory:false` to stop future storage or `/callstatus memory:true` to resume on this server. [Learn how call profiles work](docs/STUDIO.md#group-call-profiles).

In busy Discord groups, a slow API reply gets a short chance to speak. **Next queued** means Kiku kept the newest follow-up. Say “Kiku, stop” to cancel. While an answer is pending, “Kiku, forget my question” withdraws your own question and leaves another caller’s queued question in place.

Kiku can bring a relevant remark back into a conversation after several interruptions. For questions like “Where do I live?”, it keeps each speaker’s statements separate even if two people have the same display name. A spoken introduction can clarify a nickname for this audience. Conflicting names stay ambiguous. [Conversation checks and limitations](docs/BENCHMARKS.md#brain-and-conversation-replay)

To investigate missed or repeated replies, open **Settings → Debug**. [Channel debugging](docs/STUDIO.md#channel-debugging) is off by default. It records local text and playback events for participating speakers in Discord Cascade calls.

Open **Brain** during a call. The bottom bar shows the local conversation model or API provider and model, the current reply stage and brief interruption or error notices. It stays visible with captions hidden. [Group reply settings](control/docs/AUTONOMY.md#conversation) explain when Kiku listens or answers. With Parakeet, a brief sound alone is less likely to interrupt a reply.

Brain shows when it checks saved speech, finds no new facts or has a suggestion awaiting review. A check can finish after you leave a call. A blocked model change needs another click after the check finishes.

Live captions appear under each speaker’s name. They fade away after speech ends. Expand transcript history to revisit a line. When Brain confirms a new memory, a thread follows the speaker’s branch and slows as it reaches the memory. The new point appears as the thread reaches it. [How live captions work](control/docs/UI.md#live-captions) · [Watch the 18-second Studio demo](https://github.com/levox00/Kiku/releases/download/v0.50.2/Kiku-Brain-Flow.mp4)

[![Synthetic group call in Brain with speech detected and the memory check in progress](docs/media/kiku-brain-live.png)](docs/media/kiku-brain-live.png)

Say “Mira and I are a couple” and Brain can suggest Mira as the name you mentioned. That suggestion cannot link a Discord account. An immediate correction from the same speaker can cancel an outdated suggestion in the current batch. Older approved memories stay unchanged.

Explain a phrase naturally, for example “Around here, Waffel means the end of the workday.” Open **Brain → Kiku → Vocabulary → Slang** for expressions or **Brain → speaker → Communication → Inside jokes** for personal references. Select a pending item, click **Review suggestion**, check the original line and choose **Approve memory** to allow recall within its authorized audience. [See the vocabulary example](docs/STUDIO.md#slang-and-inside-jokes).

In [Brain](docs/STUDIO.md#memory-folders), each person gets a separate branch by default. Follow a topic such as **Projects → Kiku** outwards to its memories. Folder counts include items in review. The activity bar shows pending or stalled transcripts for the desktop profile. Kiku only retrieves approved memories allowed for the current audience. With automatic memory enabled, Kiku skips common greetings and microphone checks before sending speech to the local memory service. Other speech may still be stored as evidence.

<details>
<summary>Memory graph</summary>

[![Brain with synthetic profile, interests, preferences and project folders branching from one person](docs/media/kiku-brain-folders.png)](docs/media/kiku-brain-folders.png)

</details>

## Desktop tour

To add an avatar, link [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer) under **Companion → Kiku Waifu**. The call preview stays in that tab and the camera starts off. [Try a movement](https://levox00.github.io/Kiku-Waifu/) or [plan your own with Kiku Waifu](https://github.com/levox00/Kiku-Waifu).

<details>
<summary>Avatar setup</summary>

[![Kiku Waifu · Desktop tour](docs/media/kiku-waifu.png)](control/docs/KIKU_WAIFU.md#call-view)

</details>

### Rehearse a group call

[Call replay](docs/CALL-REPLAY.md) simulates group conversations, speaker changes and provider outages without joining Discord. Filter the local report by speaker and outcome, or run the optional DeepSeek test through 9Router to check whether Kiku keeps three people named Alex apart.

### Compare conversation models

In **Models → Conversation**, click **↓ Kiku rating** to rank individual downloads. Compare the overall score or choose **Speakers**, **Corrections**, **Facts** or **Dialogue**. Each review covers twelve replies across four scripted English group chats. Untested editions stay **Unrated**. [Read the scripts, scoring guide and results](docs/CONVERSATION-RATING.md).

<details>
<summary>Preview the ranking for 1–3B models</summary>

![Studio ranking individual 1–3B downloads with four skill scores and a short review on each card](docs/media/kiku-ratings.png)

A checkmark identifies the selected edition. The outline follows the active card. The preview uses simulated installation status and scores from isolated local model runs.

</details>

**Qwen3.5 4B** includes a separate [Abliterated · Q6_K edition](control/docs/MODELS.md#qwen35-4b-abliterated) from the community. Click its chip to inspect the file, then choose **Use** after installing it.

### Small conversation models

Open **Models → Conversation → 1–3B** to compare LFM3, MiniCPM5, Ministral 3 and Granite 4.2. Each family offers an original release and a separate abliterated download. Ministral also offers an Unsloth conversion. [See the model cards and file sizes](control/docs/MODELS.md#small-conversation-models).

### LFM3 for local conversations

Find **LFM3 1.7B** under **Models → Conversation → All models**. Choose the LiquidAI original or a community edition from Vortecks or AtomicChat. [Compare the three downloads](control/docs/MODELS.md#lfm3-17b-for-conversation).

### Mixture of Experts for local conversations

In **Models → Conversation → Mixture of Experts**, choose a family and compare **Original**, **Unsloth** and **Abliterated** downloads. Granite 4.0 H Tiny and LFM2.5 8B have the smallest files. [Compare all 15 editions and memory estimates](control/docs/MODELS.md#mixture-of-experts-for-conversation).

<details>
<summary>Preview the Conversation model cards</summary>

![Five MoE model cards with edition selectors and download sizes in Studio's demo workspace](docs/media/kiku-moe.png)

</details>

### Discord integrations

The [Rust gateway](bot/README.md) handles all bundled Discord connections and reconnects. Studio keeps the same slash commands, moderation, voice playback and call controls. The installer includes the gateway. The previous default is archived on [legacy/javascript-bot](https://github.com/levox00/Kiku/tree/legacy/javascript-bot).

In [Personality → Character](docs/STUDIO.md#persona-prompt), edit the active Discord character and personality for your configured server and target user. **Improve prompt** sends only the draft and editing instructions to the selected model. Compare the suggestion before saving. Kiku asks the model to follow the current speaker’s language on every turn, including language changes during a call.

Give the bot a different name and picture in each server under [Personality → Server profile](docs/STUDIO.md#server-profile). Turn on **Use Discord name in conversations** to have the bot introduce itself by that server’s nickname and respond to it in calls. You can keep the same character and voice across servers.

Studio uses English examples and defaults for new Discord settings. Change **Reply language** independently in Relationships, Gaming and Events. Saved language choices and custom phrases are preserved.

Under [Discord → AI Actions](control/docs/DISCORD-ACTIONS.md#natural-requests), **Natural requests** lets the dialogue model propose an enabled action from a chat mention or spoken request. Try `@Kiku let everyone vote on what to play tonight: Minecraft, Valorant or Rocket League?` Review the question and choices before confirming. You can also supply nickname roulette entries in the message. Both saved lists are optional.

To invite Kiku from chat, open [Discord → AI Actions](control/docs/DISCORD-ACTIONS.md#join-call) on your command server. Enable **Discord actions**, **Chat mentions** and **Join call**, check **Request access** and save. Enter a voice channel, select the bot’s real mention, type `@Kiku join` and choose **Confirm**. You can also use `/join` directly.

Ask “Who’s in the call?” in a Discord Cascade call. Kiku checks the current voice channel, including silent listeners. For “What is Sam playing?”, Sam can say **Kiku gaming on** followed by **Kiku share game on** with [game activity enabled](control/docs/DISCORD-SOCIAL.md#gaming). [Optional follow-ups](control/docs/AUTONOMY.md#initiative) require everyone’s Events opt-in.

Open [Companion → Autonomy](control/docs/AUTONOMY.md) to choose when Kiku speaks in group calls, tune her humor and set timers for her own server mutes, deafens and moves. Select a server and save. Autonomy starts off.

With [Conversation tools](control/docs/AUTONOMY.md#conversation-tools), Kiku can notice an unresolved choice across several turns and offer a poll without a command. Start in **Preview only**. Enable **Events**, ask everyone in the call to say “Kiku events on” and select **Cascade voice**. Enable **Natural requests**, **Voice requests** and the individual actions in **AI Actions**. Automatic posting and contextual moderation each have separate switches. Recent remarks go to the configured text model, which may be external.

Start with [chat and mentions](control/docs/DISCORD.md#chat-and-recaps). For [voice moderation](control/docs/UI.md#voice-moderation), leave **Preview only** enabled while checking recognition errors and permissions. [Explore Studio](docs/STUDIO.md#desktop-tour).

To review the bot’s access, choose a server in **Discord → Moderation → Rules**. Use **Check permissions** to reopen the [permission report](control/docs/UI.md#actions-and-permissions).

## Benchmarks

The voice speed test measures each stage. Local Opus replay measures the delay from the end of speech to the first audible frame. [Compare results on your hardware](docs/BENCHMARKS.md#compare-on-your-system).

## Community

[Questions](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Share an example](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Ideas](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Bugs and feature requests](https://github.com/levox00/Kiku/issues/new/choose)

Include the steps you tried. Remove credentials, private files and personal information before posting.

[Support](SUPPORT.md) · [Contribute](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Private security reports](SECURITY.md)

The project uses [PolyForm Noncommercial 1.0.0](LICENSE). Models and external runtimes have [separate licenses](LICENSING.md).

<details>
<summary>Star history</summary>

<a href="https://www.star-history.com/?repos=levox00%2FKiku&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=dark">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=light">
    <img alt="GitHub stars over time for levox00/Kiku" src="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date">
  </picture>
</a>

</details>
