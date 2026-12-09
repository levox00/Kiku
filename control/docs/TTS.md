# Cascade voice

In Settings → Cascade Voice, select Amy or Lessac for English female Piper speech. ZipVoice and MOSS TTS Nano use a selected reference recording instead. Choose a 1–30 second WAV, then select either model. For ZipVoice enter the recording's exact English transcript before adding the WAV; MOSS does not require it. Add further recordings in the same way; select a saved recording to switch for the next sentence. Only use recordings with the speaker's permission. References and transcripts are stored locally under `data/companion-studio/tts-references` and `tts-voices.json`. Piper voices cannot use reference audio.

The selection applies to the cascade, not Haru's separate speech-to-speech architecture. The cascade is instructed to answer in English. The first generation after starting ZipVoice loads its CPU model; subsequent requests reuse the worker. Inference is sentence-at-a-time and interruption stops its worker.

Installed locally: Amy Piper medium (22.05 kHz); existing Lessac medium; ZipVoice Distill INT8 with Vocos and the US English lexicon; and MOSS TTS Nano ONNX. The reference models run in the separate `.venv-tts` environment on CPU. The MOSS worker uses the upstream ONNX runtime with a soundfile/scipy audio loader instead of importing PyTorch. Sources: https://huggingface.co/rhasspy/piper-voices, https://github.com/k2-fsa/ZipVoice, and https://github.com/OpenMOSS/MOSS-TTS-Nano. The speaker and language of a user's own recording cannot be verified automatically.

After updating source, restart the bot via `START.cmd` once the current call can be interrupted, then start `HARU-CONTROL.cmd`. The previous running bot keeps its original code until restarted. No model is downloaded during ordinary startup.
