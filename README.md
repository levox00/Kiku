<p align="left"><img src="assets/kiku-mark.svg" width="56" height="56" alt="Kiku logo"></p>

# Kiku Discord Studio

[![Windows](https://img.shields.io/badge/platform-Windows-555555)](#getting-started)
[![Node.js](https://img.shields.io/badge/Node.js-%E2%89%A5%2022.13-555555)](#getting-started)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-555555)](LICENSE)

Kiku is a self-hosted AI voice companion for Discord on Windows. Run speech recognition,
conversation and voice synthesis on your hardware, choose the models for each stage,
and use the desktop app to manage models, measure latency and explore saved memories.

[How a reply works](#how-a-reply-works) · [Getting started](#getting-started) · [Desktop tour](#desktop-tour) · [Benchmarks](#benchmarks) · [Contributing](CONTRIBUTING.md)

![Kiku Test Center with selectable speech, dialogue and voice models and one completed offline test](docs/media/kiku-test-center.png)

*The Windows app, rendered with demo data and a recorded offline test result.*

## How a reply works

Choose **Cascade** to swap the recognizer, dialogue model and voice individually.
Choose **Duplex** to run a speech-to-speech model such as Haru-4B Q6_K on Vulkan.

```mermaid
flowchart TD
    Voice["Discord voice input"] --> Mode{"Voice mode"}
    Mode -->|Cascade| ASR["Speech recognition"]
    Mode -->|Duplex| Duplex["Speech-to-speech model"]
    ASR --> Brain{"Brain context available?"}
    Brain -->|Yes| Search["Search memories allowed for the listeners"]
    Brain -->|No| Dialog["Dialogue model"]
    Search --> Dialog
    Dialog --> TTS["Text-to-speech"]
    TTS --> Reply["Audio back to Discord"]
    Duplex --> Reply
```

In Cascade, Brain can use embeddings to rank eligible memories. It can also
search by keyword while the embedding worker starts. The dialogue model can
reply without saved context. [Brain and consent](control/docs/LIVE_BRAIN.md)

## Getting started

You need Windows, Git, the Rust toolchain with the Windows C++ build tools, and a
Discord bot that can join and speak in your server's voice channels. The installer
checks or installs Node.js 22.13 or later and FFmpeg. Model downloads need several
gigabytes of free disk space. GPU requirements depend on the stack you choose.

1. Clone the repository and run `INSTALL.cmd` from its root.
2. Fill in `DISCORD_TOKEN` and `DISCORD_GUILD_ID` in the local `.env` file.
3. Build the desktop app with `cargo build --manifest-path control/Cargo.toml`.
4. Run `KIKU-START.cmd`, then open `KIKU-CONTROL.cmd`. Use **Models** to download
   or select the speech recognizer, dialogue model and voice for Cascade.

> [!TIP]
> Try **Test Center → Voice speed test** with a WAV before joining a Discord call.

<details>
<summary>First Discord call checklist</summary>

- [ ] Confirm the bot can connect to and speak in your voice channel.
- [ ] Join the channel and run `/join`.
- [ ] Say a short sentence and listen for Kiku's reply.
- [ ] Run `/leave` to end the session.

</details>

<details>
<summary>Model runtimes and optional Brain setup</summary>

A fresh checkout contains source code. Follow the model guide to set up the
runtimes and any reference-based voice you want to use. A first launch can
download the 5.61 GB Haru Q6_K weights. For local Cascade dialogue, **Settings →
Dialog Runtime** lets you choose CUDA or Vulkan and adjust GPU offload.
The optional Brain service has its own build and database setup.
[Model and runtime setup](VOICE-MODELS.md) · [Runtime settings](control/docs/MODELS.md#dialog-gpu-offload) · [Brain service](Brain_Cascade_Starter/README.md)

</details>

## Desktop tour

The screenshots show the Windows app with demo data. Click a preview to view
it at full size.

| Models | Dialog Runtime |
| --- | --- |
| [![Models page with Haru 4B Q6_K selected and alternative speech-to-speech models listed](docs/media/kiku-models.png)](docs/media/kiku-models.png) | [![Settings page with Auto, CUDA and Vulkan choices and GPU layer controls](docs/media/kiku-runtime-settings.png)](docs/media/kiku-runtime-settings.png) |

<details>
<summary>Brain graph and personality presets</summary>

[![Brain workspace showing a synthetic conversation-memory graph](docs/media/kiku-brain.png)](docs/media/kiku-brain.png)

[![Personality page with the AI name, editing modes and three demo presets](docs/media/kiku-personality.png)](docs/media/kiku-personality.png)

</details>

<details>
<summary>Navigation demo</summary>

![Short recording of navigation in the Kiku desktop app](docs/media/kiku-tour.gif)

</details>

<details>
<summary>Which models should I start with?</summary>

For Cascade, start with Qwen3.5 4B Q6_K and a Piper voice for your language.
For voice cloning, choose a compatible TTS model and provide a reference you have
permission to use. For Duplex, Haru-4B Q6_K is the Haru option. PersonaPlex and
Moshika are separate English-language backends. [Model catalog](control/docs/MODELS.md)

</details>

## Benchmarks

| Method | What it measures |
| --- | --- |
| Test Center WAV | Offline timings for speech recognition, dialogue and synthesis |
| Local Opus replay | Time from the end of replayed speech to the first audible packet at a local receiver |

Results depend on the hardware, models, backend, warm-up and background load.
The benchmark report includes setup, sample sizes and accuracy checks.
[Benchmark report](docs/BENCHMARKS.md) · [Test Center guide](control/docs/TEST_STUDIO.md)

## Star History

<a href="https://www.star-history.com/?repos=levox00%2FKiku&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=dark">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date&amp;theme=light">
    <img alt="GitHub stars over time for levox00/Kiku" src="https://api.star-history.com/chart?repos=levox00%2FKiku&amp;type=date">
  </picture>
</a>

## Contributing

Issues and pull requests are welcome. Bug reports are easiest to reproduce when
they include the Windows version, model, backend and steps to see the issue.
Read the contribution guide for local checks and what to include with changes.
[Contribution guide](CONTRIBUTING.md) · [Open an issue](https://github.com/levox00/Kiku/issues/new/choose) · [Support](SUPPORT.md)

[Code of Conduct](CODE_OF_CONDUCT.md) · [Security policy](SECURITY.md)

Kiku is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
Models and external runtimes carry their own licenses.
