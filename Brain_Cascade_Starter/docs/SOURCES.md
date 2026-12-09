# Quellen und Referenzen für lokale Verifikation
- Dialog: https://huggingface.co/saidutta69/Qwen3.5-4B-heretic (Q8 GGUF ca. 4,48 GB, community fine-tuning; Qualität nicht getestet).
- Brain: https://huggingface.co/unsloth/Qwen3.5-2B-GGUF (Q8 GGUF ca. 2,01 GB).
- STT: https://github.com/k2-fsa/sherpa-onnx/blob/master/scripts/nemo/parakeet-tdt-0.6b-v3/README.md (offline transducer, 16kHz mono, 25 Sprachen).
- VAD: https://github.com/k2-fsa/sherpa-onnx/wasm/vad/assets/README.md
- TTS voice files: https://huggingface.co/rhasspy/piper-voices/tree/main/de/de_DE/thorsten/medium und https://huggingface.co/rhasspy/piper-voices/tree/main/en/en_US/lessac/medium
- E5: https://huggingface.co/intfloat/multilingual-e5-small/tree/main
- Runtime/API: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md
- SQLite FTS5: https://sqlite.org/fts5.html
- Discord Voice: https://discord.com/developers/docs/topics/voice-connections
Die Modellquellen wurden recherchiert; Downloads und tatsächliche Laufzeitkompatibilität hier nicht überprüft. Upstream-Lizenzen und Revisionen vor Release prüfen. Das Paket bündelt keine fremden Modellgewichte.
