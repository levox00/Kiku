# Brain Cascade Starter 0.1.0

Erster eigenständiger Rust-Brain-Kern für die bestehende Discord-Voice-App. Standard ist eine modulare STT → LLM → TTS Cascade, **kein** monolithisches Speech-to-Speech-Modell und kein Haru-Gesprächsmodell. Die Charakteridentität bleibt in der vorhandenen App. Dieses Paket ist ein Integrations-Starter, kein vollständiger Discord-Bot und keine fertige UI.

## Lokal starten (Windows)

1. Entpacke das ZIP in einen eigenen Unterordner im Projekt, z. B. `brain-cascade/`. Alte Datenbank und Einstellungen sichern. Nichts überschreiben.
2. Gib deinem Coding-Agenten `AGENTS.md` und `GOAL.md` als Auftrag. Er soll die App inspizieren, dieses Rust-Modul kompilieren, in die bestehende Voice-/UI-Architektur integrieren und alle Abnahmetests ausführen.
3. `Setup-Models.cmd --dry-run` zeigt alle Downloads. `Setup-Models.cmd` lädt alle konfigurierten Dateien in `models/` (mehrere GB; ca. 8 GB plus Archiv/Extraktion/Runtime, tatsächliche Größe prüfen). Python 3.9+ erforderlich. `Setup-Models.cmd --verify-only` prüft bereits heruntergeladene Dateien. Bei beschädigter Datei diese und deren Receipt beiseite verschieben und erneut laden. Kein automatischer Download beim Öffnen der App ohne vorherige Zustimmung; der Agent soll Setup nach einmaliger Freigabe ausführen und die Modelle danach aus dem lokalen Ordner laden. Die Gewichte sind nicht im ZIP.
4. Installiere Rust und eine kompatible aktuelle `llama-server.exe` (CUDA-Build für Dialog, CPU-Brain). Der Agent soll vorhandene Runtime bevorzugen. `cargo test` und `cargo build --release` im Paketordner. `Start-Models.ps1 -LlamaServer 'C:\Pfad\llama-server.exe'` startet beide lokalen LLM-Endpunkte; PowerShell muss in der Umgebung Skriptausführung erlauben. Audio-Runtimes bleiben Aufgabe der Host-App.
5. Teste nur mit einer neuen synthetischen Datenbank:

```powershell
cargo run -- test-brain.db init
cargo run -- test-brain.db grant test-room discord:test-a 'Test A'
cargo run -- test-brain.db ingest fixtures/utterance.json
cargo run -- test-brain.db pending
cargo run -- test-brain.db process test-room call-1
cargo run -- test-brain.db snapshot test-room discord:test-a
# Prüfe die tatsächlich erzeugte Memory-ID im Snapshot, dann gegebenenfalls:
cargo run -- test-brain.db approve test-room 1
cargo run -- test-brain.db search test-room discord:test-a Rust
```

## Dauerbetrieb (Brain-Service)

```powershell
cargo run -- data/brain.sqlite serve --port 8766
# optional: --token <bearer-token>  --tick-ms 5000  --no-scheduler
```

Der Service bindet ausschließlich an 127.0.0.1, besitzt den einzigen DB-Writer-Thread, einen Read-only-WAL-Pool, den Scheduler-Worker (5-s-Tick, Backoff/Quarantäne) und den Retention-Worker (Transkript-/Backup-Bereinigung, WAL-Truncate, `secure_delete`). HTTP-Vertrag: `docs/API.md`.

Das CLI ist ein lokales Entwicklungswerkzeug, kein sicherer Remote-API-Server. `grant` und `approve` sind administrative Operationen. Die UI/Discord-Integration muss diese absichern. Das Brain-Modell erhält nur autorisierte Daten und liefert Vorschläge mit exakten Quellenzitaten. In diesem ersten Stand sind alle Vorschläge `review` und werden nach Commit live als unbestätigt angezeigt. Nur freigegebene `active` Erinnerungen gehen in das Gesprächs-Retrieval. Automatische risikoarme Freigabe ist ein explizites Ziel des Agenten nach Qualitätsprüfung, nicht bereits vorhanden.

## Inhalt

- `src/lib.rs`: SQLite-Store, Zustimmung, Ingest, Batch-Snapshot, exakt belegte Vorschläge, atomarer Commit, Duplikatschutz, Review, FTS5-Retrieval, Graph-Snapshot, Event-Replay, Widerruf, lokale llama.cpp-API.
- `src/scheduler.rs`: reine Policy für Intervall, neue Token, Leerlauf, CPU/GPU/Auto und VRAM-Reserve plus Backoff-/Quarantäne-Zustand pro Session; der Service in `src/service.rs` bindet Timer, Gerätewahl und Messung an.
- `src/actor.rs`: serialisierter DB-Actor (ein Writer-Thread, typisierte Commands, Reply-Channels, Read-only-Reader-Pool).
- `src/service.rs`: HTTP-JSON-Service, Runtime-Status, Scheduler-Worker, Retention-Worker.
- `src/retention.rs`: Aufbewahrungsfristen, Backup-Bereinigung, sichere Löschung mit WAL-Checkpoint.
- `src/http.rs`: minimaler HTTP/1.1-Parser/-Writer für die Loopback-API.
- `docs/API.md`: verbindlicher HTTP-Vertrag des Brain-Service.
- `sql/schema.sql`: einheitliche Datenbasis, FTS5 und Ereignisse.
- `config/default.json`: Zielkonfiguration; die PowerShell-LLM-Startdatei liest Modellpfade und wesentliche Runtime-Einstellungen daraus. Der Rust-CLI ist ein Testwerkzeug mit festem Brain-Port 8082; vollständige Konfigurationsbindung im Host offen.
- `config/models.json`: echte Upstream-Downloadpfade, lokale SHA256-Receipts, für einzelne Dateien erwartete Upstream-Hashes. Keine Behauptung, alle Artefakte seien kryptografisch gepinnt; Agent soll Revisionen, Lizenzen und Hashes für Release fixieren.
- `prompts/`: kurzer Extraktionsprompt und JSON-Vertrag.
- `tests/`: Rust-Integrationstests (hier nicht ausgeführt), 10 ausgeführte Python-Tests für reale SQLite-Struktur und Download-Hilfsfunktionen.
- `docs/`: Architektur, Abnahmeplan, Quellen, Testprotokoll.

## Grenzen

Die Original-App ist nicht im aktuellen Dateibestand; kein Merge mit deren Quellcode wurde durchgeführt. Rust/Cargo sowie Modell-Downloads und Windows/CUDA-Ausführung waren hier nicht verfügbar. Kein echter LLM-, STT-, TTS- oder Discord-Test. Kein Embedding-Retrieval, kein vollautomatischer Konsolidierer, keine Live-UI; der Scheduler-Worker läuft im Rust-Service, die Discord-/Audio-Host-Integration ist noch offen. Die E5-Gewichte werden vorbereitet, der Backend-Adapter und Hybrid-Retrieval folgen. Die Graph-Projektion ist paginiert (stabile IDs, Cursor, LOD); das frühere 5.000-Memories-Limit entfällt. Das Token-Budget schätzt vorerst 3 Zeichen/Token, bis der echte Qwen-Tokenizer angebunden ist. Exakte Zitate allein beweisen nicht die semantische Richtigkeit einer Modellbehauptung. Der Agent muss das Review-Gate beibehalten, bis die Qualitätsanforderungen erfüllt sind.
