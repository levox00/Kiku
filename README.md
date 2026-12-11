<p align="left"><img src="assets/kiku-mark.svg" width="56" height="56" alt="Kiku logo"></p>

# Kiku Discord Studio

[![Windows](https://img.shields.io/badge/platform-Windows-555555)](#getting-started)
[![Node.js](https://img.shields.io/badge/Node.js-%E2%89%A5%2022.13-555555)](#getting-started)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-555555)](LICENSE)

Kiku is a self-hosted AI voice companion for Discord on Windows. Run speech recognition,
conversation and voice synthesis on your hardware, choose the models for each stage,
and use the desktop app to manage models, measure latency and explore saved memories.

[Getting started](#getting-started) · [Desktop tour](#desktop-tour) · [How a reply works](#how-a-reply-works) · [Benchmarks](#benchmarks) · [Contributing](#contributing) · [Support](SUPPORT.md)

[![Kiku Test Center with selectable speech, dialogue and voice models and one completed offline test](docs/media/kiku-test-center.png)](docs/media/kiku-test-center.png)

*The Windows app, rendered with demo data and a recorded offline test result.*

## Getting started

Use 64-bit Windows 10 or 11 with a discrete NVIDIA GPU and a current driver
with Vulkan support. Install Git, Rust and the Windows C++ build tools. Keep
several gigabytes of free disk space for model downloads. The installer uses
WinGet if it needs to install Node.js 22.13 or later or FFmpeg.

1. Clone the repository and run the installer in PowerShell.

   ```powershell
   git clone https://github.com/levox00/Kiku.git
   cd Kiku
   .\INSTALL.cmd
   ```

2. Create and install a bot in your Discord server with the `bot` and
   `applications.commands` scopes. Give it **View Channel**, **Connect** and
   **Speak** in the voice channel you plan to use. Put the bot token and server
   ID in `DISCORD_TOKEN` and `DISCORD_GUILD_ID` in the `.env` file created by the
   installer. Keep `.env` private. [Discord bot setup](https://docs.discord.com/developers/quick-start/getting-started)

3. Build the Windows app from the repository root.

   ```powershell
   cargo build --locked --manifest-path control/Cargo.toml
   ```

4. Install the runtimes for your chosen mode using the setup below. Run
   `KIKU-START.cmd`, then open `KIKU-CONTROL.cmd` once the bot is online.
   In **Models**, download and select your stack. Cascade is the default and
   uses a separate recognizer, dialogue model and voice.

<details>
<summary>Cascade setup with llama.cpp and Piper</summary>

The launcher installs speech.cpp for speech recognition. For a fresh Vulkan
llama.cpp and Piper setup, install Python 3.12 and run these commands from the
repository root after `INSTALL.cmd`.

```powershell
powershell -ExecutionPolicy Bypass -File setup/install-llama-vulkan.ps1
py -3.12 -m venv .venv
.\.venv\Scripts\python.exe -m pip install piper-tts==1.9.0
```

After launching Kiku, choose **Vulkan** in **Settings → Dialog Runtime**.
In **Models**, download and select **Nemotron 3.5 ASR Streaming 0.6B**,
**Qwen3.5 4B Q6_K** and a Piper voice for your language. **Kristin (Piper)**
is an English option. End the call and unload the dialogue and Brain models
before changing the dialogue runtime or GPU layers.
[CUDA and GPU offload settings](control/docs/MODELS.md#dialog-gpu-offload) · [Other models and voices](VOICE-MODELS.md)

Rerunning `INSTALL.cmd` with an existing `.venv` triggers the optional Haru
PyTorch setup.

</details>

<details>
<summary>Duplex models and optional memory</summary>

For Duplex, choose **Haru-4B Q6_K** in **Models**. Its weights are 5.61 GB and a
launch with Duplex enabled can download them if needed. PersonaPlex and Moshika
are separate English-language backends. Reference-based voices have their own
requirements. [Model and voice guide](VOICE-MODELS.md)

The optional Brain service has its own build and database setup.
[Brain service](Brain_Cascade_Starter/README.md) · [Brain and consent](control/docs/LIVE_BRAIN.md)

</details>

For an offline Cascade check, open **Test Center → Voice speed test** and choose
an uncompressed WAV. [Test Center guide](control/docs/TEST_STUDIO.md)

<details>
<summary>First Discord call checklist</summary>

- [ ] Join a voice channel where the bot can connect and speak.
- [ ] Run `/join`, say a short sentence and listen for Kiku's reply.
- [ ] Run `/leave` to end the session.

</details>

## Desktop tour

Click any demo screenshot to view it at full size.

[![Models page with Haru-4B Q6_K selected and other speech-to-speech models listed](docs/media/kiku-models.png)](docs/media/kiku-models.png)

<details>
<summary>Dialog Runtime settings</summary>

[![Dialog Runtime settings preview with CUDA and 12-layer offload selected](docs/media/kiku-runtime-settings.png)](docs/media/kiku-runtime-settings.png)

</details>

<details>
<summary>Brain graph and personality presets</summary>

[![Brain workspace showing a synthetic conversation-memory graph](docs/media/kiku-brain.png)](docs/media/kiku-brain.png)

[![Personality page with the AI name, editing modes and three demo presets](docs/media/kiku-personality.png)](docs/media/kiku-personality.png)

</details>

<details>
<summary>Navigation demo</summary>

![Short recording of navigation in the Kiku desktop app](docs/media/kiku-tour.gif)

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

In Cascade, Brain can use embeddings to rank eligible memories. It can also
search by keyword while the embedding worker starts. The dialogue model can
reply without saved context. [Brain and consent](control/docs/LIVE_BRAIN.md)

## Benchmarks

For solo Cascade with CPU Parakeet v3, the optional continuation profile can
join speech split at a pause. [Enable the experimental profile](control/docs/ASR-SIDECHANNEL.md#experimental-continuation-profile)

An optional CPU Cohere Nano profile is available for German conversations.
[Cohere setup](control/docs/ASR-SIDECHANNEL.md#experimental-cohere-nano-profile)

| Method | What it measures |
| --- | --- |
| Test Center WAV | Offline timings for speech recognition, dialogue and synthesis |
| Local Opus replay | Time from the end of replayed speech to the first audible packet at a local receiver |

Results depend on the hardware, models, backend, warm-up and background load.
The benchmark report includes setup, sample sizes and accuracy checks.
[Benchmark report](docs/BENCHMARKS.md)

## Contributing

- **Report a bug, suggest a feature or share a benchmark.** Choose the matching
  GitHub form and include your Windows version, model, runtime and steps to
  reproduce. [Open an issue](https://github.com/levox00/Kiku/issues/new/choose)
- **Propose a change.** The contribution guide covers local checks, pull
  requests and community expectations. [Contribution guide](CONTRIBUTING.md) · [Code of Conduct](CODE_OF_CONDUCT.md)
- **Get setup help.** Find installation, model and audio troubleshooting guides.
  [Support](SUPPORT.md)
- **Report a security issue privately.** [Security policy](SECURITY.md)

Kiku is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
Models and external runtimes carry their own licenses. [Licensing details](LICENSING.md)

## Star History

<a href="https://www.star-history.com/?repos=levox00%2FKiku&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=dark">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=light">
    <img alt="GitHub stars over time for levox00/Kiku" src="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date">
  </picture>
</a>
