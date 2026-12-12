# Cascade voice

## VoxCPM2

In **Voices**, select VoxCPM2. Choose **Voice Design** and save a description
or use the built-in design. To clone a voice, select **Reference WAV** and
add a 1–30 second recording you have permission to use. VoxCPM2 needs no
transcript. Selecting a saved preset or reference activates it. Opening the
other editor alone keeps the active voice unchanged.

Both modes share a CUDA BF16 worker. It requires at least 6,656 MiB free
at startup and streams 48 kHz audio through the 24 kHz Cascade output.
Allow headroom for other models and applications. If necessary, move
Nemotron and the conversation model to CPU before starting the call.
[Install the worker and weights](MODELS.md#kiku-nerve-and-upgrades)

## Other voices

In Voices → Cascade Voice, select Amy or Lessac for English female Piper speech. ZipVoice and MOSS TTS Nano use a selected reference recording instead. Choose a 1–30 second WAV, then select either model. For ZipVoice enter the recording's exact English transcript before adding the WAV; MOSS does not require it. Add further recordings in the same way; select a saved recording to switch for the next sentence. Only use recordings with the speaker's permission. References and transcripts are stored locally under `data/companion-studio/tts-references` and `tts-voices.json`. Piper voices cannot use reference audio.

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
