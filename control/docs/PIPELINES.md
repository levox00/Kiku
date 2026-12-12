# Voice architectures in Kiku

Studio offers **Cascade** and **Duplex**. A call keeps the mode selected when it starts. [Model setup](MODELS.md) · [Control bridge](BRIDGE.md) · [Voice settings](TTS.md)

## A – Cascade

Fresh installations use the [Kiku Nerve preset](../../docs/STUDIO.md#kiku-nerve). Speech recognition, dialogue and synthesis are independently selectable.

```text
Discord audio → native Nemotron → Qwen3 0.6B FP32 → VoxCPM2 → Discord audio
                                        ↕
                               optional local Brain
```

Native Nemotron accepts a single microphone. Use Parakeet v3 for multiple speakers. During a solo conversation, a local draft can prepare text and the first spoken sentence while the recognizer checks for a continuation. A changed transcript, model, voice, listener or Brain context can invalidate it. Audio remains private until the final turn passes the checks. The usual Cascade works with other supported recognizers and voices.

Audio capture continues during playback. A bounded two-chunk output buffer allows synthesis to overlap playback. An interruption normally discards buffered output. A dialogue or synthesis failure ends the affected turn. After three consecutive failures in one component, Cascade pauses for 15 seconds. A successful turn clears the corresponding failure count.

### Short listener responses

In a private, one-person Cascade call with native Nemotron, Kiku silences playback when the caller starts speaking. If a reply is still being generated and has already reached playout, Kiku can pause the existing queue. A final “mhm”, “mm-hmm” or “uh-huh” lasting up to 650 ms can resume it at the next frame. Partial transcripts cannot restart playback. Kiku skips a second dialogue response and Brain lookup for that sound. Existing consent rules for transcript storage still apply.

A correction such as “mhm, but I meant the other one” interrupts the reply. A reply containing a question mark, a group session, changed permissions, a different listener or a missing final prevents resumption. Kiku discards a paused reply after 1.6 seconds without confirmation. These limits apply only while someone interrupts playback. They add no wait to a normal turn.

The checks use simulated English and German transcripts, a controlled synthesis stream and the live playback queue. Real microphone recognition and Discord playback timing have not been measured for this behavior.

The [component replay](../../docs/BENCHMARKS.md#studio-component-replay) used synthetic speech and a test memory. It measured local audio delivery. The [live Brain guide](LIVE_BRAIN.md) describes the separate memory service.

## B – Duplex

The internal pipeline name is `semi-full-duplex`. A speech-to-speech model such as Haru processes the conversation directly. A separate optional transcription path can feed authorized final transcripts into Brain.

```text
Discord audio per speaker → mix → speech-to-speech model → Discord audio
                          ↘ optional transcription → Brain
```

At the start of a solo call, [the Studio host](../../setup/studio-host.mjs) can include up to six active personal memories, limited to 900 characters in total. Group calls omit this private brief. This startup path does not provide a continuous stream of tool results to the speech model.

## Proposed native model

The [single-model development plan in German](../../docs/KIKU-FULL-DUPLEX-PLAN.md) describes a future checkpoint with simultaneous audio input and output, voice conditioning and a tool channel for Studio, Discord and Brain. It is a research proposal. No third runtime or model download is available.
