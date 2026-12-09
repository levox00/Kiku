# Architektur und Integrationsvertrag

```text
Discord (DAVE/Opus via host backend)
  → isolated speaker streams → VAD → segmented STT → finalized utterance
      ├─ live conversation queue → audience-scoped retrieval → dialogue LLM → streaming TTS
      └─ consented transcript store → pending sessions → scheduler → Brain LLM (JSON)
                                           → validator → atomic SQLite commit + checkpoint + event
                                           → graph snapshot / event replay → live UI
```

Voice-Pfad darf niemals auf eine Brain-Schreiboperation oder einen Modellbatch warten. Barge-in cancelt laufende Tokens, TTS-Segmentjobs und bereits gepufferte abspielbare Frames. Audio-Threads nur bounded queues, keine blocking HTTP-Calls. LLM-Antworten in Satz-/Phrasensegmenten streamen; keine vollständige Antwort abwarten. Discord-Protokoll/DAVE-Unterstützung anhand der tatsächlich vorhandenen Bibliothek und offiziellen Docs verifizieren.

## Datenvertrag
`scope` = expliziter autorisierter Zuhörerkreis/Memory-Namespace; private Scope nie in einen gemeinsamen Call übernehmen. `session` = Call-Sitzung, `speaker` = stabile Discord-ID mit Präfix. Display name ist nur UI. `external_id` = stabiler STT-Segment-ID; wiederholte Einlieferung identisch oder Fehler. `id` = SQLite monotoner Cursor. `Batch` enthält autorisierte Personen, maximal 24 neue Segmente, kurze alte Kontextfenster und 12 aktuelle Memory-Hints. `epoch` schützt vor Änderungen von Freigaben während Inferenz; `last_id` schützt vor Doppelverarbeitung. Der aktuelle Starter nimmt `review` für neue Kandidaten. `approve` nur nach expliziter menschlicher Prüfung, nicht als LLM-Tool bereitstellen. `retrieve` gibt nur freigegebene Memory-Fakten des betreffenden Scopes zurück. Scope-/Audience-Argumente müssen aus authentifiziertem Host-Kontext stammen, nicht aus Modell-JSON oder untrusted UI. Die CLI ist nur eine lokale Admin-Testoberfläche, kein Security Boundary.

Events `person_changed`, `memory_proposed`, `memory_evidence_added`, `memory_approved`, `batch_committed`, `scope_reset` werden in derselben Transaktion geschrieben. Event-Snapshot plus `events_after` ist ein Pull-/Replay-Vertrag, keine vorhandene Push-Subscription. Host soll nach Commit pushen und regelmäßig revision vergleichen. `scope_reset` zwingt zu Neusnapshot und Cache-Invalidation. UI zeigt `review` niemals als bestätigt. Der Graph enthält nur Personen und Memory-Nodes mit belegten Zuordnungen; Self-, Projekt- und Topic-Entitäten werden nach Integration als explizite Projektion ergänzt. Scope muss bei jeder Ausgabe erneut geprüft werden. `revoke` löscht Datensätze logisch aus diesem Scope; sichere physische Datenvernichtung, WAL/Backup/Retention bleiben Folgearbeit.

## Scheduler
Ein Worker pro DB-Actor/Runtime; `Policy::decide` erhält Backlog, echtes Alter, Voice-Status, VRAM. Standard CPU, 300 s, 2.000 Tokens, Leerlauf bevorzugt, maximal 600 s Aufschub. `Gpu` darf nur bei genügend Reserve und inaktiver Voice-Pipeline ausgeführt werden. `Auto` entscheidet CPU/GPU; Modellserver müssen tatsächlich passend gestartet werden. `process_once` verarbeitet eine Batch; Host ruft solange erneut auf, wie Budget und Backlog es erlauben. Keine Inferenz bei leerem Batch. Bei API-Fehler, ungültigem JSON oder unzulässigem Vorschlag Commit ablehnen, Backoff/Review. Truncated Output erkennt finish_reason; Overflow halbiert Anzahl neuer Segmente. Sehr lange einzelne Äußerung muss der Host sinnvoll segmentieren.

## Modellbudget
4B Q8 ~4.48 GB Dateigröße; 2B Q8 ~2.01 GB. Default Brain und Audio CPU, VRAM primär für Dialog. Laufzeit-, KV- und Geräteverbrauch messen; 12 GiB GPU kein Garant für Latenz. Die Piper-Stimmen sind austauschbare Referenzstimmen; keine Clone-Stimme. Sprachqualität und CPU-Durchsatz lokal benchmarken.
