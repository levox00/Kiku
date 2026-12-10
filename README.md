<p align="left"><img src="assets/kiku-mark.svg" width="56" height="56" alt="Kiku logo"></p>

# Kiku Discord Studio

[![Windows](https://img.shields.io/badge/platform-Windows-555555)](#getting-started)
[![Node.js](https://img.shields.io/badge/Node.js-%E2%89%A5%2022.13-555555)](#getting-started)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-555555)](LICENSE)

Kiku is a self-hosted AI voice companion for Discord on Windows. Run speech recognition,
conversation and voice synthesis on your hardware, choose the models for each stage,
and use the desktop app to manage models, measure latency and explore saved memories.

[Getting started](#getting-started) · [Models and memory](#models-and-memory) · [Benchmark report](docs/BENCHMARKS.md) · [Contributing](CONTRIBUTING.md)

![Kiku Test Center with selectable speech, dialogue and voice models and one completed offline test](docs/media/kiku-test-center.png)

*The Windows app, rendered with demo data and a recorded offline test result.*

## What you can do

- **Build a voice pipeline.** Cascade mode combines separate speech recognition,
  dialogue and text-to-speech models. Duplex mode can use Haru-4B Q6_K on Vulkan.
- **See what is running.** The Models and Test Center pages show selected and loaded
  models, VRAM estimates and controls to unload individual workers.
- **Compare latency on your hardware.** Run the same local WAV through different model
  combinations and see when audio starts and how long synthesis takes.
- **Explore saved context.** The Brain workspace shows people, facts and relationships.
  Memory features are optional and have separate consent and visibility controls.

## Getting started

You need Windows, Git, the Rust toolchain with the Windows C++ build tools, and a
Discord bot that can join and speak in your server's voice channels. The installer
checks or installs Node.js 22.13 or later and FFmpeg. Model downloads need several
gigabytes of free disk space. GPU requirements depend on the stack you choose.

1. Clone the repository and run `INSTALL.cmd` from its root.
2. Fill in `DISCORD_TOKEN` and `DISCORD_GUILD_ID` in the local `.env` file.
3. Build the desktop app with `cargo build --manifest-path control/Cargo.toml`.
4. Run `KIKU-START.cmd`, then open `KIKU-CONTROL.cmd`. Use **Models** to download
   or select the speech recognizer, dialogue model and voice for Cascade. A first launch can download the 5.61 GB Haru Q6_K weights.
5. Join a Discord voice channel and use `/join`. Use `/leave` when you finish.
   For an offline check first, open **Test Center → Voice speed test** and choose a WAV.

A fresh checkout contains source code. Set up the model runtimes and any
reference-based voice you want to use. In **Settings → Dialog Runtime**, choose CUDA or Vulkan and adjust the dialog GPU offload. [Runtime settings](control/docs/MODELS.md#dialog-gpu-offload)

For the optional Brain service, follow the
database and build instructions in the model guide. [Model and runtime setup](VOICE-MODELS.md) · [Brain service](Brain_Cascade_Starter/README.md)

## Models and memory

**Cascade** is the modular voice pipeline. Start with Qwen3.5 4B Q6_K for dialogue
and a Piper voice for your language. For voice cloning, choose a compatible TTS
model and provide a reference you have permission to use.

**Duplex** runs a speech-to-speech model. Haru-4B Q6_K is the Haru variant offered
by Kiku. PersonaPlex and Moshika are separate English-language backends with their
own capabilities and requirements. [Model catalog](control/docs/MODELS.md)

**Brain** stores approved context locally when enabled. Optional embeddings help
retrieve relevant memories, and audience permissions govern what can be used in a
reply. [Brain and consent](control/docs/LIVE_BRAIN.md)

<details>
<summary>Desktop screenshots and navigation demo</summary>

![Models page with Haru 4B Q6_K selected and other speech-to-speech backends listed](docs/media/kiku-models.png)

![Kiku Brain workspace showing a synthetic conversation-memory graph](docs/media/kiku-brain.png)

![Short recording of navigation in the Kiku desktop app](docs/media/kiku-tour.gif)

</details>

## Benchmarks

The app's WAV test records offline stage timings. Local Opus replay measures a
different interval, from the end of replayed speech to the first audible packet
at a local receiver. Results depend on the GPU, models, backend, warm-up and
background load. The benchmark report lists the test setup, sample sizes,
accuracy checks and which latency improvements were measured. [Benchmark report](docs/BENCHMARKS.md) · [Test Center guide](control/docs/TEST_STUDIO.md)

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
[Contribution guide](CONTRIBUTING.md) · [Open an issue](https://github.com/levox00/Kiku/issues/new)

Kiku is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
Models and external runtimes carry their own licenses.
