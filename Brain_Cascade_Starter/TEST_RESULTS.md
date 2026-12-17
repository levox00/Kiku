# Modellzuordnung · 16. Dezember 2026

`node setup/check-task-routing.mjs <Installationsverzeichnis>` verwendet eine temporäre Datenbank, die gebaute Rust-Anwendung und vorinstallierte lokale Gewichte. Mit Qwen3.5 4B Q6 als Conversation entstand nach erneutem Laden der Einstellung ein Vorschlag zur Prüfung. Nach dem Ausschalten erzeugte der separate Qwen3.5 2B Q6 einen zweiten Vorschlag. Der Cursor stieg von 1 auf 2. Zwei synthetische Sätze, kein Qualitätsbenchmark. Anbieter und Lab-Worker wurden in den zusätzlichen Node-Tests simuliert. Kein Discord-Anruf.

# Gruppengespräche in zehn Sitzungen

Am 15. Dezember 2026 lief `cargo test --locked --offline --test call_replay` mit einer temporären SQLite-Datenbank erfolgreich durch.

- Zwei gleichnamige Personen behalten beim erneuten Öffnen der Datenbank ihre eigenen Instrumente. Ihre gemeinsame Beziehung hat eine eigene Kante.
- Jede der zehn Sitzungen liefert drei gültige Angaben und einen hypothetischen Vorschlag. Die Wiederholungen ergänzen die Belege, ohne zusätzliche Gedächtniseinträge zu erzeugen.
- Nur die drei fest vorgegebenen Testeinträge werden im Test bestätigt. Ein weiterer, nicht freigegebener Zuhörer sperrt den Abruf.
- Nach dem Widerruf bleiben die eigenen Angaben der ersten Person erhalten. Die Angaben der zweiten Person und ihre gemeinsame Beziehung sind nicht mehr abrufbar.

Die Extraktionsvorschläge sind fest vorgegeben. Geprüft werden Speicherung, Abruf und die Daten für den Graphen. Der Test misst weder die Qualität eines Extraktionsmodells noch die Darstellung in der laufenden Studio-Oberfläche.

## Lokales Modell und doppelte Einträge

Mit Qwen3.5-2B-Q8_0 auf der CPU wurden zwei synthetische Sitzungen in einer frischen SQLite-Datei verarbeitet. Drei Personen heißen Alex. Die fünf überprüfbaren Angaben sind Klavier und Bern bei A, Geige bei B sowie Bonn und Luna bei C.

- Vor der Anpassung brach ein Lauf mit `invalid candidate text` ab. Die Meldung lässt offen, welches Feld betroffen war. Die Grammatik begrenzt jetzt das Prädikat auf zulässige Zeichen und die Länge des Werts. Die Prüfung in Byte und alle Herkunftsprüfungen bleiben beim Speichern bestehen.
- In einem Zwischenstand wurden alle fünf Angaben vorgeschlagen, Klavier jedoch zugleich als Fakt und Interesse. Der Test `classification_drift_only_reuses_the_same_speakers_full_statement` stellt diesen Wechsel reproduzierbar nach. Ein abweichender Sprecher, ein anderer Satz oder ein Ziel bleiben getrennt.
- Im letzten Durchlauf schlug das Modell vier Angaben zur Prüfung vor. Bern fehlte. Im zweiten Gespräch kamen vier weitere Belege und keine doppelten Einträge hinzu. Alle vier Angaben waren der richtigen Person zugeordnet. Die beiden Verarbeitungsvorgänge dauerten rund 33 und 22 Sekunden. Diese Zeiten betreffen die lokale Hintergrundverarbeitung.
- Die Modellausgabe schwankte zwischen Läufen. Die Tests garantieren weder vollständige Erfassung noch eine zuverlässige Einordnung jeder Angabe. Die Vorschläge wurden nicht freigegeben.

Der optionale Test mit drei gleichnamigen Personen setzt einen eigenen lokalen Brain-Server auf Port 8082 voraus. Der Aufruf steht im [Leitfaden](../docs/CALL-REPLAY.md#check-local-memory-extraction).

## 2026-12-17 · Wortschatz und Insider in Studio 0.61.0

- Windows x64, isoliert. Formatprüfung und Clippy mit Warnungen als Fehler bestanden. 35 Rust-Tests bestanden. Zwei optionale Modelltests wurden übersprungen.
- 18 synthetische deutsche und englische Erklärungen aus den positiven Fällen in `test/brain-expressions.test.js` durchliefen die JavaScript-Ergänzung nach einer gültigen leeren Antwort und die Rust-Transaktion im Arbeitsspeicher. Ergebnis waren 17 Vorschläge und 18 Belege. Zwei Formulierungen für „Schere = mein Fehler“ wurden zusammengeführt.
- Separate Tests prüfen Freigabe, Suche, Fremdzugriff, Quellbelege, Rückfragen und Anweisungen. Die Studio-Vorschau enthält Beispieldaten. Kein neuer Discord-Anruf, keine Live-Modellanfrage und kein Nachweis der Freigabequalität auf unabhängigen Daten.
