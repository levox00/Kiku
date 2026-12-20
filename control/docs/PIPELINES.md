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

### Group context and corrections

Cascade can start tone preparation while looking up memories. When a verified solo answer is possible, tone preparation waits so the direct answer can skip it. The optional E5 ranking step has 350 ms within the existing 2.5-second Brain budget. An exact definition can bypass ranking. Access refusals end the lookup. A group with more than 50 listeners cannot use voice memory retrieval.

Up to six additional lines of speech can supplement dialogue history. Cascade looks back through at most 24 utterances and 120 seconds for these lines. A matching topic and a nearby correction by the same person can displace two unrelated remarks. Personal questions use the caller's own attributed context. For German and English follow-ups, a clear reference to a single participant in the preceding statement can supply a tentative hint for 20 seconds. The hint cannot authorize a tool, identify a Discord account or create a memory.

When a slow Discord answer has a queued follow-up, “Kiku, forget my question” can withdraw the speaker's own pending turn. A queued question from someone else still needs to pass the normal freshness and audience checks. The command does not erase transcripts. [Replay results](../../docs/BENCHMARKS.md#brain-and-conversation-replay)

### Short listener responses

In Cascade, a listener can briefly acknowledge an explanation without requesting a second answer. Examples include “mhm”, “uh-huh”, “I see”, “ah, okay”, “ach so” and “verstehe”. Kiku can also recognize brief laughter. The check matches a whole utterance and runs locally. No classifier request is sent to a provider.

- **Parakeet** can pause the playback queue in a private or group call, including the last buffered frames. The original turn can survive a rejected noise burst while a model is still generating. A confirmed onset pauses playback after about 200 ms of audible input. Shorter finals can arrive before that threshold. Kiku checks at most 900 ms of active audio within a 1.4-second region, allowing for recognizer padding.
- **Native Nemotron** can resume an active, audible explanation in a private call when the final segment lasts up to 650 ms. Partial transcripts cannot restart playback.

For verbal feedback, Kiku must already be speaking and its reply must contain no question mark. Bare “yes”, “no” or “okay”, a question and a correction like “I see, but wait” continue through normal turn handling. An addressed “Kiku, stop” clears the reply. Usual Discord addressing, moderation, tool and transcript consent rules still apply. The pause protects conversation playback and generation. Tool requests have their own interruption rules.

A changed audience, microphone, permission or voice, a second confirmed interruption or a missing final prevents resumption. A pause expires after 1.6 seconds. This adds no delay to turns without interruptions.

The Windows Studio host was exercised with synthesized German clips, Parakeet Ultra, local Piper playback and a fixed test reply. “Ah, okay”, “Verstehe” and a short laugh continued the original reply. “Ach so” was transcribed as a name in one sample and still interrupted. Group checks used simulated speakers and the actual playback queue. No live Discord call or physical microphone was used.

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
