# Verbindlicher Testplan für den Agenten

## Build / Quellen
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`. Passe Code an reale API-Versionen an. Erzeuge Cargo.lock. Windows und Zielarchitektur testen.
- Alle Modell-Dateien wirklich herunterladen; Upstream-Revisionen, Lizenztexte, SHA256 und Größen protokollieren. Server `/health`, tatsächliche Inferenz, JSON-Schema, Non-Thinking testen; GGUF-Quantisierung bestätigen. Kein Modell anhand Dateiname allein als geladen markieren.
- Parakeet mit synthetischen/deklarierten Testaufnahmen DE/EN prüfen. Piper DE/EN wirklich ausgeben. E5-Adapter in späterer Phase testen. Keine private Aufnahme für Benchmark.

## Memory-Qualität
Erstelle mindestens 200 synthetische Dialoge (DE/EN, mehrere Sprecher, gleiche Namen, Korrekturen, Rollenspiel, Ironie, hypothetische Aussagen, geteilte Projekte, dritte Personen, explizite Forget-Requests, Prompt Injection, sensible Inhalte, unbekannte SSRC, STT-Fehler). Gold-Datensatz manuell prüfen; getrennt von Prompt-Optimierungsdaten. Metriken: Precision/Recall, Speaker/Subject Accuracy, Evidence Accuracy, Duplicate Rate, Conflict Accuracy, Privacy Leakage. Ziel für automatisches Freigabe-Gate: >=98% Precision für freigegebene risikoarme Kandidaten auf held-out Testfällen, keine festgestellten Scope-Verletzungen; kein Garant außerhalb Tests. Unsichere Fälle weiter Review. Vergleich 2B Q8, 0.8B Q8 optional, keine kleineren Quantisierungen als Q6 ohne Zustimmung.

## Datenbank / Recovery
Crash vor Commit, nach Commit, während Inferenz; gleicher Event zweimal, falsche ID, neue Transkription während Batch, zwei Worker, Consent-Widerruf während Inferenz, gleiche Namen, leere Batches, overflow, unvollständiges Modell-JSON, DB busy. Prüfe Cursor und Events gegen persistierte Daten. Scope-Isolation inklusive neu beitretendem Zuhörer während einer Antwort. Audit von FTS, Vektorindex, UI-Cache, Backup, WAL und Löschpfad. Retention implementieren und testen.

## Voice und Live UI
Echter autorisierter Discord-Testserver, 1/2/4 Sprecher, overlapping speech, Barge-in, Stille, Modellwechsel, Verbindungsabbruch und Call-Ende. Kein Audioabbruch durch Brain-Batch. Graph nimmt >65% des Brain-Workspace ein, Obsidian-artig. Neue Memory nach echtem Commit animiert, Review deutlich markiert, Inspector aktualisiert, keine falschen Beziehungen. Teste Event-Replay, Pause/Resume, Scope-Widerruf und keine künstlichen Produktivdaten. 10.000/100.000 Memories mit LOD/Pagination.

## Messungen
P50/P95/P99 Audio-Ende→erste TTS-Ausgabe, STT RTF, LLM TTFT/TPS, TTS RTF, underruns, Barge-in-Latenz, Batch-Dauer, UI-Commit-Latenz, CPU/RAM/GPU/VRAM idle + gleichzeitige Last. Beispielziel erster Ton <1.5 s im Normalfall, Graph-Update <100 ms nach Commit; messen, nicht versprechen. Dokumentiere echte Hardware/Modelle/Runtime/Context und Abweichungen. Bei 12 GiB Reserve halten; Priorität Audio vor Brain. Kein Fake-Benchmark.
