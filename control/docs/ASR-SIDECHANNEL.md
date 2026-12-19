# ASR Side Channel – Speaker-attributed transcripts for the brain

**Goal:** when someone speaks in a live call, their transcript reaches the brain immediately *as that person*, without changing the speech-to-speech voice path.
**Index:** [PIPELINES.md](PIPELINES.md) · [MODELS.md](MODELS.md) · [LIVE_BRAIN.md](LIVE_BRAIN.md) · [BRIDGE.md](BRIDGE.md)
**Current implementation:** `AsrHub` feeds speech.cpp in 160 ms chunks and, after 120 ms without packets, flushes the remainder and adds an 800 ms silence tail for VAD. The offline Redux worker instead receives a completed five-second frame. A synthetic short-utterance CPU test using real speech.cpp (Nemotron and Parakeet v3), Redux, Piper and Silero completed with stdin still open; this is not a Discord call or a latency guarantee.

For speech.cpp, ASR segment offsets are mapped to locally observed packet-arrival times captured before decoding. The mapping excludes padding and marks dropped audio or clock shifts as uncertain. These are arrival estimates, not exact speech or word timestamps. The Test Center shows the estimated local speech-end-to-transcript delay only when this mapping is usable; it does not measure network playback. When offsets are unavailable (including the current Redux worker), the segment is marked `finalized_only`. The callback includes start, end, finalization and quality, but the current Brain database persists only its existing `at_ms` field; it does not yet retain the separate quality and interval metadata. Older records may use completion time. Live-call validation remains outstanding.

Each attached speaker stream gets a fresh random identifier, so its per-stream transcript sequence does not reuse an external ID after reconnecting or restarting.

Optional [voice moderation](UI.md#voice-moderation) inspects finalized segments before any dialogue continuation merge. It ignores drafts and partials. Repeated deliveries with the same worker item ID, stream and speaker count once within the last 256 matched items in the call. Workers without item IDs provide no way to distinguish a redelivery from a new utterance. Two separate occurrences in a single segment can earn two points. Only the highest newly reached action runs.

Kiku processes a speaker's live points in order, even while a warning is being sent. Each lookup rechecks the speaker's stream, microphone, listening policy and current session. Enabling rules does not enable transcription or memory.

An isolated Windows run used synthetic Piper audio (Thorsten and Lessac), 24 kHz mono frames, speech.cpp 0.12.0 with CPU Parakeet v3 Q8_0 and Silero v6.2, and a simulated server in preview. “Kiku, Abflug!” matched Funny, “Hey, you idiot!” matched Serious and “Das ist ein Test” matched neither. Parakeet transcribed “Guten Flug” as “Guten Schlug”, so that custom phrase missed. No live Discord connection or moderation action was used.

The following sections preserve the original research and may describe older code or paths.

## Experimental continuation profile

For a solo Cascade call with **Parakeet TDT 0.6B v3 Q8_0** on CPU, add the
following to the local `.env` and restart Kiku. Set the value to `standard`
to return to the default.

```dotenv
KIKU_VOICE_ENDPOINT=continuation
```

The profile uses 80 ms ASR chunks, 350 ms of silence, 300 ms of speech
padding and two ASR CPU threads. A second local Silero worker uses one CPU
thread to detect resumed speech promptly. Python 3.12 from `INSTALL.cmd`,
the bundled speech.cpp 0.12.0 runtime and its cached Silero model are
required. Start a regular Parakeet session first if the cache is empty.
Kiku keeps the standard profile when the helper is unavailable when the
call starts.

When a speaker resumes, Kiku can join consecutive pieces from the same
stream with a short capture gap, provided the earlier reply has yet to reach
playback and the audience and memory scope still match. Each original
segment follows the existing Brain consent path. Group calls and other
ASR models use their standard endpoint. Verification used a local Opus-to-UDP
replay and automated checks of the session guards.
[German conversation-pause benchmark](../../docs/BENCHMARKS.md#german-conversation-pauses)

## Experimental Cohere Nano profile

This Windows profile runs **Cohere Transcribe 2 Nano Q4_K_M** on CPU for
German speech in solo Cascade calls. It uses Parakeet v3 as its fallback.
Select **Parakeet TDT 0.6B v3 Q8_0** in Models and run a regular call first
to populate the speech.cpp Silero cache. The dialogue runtime can use
either CUDA or Vulkan.

Install the verified native runtime, 335 MB model and separate CPU Python
environment from the repository root. The installer uses Python 3.12 from
`INSTALL.cmd`, or accepts its executable path with `-Python`.

```powershell
.\setup\install-cohere.ps1
```

Set `KIKU_VOICE_ENDPOINT=cohere` in the local `.env` and restart Kiku.
When the app's language is set to Auto, this profile uses German recognition.
Selecting another language uses Parakeet. Use `standard` to return to the
default endpoint.

Kiku starts the Cohere worker while joining an eligible solo call.
The prepared worker primes the CPU decoder with generated silence
while the voice activity detector starts. The first permitted
microphone packet starts the live input. Canceling the join stops
the worker.

The worker confirms speech boundaries after 350 ms of silence. It may
decode a candidate after 180 ms, but passes the transcript to Cascade
only when the detector confirms that region. A failed worker replays
the retained, uncommitted audio through Parakeet while the call and
audience still match. Kiku keeps this audio in a bounded in-memory ring.
If audio packets pause, Kiku feeds elapsed silence in small frames so a
short packet gap does not simulate a longer speech pause.
These frames advance the detector clock while capture timestamps still
refer to received microphone packets.
If Silero reports the next onset before the preceding transcript
arrives, Cascade holds the earlier fragment for that specific ASR item
in the same solo call. A completed continuation with no recognized
words releases the preceding phrase.
With reliable capture timing, contributions of 2.4 seconds or longer
get a longer window before first playback. Kiku can prepare the reply
during that pause and cancel it if the caller continues.
In the same solo call, Kiku can rejoin consecutive Cohere segments
across a pause of up to 1.6 seconds after a contribution of at least
2.4 seconds if the earlier reply has yet to play. This rule leaves
the playback windows at 780 ms for one region and 900 ms after joined
speech. [Paired audio replay](../../docs/BENCHMARKS.md#recovering-longer-pauses-before-the-first-reply-plays)
Group and Duplex calls use their existing recognizers. This profile
applies to the live audio path. Test Center's offline WAV control uses
the model selected in Models.

[Local replay measurements](../../docs/BENCHMARKS.md#cohere-nano-with-automatic-speech-boundaries)

### Experimental local dialogue draft

For German solo Cascade, select **German** and **Qwen3.5 4B Q6_K** in
Kiku. With the Cohere profile installed, set these values in the local
`.env` and restart Kiku.

```dotenv
KIKU_VOICE_ENDPOINT=cohere
KIKU_VOICE_DIALOG_DRAFT=1
```

The draft uses the built-in local dialogue server and a loopback Brain
address. Speech regions from 350 ms through 2.4 s can start recognition
after 80 ms of tentative silence. Regions over 2.4 s and up to 8 s can
start after 120 ms with the same checks. Playback requires the 350 ms
confirmation and uses the prepared dialogue only when the region,
transcript, audience and complete prompt match. Longer and joined turns
retain their usual listening window before first playback. Only confirmed
transcripts go through the existing Brain consent and history flow.
Set `KIKU_VOICE_DIALOG_DRAFT=0` to use the standard Cohere profile.
[Integrated replay results](../../docs/BENCHMARKS.md#integrated-local-dialogue-draft) · [Longer-region CPU replay](../../docs/BENCHMARKS.md#preparing-dialogue-for-longer-speech-regions)

When the previous reply has yet to play, Kiku can prepare a joined
reply using the unheard opening and the next tentative region. The
draft uses the same speaker, capture stream and pause limits as
continuation recovery. The confirmed joined transcript and complete
prompt must still match before the prepared dialogue is used.
[Paired receiver measurements](../../docs/BENCHMARKS.md#preparing-the-exact-joined-reply-before-confirmation)

After speech resumes, Cohere retries the current tentative boundary on the
next audio frame when the decoder was busy. The profile keeps one native
decoder per speaker and the same silence requirement for confirmation.
[Busy-decoder replay](../../docs/BENCHMARKS.md#retrying-a-boundary-after-a-busy-decoder)

The local dialogue server sends prompt-progress events for tentative
responses. These events let it release a cancelled draft during prompt
processing when the caller resumes speaking.
[CPU cancellation benchmark](../../docs/BENCHMARKS.md#releasing-a-cancelled-cpu-draft-sooner)

For CUDA on the benchmark system, **22 layers** used about 2.6 GiB of
dedicated dialogue VRAM. **26 layers** used about 3.0 GiB and saved
96 ms at the paired median with the draft enabled. Select the offload
level under **Settings → Runtime → Dialog Runtime → Dialog GPU offload**.
[CUDA profile comparison](../../docs/BENCHMARKS.md#cuda-offload-with-the-integrated-dialogue-draft) · [Earlier recognition and playback checks](../../docs/BENCHMARKS.md#earlier-decoding-with-sample-timed-playback)

#### Experimental direct replies from an approved memory

With the German solo Cascade draft profile above and local E5 embeddings,
set `KIKU_VOICE_DIRECT_MEMORY=1` in `.env` and restart Kiku. A question
such as “Wann öffnet meine Werkstatt am 12. April?”, “Welche Farbe hat
mein Fahrrad?” or “Wie heißt meine Katze?” can go straight to the
selected voice if an active, ranked Brain memory explicitly supplies the
requested detail. The rule checks the complete scoped snapshot of up to
50 active memories. For a dated start time, the rule treats “beginnt” and
“startet” alike. It still requires the same event, date, and one consistent
time. The same first-person ownership check accepts “mein” and “meine”
when recognition drops the ending. For a known color or name, an explicit
update such as “Mein Fahrrad ist jetzt gelb” in the same conversation
history takes priority for the reply as session context. For a question
like “Was kostet die Reparatur?”, Kiku can read back a single exact euro
amount from a matching note such as “Die Reparatur kostet 72,50 Euro.”
Kiku checks the whole scoped snapshot for competing exact amounts. With
a price note in the ranking and two different exact amounts in the
snapshot, it says that the price information conflicts. Price ranges,
estimates, and recent price remarks use the dialogue model.

Two separate supported questions can be answered in order when both
answers come from the same complete, ranked snapshot. Kiku synthesizes
each verified answer separately. Ambiguous notes, unsupported questions
and incomplete snapshots send the full request through dialogue. Set
`KIKU_VOICE_SAVED_CLOCK=1` to enable only the clock rule.

A tentative transcript can identify this route before starting a dialogue
draft. Only the confirmed transcript can request synthesis, using a fresh
Brain lookup and the current audience. Playback follows the same listening
window and interruption rules as generated replies.

A continuation, an audience change or the lookup deadline cancels the
turn's pending Brain work. The E5 worker receives one inference at a time.
It can finish the request it is already processing while Kiku discards its
result and removes cancelled requests that are still waiting in the host.
[E5 cancellation replay](../../docs/BENCHMARKS.md#discarding-cancelled-e5-requests)

##### Combined CPU configuration

For a single German caller, select **Qwen3.5 4B Q6_K** and **Piper
Thorsten**, then choose **CPU** under **Settings → Runtime → Dialog Runtime**.
Use the local Brain service with E5 embeddings and the installed Cohere
profile. The combined replay used these settings in `.env`.

```dotenv
KIKU_VOICE_ENDPOINT=cohere
KIKU_VOICE_DIALOG_DRAFT=1
KIKU_VOICE_DIRECT_MEMORY=1
KIKU_VOICE_SENTENCE=clause
```

With `KIKU_VOICE_SENTENCE=sentence`, Piper waits for complete sentences.
Direct replies from verified notes still use the same path. See the combined
test for examples of reply timing and a pause observed with clause playback.
[Combined CPU replay](../../docs/BENCHMARKS.md#combined-cpu-profile-with-direct-memory-replies)

## 1. Where the audio is today

```
Discord per-user Opus (48 kHz stereo)
  └─ live.js attachMic ······························· subscribe(user)            live.js:132,136
      └─ Opus decode ································· 48 kHz stereo PCM16          live.js:135,139
          └─ downsample ····························· 24 kHz mono PCM16             live-audio.js:4-11
              └─ s.mics.get(userId).input ············ PcmQueue, 10 × 20 ms frames  live.js:135,139
                  └─ startClock: mixFrames([...]) ···· 24 kHz mono, 960 B/frame     live.js:216 · live-audio.js:54
                      └─ bridge stdin ················ 24 kHz mono PCM16            live.js:218
                          └─ Haru S2S websocket ······ kinds 0/1/2                   bridge/live_audio.py:65-81
                              └─ bridge stdout ······ 24 kHz mono PCM16            live.js:199
                                  └─ PcmQueue → upsample → Opus 48 kHz stereo → Discord  live.js:173,181-184
```

- `mixFrames` averages only the non-silent frames, so the mix point no longer knows who spoke (`live-audio.js:54-59`).
- The bridge is a pure codec pipe: stdin/stdout are 24 kHz mono PCM16 (`bridge/live_audio.py:1-3,15-16`); WS kind 1 is audio, kind 2 an error string, and text frames are explicitly discarded (`:65-81`).
- The speech worker speaks protocol 4 (`src/speech-worker.js:1,29`). The client handles only `ready`, `fatal`, `chunk`, `error`, `end`, `cancelled` (`:44-59`); `chunk` is validated as base64 **PCM** (`:57,77`); input is base64 PCM (`:86`).
- The C API behind the worker can pass the model's own spoken text with every dialogue frame (`vendor/speech.cpp-0.12.0/speech.h:1397-1414`), but this app never reads it, and it is Haru's output text, not a transcript of the user.
- The moshi backend collects generated text from stdout (`src/models/moshi.js:200-202`), but `onText` is null (`:70`) and is never assigned anywhere.
- The codebase says it plainly: "Haru itself is speech-to-speech and exposes no transcript" (`src/brain.js:247-248`).

**Answer to Q1:** the live path carries PCM only. `speech.cpp` 0.12.0 *can* serve recognition (`speech asr`, and a `worker` of an ASR model), but this client pins `task: 'dialogue'` (`speech-worker.js:29,48`) and implements no text/transcript frame. There is nothing to reuse; the side channel must produce the transcript.

## 2. Where to tap without touching the voice path

| Tap point | Code | Audio format | Speaker identity |
|---|---|---|---|
| Opus packet per user | `live.js:136` `receiver.subscribe(user)` | Opus, 48 kHz stereo, 20 ms | Discord user id (`user`) |
| Decoded PCM | `live.js:139` `m.decoder.decode(packet)` | s16le 48 kHz stereo | Discord user id |
| **After downsample (recommended)** | `live.js:139` `downsample(...)` before `m.input.push` | s16le **24 kHz mono**, 20 ms / 960 B | Discord user id = key of `s.mics`; name from guild cache or join interaction |
| Per-user jitter queue | `live-audio.js:25-31` `PcmQueue` | same; drops oldest past 10 frames | none inside the queue |
| Mix point | `live.js:216` `mixFrames([...s.mics.values()])` | s16le 24 kHz mono, 960 B | lost (frames averaged) |
| Bridge stdin | `live.js:218` | s16le 24 kHz mono | none |
| Bridge stdout | `live.js:199` | s16le 24 kHz mono (Haru) | Haru, not the user |

Only opted-in microphones exist in `s.mics`: the owner is attached at start (`live.js:181`), everyone else must `/join` first (`live.js:108-113`). Display names are available at join (`live.js:154`) and in the channel member map (`live.js:155`) but are **not** stored in the session today.

## 3. Runtime options on Windows + RTX 5070 12 GB

Measured in this workspace: RTX 5070, 12 227 MiB, driver 621.47, compute 12.0; `.venv` already has torch 2.11.0+cu128 (CUDA available) and transformers 5.26.0 with `ParakeetForTDT`; speech.cpp 0.12.0 is already shipped and sees `Vulkan0` with 11.7 GB free.

| Option | Install weight | Model size | VRAM | 5 s utterance (estimate) | Streaming / partials | German | Verdict |
|---|---|---|---|---|---|---|---|
| **speech.cpp (already installed)** | none | parakeet v3 q8_0 0.67 GB (f16 1.26 GB) + silero VAD 1.2 MB | 0.7–1.5 GB GPU, or 0 on CPU | CPU ~0.1–0.3 s; GPU ~0.03–0.1 s | VAD-simulated streaming (`asr --vad ... --live` / stdin); JSON deltas | **yes, v3 (25 EU languages)** | **default** |
| sherpa-onnx + ONNX Runtime | pip wheel + ORT | int8 ONNX ~0.7 GB (encoder ~622 MB) | 0 on CPU; ~1 GB with CUDA EP | CPU RTF 0.028 published (2 threads, long file) → ~0.15 s; GPU lower | VAD-simulated streaming examples; no native partials | yes (v3-int8) | cross-check / fallback |
| transformers + torch | none (already in `.venv`) | safetensors 2.39 GB (fp32; bf16 ~1.2 GB) | ~1.5–2.5 GB | ~0.05–0.2 s | offline only, chunk by VAD | yes (v3) | accuracy / prototyping |
| NeMo toolkit | heavy (multi-GB toolkit) | .nemo 2.39 GB | ~2–3 GB | ~0.1–0.3 s | offline only | yes (v3) | not justified |

Notes:
- **Streaming vs chunked:** Parakeet TDT is an offline transducer. The supported real-time pattern is VAD-segmented chunking (sherpa-onnx's "simulated streaming" examples; speech.cpp `asr --vad`). Latency is dominated by VAD endpointing (default 500 ms silence) plus one short inference. For word-by-word partials, a true streaming model is needed; the shipped speech.cpp also lists `nemotron-3.5-asr-streaming-0.6b` (0.68 GB, German included).
- **German:** the premise "Parakeet TDT is English-only" holds only for v2. **v3** covers 25 European languages including German (sherpa docs, NVIDIA model card, and `speech models` all list `de`). If German quality disappoints, `qwen3-asr-0.6b` (0.84 GB, German) is available from the same runtime.
- **VRAM:** Haru-4B weights are 4.5–6.6 GB across quantizations (plus caches); Parakeet adds 0.7–1.3 GB, so it fits in 12 GB. Running ASR on the CPU (Ryzen 9 9900X3D here) costs no VRAM and keeps the voice model's headroom intact.

## 4. Integration plan

**M0 – Gate and consent.** Add `asrSidechannel: false` to `control-settings.json` (same pattern as the power settings, `setup/studio-host.mjs:23-29`), read at call start. Update `/join` and `/callstatus` copy when it is on: `live.js:78,110,117` currently promise "no recording or transcript is saved", which would become false.

**M1 – Tap and hub.** New `AsrHub`: bounded per-speaker ring buffers (30 s, drop-oldest, counters), no awaits and no throws. Tee the `downsample()` result at `live.js:139`; close the ring in `detachMic` (`live.js:147`). Store a name map from `participants` (`live.js:154-155`) and the join interaction.

**M2 – ASR sidecar.** One child per speaker: `speech.exe asr parakeet-tdt-0.6b-v3:q8_0 - --rate 24000 --vad silero-vad --format json --device cpu`, stdin fed from that speaker's ring. Parse the JSON events (`speech_started`, `speech_stopped`, `committed`, transcription `delta`/`completed`, per `speech asr --help`). Backpressure drops the oldest audio, never blocks `attachMic`. A crashed child only disables that speaker's ASR; it must never call `live.stop()`.

**M3 – Transcript to brain.** New `Store.notePerson(scope,{personId,name,text,lang,at})` (does not exist today): inside `tx`, `emit('PersonSpoke',{scope,person:{id,name},text,source:'discord:voice'})`; optionally `remember(...)` with `about:name` only when persistence is enabled (`store.js:106`). The existing dispatcher and SSE already forward outbox events (`setup/studio-host.mjs:146-147,211`; `setup/control-bridge.mjs:98-176`); the Brain page just needs a People tag/person node (`control/src/main.rs:388-409,817`).

**M4 – Proof.** Kill the sidecar mid-call and verify audio continues; two overlapping speakers stay attributed; 30-minute call stays bounded; no WAV/temp files are written; disabled setting spawns nothing; compare Parakeet v3 vs Qwen3-ASR on the same German samples.

Failure isolation: every hub call in `try/catch`, child timeouts, restart backoff, process cap, and no transcript text in logs (matching `speech-worker.js:1` and `bridge/live_audio.py:112`).

Privacy: only in-memory rings, no recordings; transcript text is ephemeral by default. Note that brain events are stored in SQLite and retained (5 000 events, `store.js:53-62`), so "not saved" is only true if text is excluded from the event or the retention is accepted and documented.

## 5. Recommendation and open questions

**Default path:** speech.cpp sidecar, Parakeet TDT 0.6B **v3** q8_0 + Silero VAD, one process per speaker, **CPU by default** (GPU as a setting), final transcripts (throttled partials optional), no persistence, gated off by default. It needs no new runtime, includes German, and leaves the voice path and its VRAM untouched. Use transformers in `.venv` only to cross-check accuracy.

Open questions for the user:
1. Are transcripts live-only, or should they become memories? If memories, auto-saved or confirmed?
2. German quality: is Parakeet v3 good enough, or should we evaluate Qwen3-ASR / Whisper large-v3-turbo first?
3. Do we want partial words while someone is still speaking (streaming model), or only the final sentence?
4. ASR on CPU (no VRAM, ~0.1–0.3 s) or GPU (faster, 0.7–1.3 GB)?
5. Who may enable it: operator only, or guild administrators? Is the existing per-person `/join` opt-in sufficient consent, and how must the notice read?
6. Should Haru's own output text (available from the dialogue callback, `speech.h:1409`) share the same timeline as the user transcripts?

## Parakeet noise checks

For [short listener responses](PIPELINES.md#short-listener-responses), Studio ties each confirmed onset to its recognizer item and microphone stream. A matching rejected final can release the exact paused queue without creating an empty transcript. A late rejected final from a different item cannot resume playback. Kiku keeps the existing 1.6-second deadline and discards an unconfirmed pause.

Studio checks the early interruption hint and the recognizer result separately. Each Parakeet stream keeps a bounded history of 20 ms features aligned with the audio sent to that worker. The early check uses only newly captured samples. Stable low-frequency tones, sustained noise bursts and stationary ringing can fail the acoustic check. Isolated short hesitation transcripts are filtered separately. A rejected final clears the partial caption without passing a turn to dialogue, moderation, tools or memory. An unavailable or expired time range is insufficient to reject a word on acoustic grounds. This heuristic does not identify a language. It can miss variable coughs or discard sustained vocal sounds.
