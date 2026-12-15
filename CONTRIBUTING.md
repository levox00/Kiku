# Contributing to Kiku

Bug fixes, documentation, accessibility improvements, runtime compatibility
checks and reproducible benchmark reports are welcome.

## Report an issue

Pick the form for a bug, suggestion or performance measurement. Use the private
reporting path for potential vulnerabilities.
[Issue chooser](https://github.com/levox00/Kiku/issues/new/choose) · [Security policy](SECURITY.md)

Include your Windows version, GPU and driver, Kiku commit, selected model IDs and
runtime (CPU, CUDA or Vulkan). Describe the steps, what you expected and what
happened. For audio issues, say whether you used an offline WAV, local replay or a
Discord call. Use a short synthetic sample where possible.

Keep Discord tokens, server and user IDs, private recordings, transcripts,
database exports and personal paths out of issues and attachments. Use redacted
logs or synthetic data for screenshots and examples.

## Open a pull request

1. Fork the repo, create a branch, and keep the change focused. Use an issue for
   design discussion when the change affects several components.
2. Explain the behavior change and how you verified it. Update the affected
   documentation. Attach a screenshot or brief recording for a visible UI change.
3. Run the checks that apply to your change. Note hardware or integration checks
   that require a model download, a different GPU or access to a Discord server.

From the repository root:

```powershell
cargo test --manifest-path bot/Cargo.toml -j 2
cargo build --manifest-path bot/Cargo.toml --bin kiku-bot -j 2
cargo build --locked --manifest-path control/Cargo.toml -j 2
cargo test --locked --manifest-path Brain_Cascade_Starter/Cargo.toml -j 2
```

The same commands run in [`.github/workflows/ci.yml`](.github/workflows/ci.yml)
on pushes and pull requests to `main`. The runtime job reports `bot/` as absent
on branches that predate the Rust runtime and skips instead of failing; stacked
pull requests are expected to stay unmerged until the runtime PR lands.

The bot runtime is in `bot/`, the Rust desktop interface in `control/` and the
memory service in `Brain_Cascade_Starter/`. See the local `AGENTS.md` for
component-specific guidance.

For desktop changes, use the [UI hierarchy checklist](control/docs/UI_HIERARCHY.md)
(German). Compare the same action across views and check that its icon, label
and behavior stay recognizable in a narrow window and with reduced motion.

## Report performance

Record the hardware, runtime and model revisions, thread counts, GPU offload
and test settings. Use the same input for comparisons. Report sample size,
cold and warm latency separately, plus transcript and answer correctness.
Label GPU memory figures as process snapshots, device snapshots or sampled peaks.
Use the [benchmark report](docs/BENCHMARKS.md) and
[Test Center guide](control/docs/TEST_STUDIO.md) for examples.

## Community and licensing

Read the [Code of Conduct](CODE_OF_CONDUCT.md) before participating. Use only
material you have permission to contribute and document third-party licenses when
adding an asset or integration. The repository uses the
[PolyForm Noncommercial License](LICENSE).