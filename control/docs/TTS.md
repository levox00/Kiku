# Cascade voice

## VoxCPM2

In **Voices**, select VoxCPM2. Choose **Voice Design** and save a description
or use the built-in design. To clone a voice, select **Reference audio** and
add a 1–30 second recording you have permission to use. VoxCPM2 needs no
transcript. Selecting a saved preset or reference activates it. Opening the
other editor alone keeps the active voice unchanged.

Both modes share a CUDA BF16 worker. It requires at least 6,656 MiB free
at startup and streams 48 kHz audio through the 24 kHz Cascade output.
Allow headroom for other models and applications. If necessary, move
Nemotron and the conversation model to CPU before starting the call.
[Install the worker and weights](MODELS.md#kiku-nerve-and-upgrades)

## Reference recordings

Select a compatible model in **Voices**, enter an optional preset name and
choose **Add reference audio**. Use a single speaker with permission. The file
must have a single audio track without video. Kiku detects the contents with
FFprobe. The file picker accepts any extension, including no extension at all.
Supported examples include WAV, MP3, FLAC, AAC, ALAC, M4A, Ogg, Opus, AIFF,
WMA, CAF, AU, WavPack, MKA, MP2, AC-3 and audio-only MP4 or WebM. Decoding
depends on the installed FFmpeg build. Playlists, URLs, protected streams and
raw samples without format information cannot be imported.

| Model | Mono PCM input | Length | Transcript |
|---|---|---|---|
| VoxCPM2 | 16 kHz | 1–30 seconds | Optional |
| MOSS TTS Nano | 48 kHz | 1–30 seconds | Optional |
| Qwen3-TTS Base, ZipVoice | 24 kHz | 1–30 seconds | Enter the exact words before importing |
| Chatterbox Turbo | 24 kHz | Over 5 seconds, up to 30 seconds | Optional |

Choose the model before importing. Kiku accepts local recordings up to 20 MB.
FFmpeg converts a local copy to 16-bit PCM WAV for the selected reference
encoder. Playback can use a different sample rate. Kiku checks the decoded
length, keeps the source file unchanged and never sends it to a speech API.
Conversions and transcripts are saved under
`data/companion-studio/tts-references` and `tts-voices.json`.
Choose a saved recording to switch voices for the next sentence.

Discord's separate **Upload voice** dialog accepts the same file types for
speech-to-speech profiles. It requires permission and a 3–180 second clip.
Kiku converts this recording to 24 kHz mono before checking its quality.

In an isolated CPU check, ZipVoice and MOSS both generated speech from the
same synthetic stereo MP3 imported into their separate reference libraries.
A simulated Discord attachment also passed through the installed Haru
preprocessor, producing a 24 kHz mono reference without a live upload.

[Isolated import tests](../../test/reference-audio.test.js) use real FFmpeg
and FFprobe with synthetic recordings. The Discord test simulates the upload
and profile preparation. These checks cover file handling only. They do not
measure voice quality or run a live call.

## Other voices

In **Voices → Cascade Voice**, select Amy or Lessac for English female Piper speech. Piper voices cannot use reference audio.

The selection applies to the cascade, not Haru's separate speech-to-speech architecture. Set the response language in Settings and select a voice that supports it. The first generation after starting ZipVoice loads its CPU model; subsequent requests reuse the worker. Inference is sentence-at-a-time and interruption stops its worker.

Installed locally: Amy Piper medium (22.05 kHz); existing Lessac medium; ZipVoice Distill INT8 with Vocos and the US English lexicon; and MOSS TTS Nano ONNX. The reference models run in the separate `.venv-tts` environment on CPU. The MOSS worker uses the upstream ONNX runtime with a soundfile/scipy audio loader instead of importing PyTorch. Sources: https://huggingface.co/rhasspy/piper-voices, https://github.com/k2-fsa/ZipVoice, and https://github.com/OpenMOSS/MOSS-TTS-Nano. The speaker and language of a user's own recording cannot be verified automatically.

## Experimental German opening clauses

For local Cascade with German selected and the Piper Thorsten worker, set
`KIKU_VOICE_SENTENCE=clause` in the local `.env` and restart Kiku. A reply
can start playing at the first qualifying clause boundary while the dialogue
model finishes the sentence. Kiku can also split before an unpunctuated
**und** or **aber** when each part has a recognizable subject and finite verb.
Kiku keeps German calendar dates, clock times and decimal numbers intact
when looking for a sentence or clause boundary. Kiku shortens Piper’s
padding at the join. Piper generates each part separately, which can
change the intonation.
Use `KIKU_VOICE_SENTENCE=sentence` for standard sentence playback.

[Replay measurements](../../docs/BENCHMARKS.md#starting-piper-at-an-opening-clause)

After updating source, finish the call, close Studio and stop any separate `START.cmd` session. Rebuild Studio and open `KIKU-CONTROL.cmd` to start the bundled bot. Cascade models are downloaded in **Models**. In Duplex mode the launcher can download missing weights for the selected speech model.
