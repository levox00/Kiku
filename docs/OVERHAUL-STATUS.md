# Voice-companion overhaul status

This document records the current implementation and its verification. It is not a release acceptance report.

## Implemented and checked

- The Brain overview labels visible people and the AI's own point; root names are hidden when drilling into a person or the AI. Control's unit tests and build pass. A fresh visual review of this change is still needed.
- Short speech inputs are flushed after a pause. Isolated synthetic CPU tests completed with real speech.cpp (Nemotron and Parakeet v3) and the separate Redux adapter. Speech.cpp segment offsets map to estimated local packet-arrival times; Redux currently supplies finalization time only. This is not a Discord latency measurement or word-level timing.
- Segment IDs change when a speaker reconnects. Python TTS workers drain interrupted requests and reuse their processes; this was verified with the real ZipVoice CPU worker and a synthetic reference. Piper has a persistent worker and CLI fallback; two synthetic German sentences were produced by the same real worker. The bounded playback buffer was checked for ordering and interruption and with real Piper in an isolated synthetic test.
- One failed dialogue or TTS turn does not permanently stop the call. Repeated failures pause the cascade briefly, and changing the failed voice permits a retry. The configured response language reaches Qwen TTS; the local German Piper voice is selectable. Multilingual Qwen generation itself has not yet been rerun with real weights for these changes.
- Sensitive control-bridge reads require the local token. The Brain snapshot, polling and SSE stream use the same scoped Rust service cursor; the UI discards cached scoped content on disconnect or scope reset. An isolated real-service test with a synthetic database verified authenticated snapshot, polling and stream behavior.
- Call start/end state is sent to the Brain service without blocking audio. The service contract was tested with a synthetic database and scheduler disabled; scheduler execution on call end is still unverified.

## Still open

- Discord Memory Studio and the Rust Cascade Brain still store and delete memories separately. Existing Discord memory actions explain this boundary. Legacy data has not been automatically migrated, and a deletion in one store does not delete the other.
- Capture intervals and timing quality are not yet stored separately in the Brain database; existing `at_ms` values may represent different timing semantics. Per-word times, reliable Redux capture offsets, and the planned name/alias evidence workflow remain unfinished.
- The complete real-model end-to-end cascade and authorized live Discord tests, including multilingual Qwen, model interruptions, scheduler extraction, memory retrieval and UI update, have not been completed.
- No schema migration was performed as part of this update. Any future migration must checkpoint the live database, create and verify a backup, and preserve rollback and consent boundaries.

The legacy `/api/brain/graph` route remains available for explicitly requested legacy data, but the live Brain view does not silently mix its events with the Rust service.
