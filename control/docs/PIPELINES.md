# Pipelines – Two Voice Architectures

**Goal:** Two switchable designs behind one interface: a 3-layer text cascade and a semi-full-duplex speech model, both with speaker-aware memory.

**Index:** [PLAN.md](../PLAN.md) · related: [MODELS.md](MODELS.md) (`model roster`), [BRIDGE.md](BRIDGE.md) (`call control`), [UI.md](UI.md) (`switch in the UI`), [ROADMAP.md](ROADMAP.md).

## A – 3-layer cascade

A single dialogue or TTS failure ends that turn, rather than disabling the call. Three consecutive failures in the same component pause the cascade for 15 seconds; the next utterance after that interval can retry. A successful component run clears its failure count. This recovery is covered by isolated automated tests; it has not yet been verified in a live Discord call.

TTS output passes through a bounded two-chunk playback buffer without dropping queued audio. The next sentence can start synthesizing while the previous one plays; barge-in discards the buffered output. Ordering and cancellation have automated tests, and an isolated synthetic test observed the overlap with real Piper. Discord playout latency has not yet been measured for this change.

```
Discord Opus per user → VAD → Parakeet ASR (speaker label) → Brain (text LLM, memory, personality) → Kokoro TTS → Opus
```

- [ ] Per-user microphone streams stay separate until the mix, so `who spoke` is known for free.
- [ ] Brain receives `Alex: …` lines plus memory and personality briefs.
- [ ] Extra input is trivial: typed Discord messages, MCP tools, buttons.
- Trade-off: higher latency, less barge-in, three models in VRAM.

## B – Semi-full-duplex (Haru / moshi)

```
Discord Opus per user → mix → Haru S2S ⇄ speech out
                                  ↘ ASR side channel → Brain memory (speaker labels)
```

- [x] Haru full-duplex live voice with interruption (bot side).
- [ ] ASR side channel writes speaker-attributed memories without touching the voice path.
- [ ] Optional text injection into the system prompt between turns.
- Trade-off: natural voice and barge-in, but no true interleaved text input.

## Comparison

| Criterion | A �� Cascade | B – Semi-full-duplex |
|---|---|---|
| Voice quality | depends on TTS | Haru cloning (best German) |
| Latency | higher (3 stages) | lowest |
| Barge-in | limited | native |
| Text/MCP input | native | via side channel only |
| Speaker labels | exact | exact (ASR side channel) |
| VRAM on 12 GB | tight | comfortable |

## Decision

- [ ] Default B for calls, A available for tool-heavy sessions.
- [ ] Both share the same Brain and memory; only the audio path differs.
