# Cascade speed test

When a [hosted reply model](../../docs/STUDIO.md#api-models) is active, the conversation stage uses that route and sends the test transcript to the provider. Switch to **Models → By task → Conversation → Use local replies** before testing a downloaded text model.

See the [voice benchmark report](../../docs/BENCHMARKS.md) for replay results and measured optimizations.

Open **Test Center → Voice speed test** or choose **Voice speed test** in the Overview pipeline. The adjacent **Loaded models** view shows running workers and individual unload controls. **Models** opens the library. You can move between the two views with the shortcuts or use **Alt + Left** to return.

**Kiku Echo Studio · Drama 3** is opt-in. If the selected local runtime goes missing, choose another voice to continue. Test Center does not substitute the Fish Audio API. The first audio measurement includes generation of the entire short clip. For a voice-only check, use **Models → Speed test** after selecting the voice. [Requirements](../../docs/STUDIO.md#local-drama-3)

Use the **Speech recognition**, **Conversation** and **Voice** dropdowns to choose compatible installed models. A check mark shows the selection for the test. A menu is disabled when it has no eligible models or a test is running.

Select **Choose test audio** and pick one local recording up to 120 seconds.
The same [audio formats](TTS.md#reference-recordings) work for tests and
voice references. Tests have their own duration limit. The file can have
any extension. A compatible 16 kHz mono 16-bit PCM WAV is used directly.
Kiku converts other recordings to that format before starting the timer
and removes the temporary file when the test succeeds or fails.

The local test studio runs the chosen speech recognizer against the recording,
passes its actual transcript to the selected conversation model, and sends that
model's actual response to the selected voice. It consumes the generated PCM to
measure first output and total generation; it does not play or save the audio.

For an offline test, select a local voice. To include [online speech](../../docs/STUDIO.md#speech-apis),
activate an API in **Voices** first. The **Voice** dropdown then includes that
provider. The generated reply goes to the provider when the test reaches the
voice stage. Charges may apply. The recording stays local.

This **sequential test** includes network time for online speech. It excludes
microphone capture, Discord transport, Brain retrieval, personality context and
the sentence-streaming overlap of a live conversation. It cannot determine
recognition or answer quality. Use the same short recording when comparing
models. Recognition uses the selected backend, including native Nemotron,
speech.cpp or Parakeet Redux. The local
dialog model and TTS voice become the active choices for subsequent calls.

The timer starts just before ASR on the completed recording. `firstAudioSec`
measures until the first generated TTS PCM chunk; `totalSec` measures until
all output has been generated. The input duration is reported separately.
Loading the dialog model and selecting the voice happen before the timer. ASR
process startup and any voice worker/Piper startup are included, so results
can differ between cold and warm runs. No single result guarantees call latency.
Tests are blocked during a call, preview or competing model operation, and
calls, unloads and model jobs are blocked until the test finishes.

`GET /api/test-studio` returns status, phase, the configured/default audio path
and whether the path exists. `POST /api/test-studio` requires the local bearer
token and `{ "asrId", "dialogId", "ttsId", "wavPath" }`. The optional
`wavPath` field keeps its original name for compatibility. An empty path
uses the configured default. A one-off selection leaves the saved benchmark
configuration unchanged. ASR benchmarks in **Models** also accept these
formats through `asr-benchmark.json`.

A local CPU check used 6.33 seconds of synthetic Piper speech encoded
as a stereo MP3 at 44.1 kHz. Native Nemotron, Nemotron via speech.cpp and Parakeet Redux
transcribed the same words after conversion. No Discord call was involved.

Phases are `preparing`, `listening`, `thinking`, `speaking`, `done` and
`error`. The result contains `inputAudioSec`, `asrSec`, `dialogSec`,
`ttsFirstSec`, `ttsCompleteSec`, `firstAudioSec`, `totalSec`, `outputAudioSec`
and `mode`, either `offline-sequential` or `api-sequential`. Neither transcript nor generated speech is
persisted by this test. ASR, text response and TTS each have timeouts, and a
failed run releases the operation lock.

One local isolated check used Nemotron 3.5 ASR on CPU, Qwen3.5 4B Q6_K via
llama.cpp and Piper Amy. A 5.17-second WAV took 0.895 seconds for ASR, 0.553
seconds for the text response and 0.736 seconds to the first TTS PCM, or 2.184
seconds end-to-first-audio; all audio was generated in 2.353 seconds. This is
one machine/run, includes the ASR and Piper process startup, and excludes
dialog-model loading and all Discord latency; it is not a performance promise.

### Separating dialogue and synthesis timing

The authenticated local `/api/live-timing` response reports
`brainLookupMs` when the turn attempted a memory lookup. This is the time
spent waiting for the retrieval path, including embeddings when used.
The value is included in the transcript-to-first-token interval.

The private local live-timing response exposes `transcriptToTtsStartMs`,
the elapsed time from the finalized transcript until the first text segment
is passed to the synthesizer. Subtract `transcriptToFirstTokenMs` to
measure the time from the first dialog token to the start of synthesis.
Subtract `transcriptToTtsStartMs` from `transcriptToFirstTtsMs` to
measure the synthesizer's first-audio delay. Unreached stages report null.
Compare the intervals per turn before summarizing a series. The timings
contain no transcript or generated text.

### Reusable dialog context for local Qwen

When only the caller is present and the dialog model is local Qwen3.5 4B Q4 or Q6, Kiku
warms the stable system prompt before listening. The warmup request generates
one token and uses no retrieved facts. Each real question fetches the facts the
current audience can access and includes them only in that request. The
conversation history retains the spoken question and reply.
Leaving during setup aborts the warmup.

Piper can load the selected local voice in parallel with the dialog model.
The warmup uses a fixed synthetic word and discards its audio. Piper's first
sentence trims leading silence while keeping a short lead-in.

The output queue completes a reply with a zero-padded final 20 ms frame
when needed. This lets short replies and partial endings play in full.
A cancelled turn discards queued audio through the existing interruption path.

### CPU embeddings and the first reply

Kiku can use the installed Multilingual E5 Small weights through ONNX Runtime
on the CPU. The worker keeps up to 512 passage vectors in process memory.
Each lookup fetches the passages allowed for the current audience. When the
worker is still starting or semantic lookup fails, Kiku uses the Brain's
audience-scoped keyword search.

The ONNX export uses the local model files and checks tokenizer and vector
parity before it publishes the graph and its local manifest. The graph takes
about 470 MB on disk. Use a Python environment that already has Torch and
Transformers for the one-time export. Install ONNX and ONNX Runtime there if
needed, then run from the project root:

```powershell
$model = 'Brain_Cascade_Starter/models/embedding/e5-small'
$exportPython = '.\.venv-qwen-tts\Scripts\python.exe'
& $exportPython -m pip install onnx onnxruntime
& $exportPython setup/export-e5-onnx.py $model "$model/kiku-e5.onnx"
```

For inference in a separate CPU environment, create `.venv-embedding` in the
project root and install `onnxruntime`, `numpy` and `tokenizers` there. Kiku
uses that environment when present, or the existing `.venv-qwen-tts`
otherwise. With the default environment, missing or stale exports fall back
to Transformers if it is installed. Download or select the E5 model through
**Models** as usual. [Measured ONNX and Transformers comparison](../../docs/BENCHMARKS.md#cpu-embedding-startup)
