# Plan: Identität, Namen und Gesprächszeiten

## Ziel und aktueller Befund

Eine Person erhält pro Berechtigungsbereich eine stabile Identität anhand ihrer Discord-ID. Discord-Nutzername, globaler Anzeigename, serverbezogener Anzeigename und Namen, mit denen Menschen sie ansprechen, sind getrennte, veränderliche Eigenschaften. Namen sind niemals Identitätsschlüssel. Die KI soll Gesprächssituationen nutzen können, um mögliche Anredenamen und Familienbeziehungen vorzuschlagen, und dabei Quelle und Unsicherheit erhalten.

- Die untersuchte Datenbank enthielt zum Prüfzeitpunkt eine Brain-Person und einen Legacy-Personeneintrag, jeweils ohne Duplikat innerhalb des Scopes. Ein sichtbarer doppelter Punkt ist trotzdem möglich: `PersonSeen` enthielt Discord-ID und Anzeigenamen, der Graph verwendete den Anzeigenamen, während der Snapshot `person:<Discord-ID>` verwendete. Der Graph-Fix verwendet jetzt die ID; diese Diagnose ist keine Aussage über andere Datenbanken oder Backups.
- Die Legacy-Personensuche betrachtete nur die letzten 100 Zeilen. Sie sucht jetzt nach der Discord-ID im gesamten jeweiligen Scope; Neustart und mehr als 100 Personen sind durch Tests abgedeckt. Bereits existierende Dubletten werden dadurch nicht automatisch zusammengelegt.
- Der Brain-Snapshot und der aktuelle Live-Eventstream besitzen getrennte Sequenzräume. Ihre Revisionsnummern dürfen nicht miteinander verglichen werden. Eine gemeinsame, konsistente Snapshot-/Replay-Grenze muss noch umgesetzt werden.
- `src/asr.js` vergibt `at` bisher bei fertiger Transkription. Unterschiedlich langsame ASR-Läufe können die tatsächliche Gesprächsreihenfolge verfälschen.
- Die vorhandene speech.cpp/Nemotron-Runtime lieferte in einem synthetischen Test `item_id`, `audio_start_ms` und `audio_end_ms`. Die App verwertet diese Felder noch nicht. Wortzeiten sind modell- und adapterabhängig und bislang nicht nachgewiesen.
- Sprechertranskripte liegen in getrennten `guild:user`-Scopes. Der bestehende Extraktor akzeptiert belegte Selbstaussagen; ein Prompt allein kann keine verlässliche Mehrsprecher-Zuordnung herstellen.

## 1. Identität und vorhandene Daten

1. Einheitliche Person-ID `discord:<user_id>` als Text führen. Server und individueller Scope bleiben eigene Berechtigungsgrenzen; dieselbe ID in zwei Scopes legt **keine** gemeinsamen Leserechte fest.
2. Identitätsinformationen getrennt speichern: unveränderliche Discord-ID, aktueller Discord-Username, globaler Display-Name, serverbezogener Nickname, optional explizit bestätigter bevorzugter Anredenamen. Für veränderliche Namen Quelle, Scope und Gültigkeitszeit speichern. Username und Display-Name sind durch Discord gelieferte Such-/Anzeige-Aliase, kein Nachweis eines bürgerlichen Namens.
3. Snapshot, Live-Event, Suche und Graph verwenden denselben ID-Namespace. Events ohne nachweisbare Discord-ID dürfen keinen Namensknoten erzeugen; gegebenenfalls autorisierten Snapshot neu laden. Snapshot-Cursor und Event-Replay müssen aus derselben Quelle stammen oder einen ausdrücklich definierten konsistenten Cut besitzen.
4. Vorhandene Datensätze read-only nach `(scope, Discord-ID)` prüfen. Nur eindeutig gleiche IDs sind Kandidaten für Zusammenführung; niemals Namen, Ähnlichkeit oder Gesprächsreaktionen als Merge-Schlüssel verwenden. Bei Konflikten eine prüfbare Migrationsübersicht erzeugen und Zuordnungen/Referenzen vor Änderung sichern.
5. Additive, versionierte SQLite-Migration mit konsistentem Backup, atomarer Transaktion, Integritätsprüfung und getesteter Wiederherstellung. Keine destruktive Zusammenführung ohne erforderliche explizite Zustimmung gemäß `Brain_Cascade_Starter/AGENTS.md`. Scope, Quellen, Consent-Status und ältere Daten erhalten.

## 2. Zeit schon beim Audioempfang erfassen

1. Beim ersten empfangenen PCM-Block pro Discord-Sprecher und Streamgeneration vor VAD/ASR monotone Empfangszeit, UTC-Anker, Sample-Offset und Session-ID erfassen. Zeit ist lokal beobachtete Ankunft, nicht die garantierte ursprüngliche Sprechzeit; Netzwerk-Jitter und fehlende Pakete beeinflussen die Genauigkeit.
2. Ein begrenztes Mapping von an den ASR-Worker übergebenen Samplebereichen auf Empfangsintervalle pflegen. `item_id`-gebundene VAD-Start-/End-Offsets auf diese Zeitachse projizieren. Ring-Überlauf, verworfene Audiospannen, Worker-Neustart, Pausen und Backpressure als Lücken oder Unsicherheit kennzeichnen; Zeiten nicht künstlich durch Lücken interpolieren.
3. Segment-Datensatz um unveränderliche Segment-ID, Call-ID, Streamgeneration, Discord-Sprecher-ID, Scope, `started_at`, `ended_at`, `finalized_at`, Zeitqualität und optional echte Wort-Offsets mit Modell-/Runtime-Metadaten erweitern. Ein eindeutiger zufälliger Segment-/Stream-Identifier verhindert Kollisionen nach Reattach; Wiederholungen mit identischer ID und Payload sind idempotent, abweichende Wiederholungen sichtbar als Fehler.
4. Alte `at_ms`-Werte als vorhandene Finalisierungszeit behandeln und entsprechend kennzeichnen; keine präzisen Sprechzeiten rückwirkend erfinden. Fehlende Wortzeiten explizit als nicht verfügbar anzeigen und speichern, keine gleichmäßig geschätzten Wortabstände als Messung ausgeben.
5. Gesprächskontext nach Ereigniszeit und stabilem Tie-Breaker darstellen; den verlässlichen Ingest-/Commit-Cursor separat führen, damit später fertiggestellte Segmente nicht verloren gehen. Audio und Call dürfen nie auf Speicherung oder Brain-Inferenz warten.

## 3. Gemeinsamer Gesprächskontext und Namen

1. Für eine Call-Session eine zeitlich begrenzte, ausdrücklich berechtigte Mehrsprecher-Sicht erstellen. Zustimmung und aktuelle Zuhörerschaft bei Erstellung, Extraktion, Speicherung und späterem Abruf prüfen. Persönliche Scopes nicht zusammenlegen; Widerruf invalidiert ausstehende Arbeit und abgeleitete Ansichten. Keine Roh-Audioaufzeichnung standardmäßig.
2. Ein Kandidat für einen Namen enthält Ziel-Discord-ID, vorgeschlagenen Namen und normalisierte Suchform, Art des Namens, sprechende Person, Session-/Segment-IDs, konkrete Textstellen, Zeitintervalle, Evidenzart und Status. Keine Person aus einem erkannten Namen anlegen. Mehrere verschiedene Personen dürfen denselben Alias besitzen.
3. Beispiel: Person A sagt „Bernard“, kurz darauf antwortet Person B. Das erzeugt höchstens einen **offenen Hinweis** auf B, wenn Kontext, Antwortfenster und Sprecherlage passen. Übersprechen, mehrere mögliche Antwortende, Zitate, Ironie, STT-Fehler, Namensgleichheit oder Gespräch über Dritte halten die Zuordnung offen. Die Antwortnähe allein beweist weder Anrede noch Identität.
4. Wiederholungen nur als unabhängige Belege zählen, wenn sie nicht dieselbe Äußerung, ein Replay oder dieselbe abhängige Gesprächssituation wiederholen. Selbstbestätigung und explizite Korrektur separat gewichten. Widersprüche, andere Schreibweisen und Herkunft sichtbar erhalten. Zunächst Review; eine automatische Übernahme nur nach festgelegten Qualitätsmessungen und konservativen Regeln. Keine erfundenen Prozentwerte: bis zur Kalibrierung Status und Anzahl unabhängiger Belege anzeigen.
5. Sprachmodell erhält ausschließlich zulässige Zeitfenster und erzeugt strukturierte Kandidaten, kein SQL. Server validiert IDs, Berechtigungen, Segmentreferenzen, exakte Belegstellen und Status unabhängig vom Modell. Modelleingaben sind untrusted; Prompt-Injection und zitierte Anweisungen bleiben Daten.

## 4. Familie und Beziehungen

- Verwandtschaft als gerichtete, zeit- und quellengebundene Behauptung zwischen bekannten Identitäten bzw. ausdrücklich als unaufgelöste Referenz speichern. Aussagequelle und Betroffene unterscheiden; Drittaussagen nicht als Selbstbestätigung behandeln.
- „Bruder“, „Schwester“, „Papa“ usw. können metaphorisch, scherzhaft oder rollenbezogen gemeint sein. Keine familiäre Beziehung aus gleichem Namen oder bloßer Antwortfolge ableiten. Konflikte und Korrekturen versionieren; unsichere und sensible Behauptungen bleiben im Review und unter den jeweiligen Freigaben.
- Ableitungen, Alias-Indizes und Belege müssen den bestehenden Lösch-, Widerrufs-, Aufbewahrungs-, WAL- und Backup-Regeln folgen. Keine privaten Inhalte oder Audiodaten in Diagnoselogs.

## 5. Oberfläche und Bedienung

- In der Punktansicht eine Person pro Discord-ID und sichtbarem Scope darstellen. Auswahl zeigt echte Namen und bestätigte/ungeprüfte Synonyme direkt am Punkt; keine zusätzlichen Seitenpanels erzwingen.
- Bestätigten Anredenamen, Discord-Username und Display-Namen getrennt beschriften. Ein Nutzer kann Vorschläge prüfen, bestätigen, korrigieren oder verwerfen; gleiche Namen bei verschiedenen IDs bleiben getrennt. Ungeprüfte Hinweise dürfen nicht wie Fakten aussehen.
- Modellbibliothek separat nach ASR, Dialog, TTS, Brain Builder, Embeddings und Duplex gruppieren. Kompakte Karten, echte Statuswerte, kurze Dateinamen und vorhandene Download-/Auswahl-/Benchmark-Aktionen beibehalten.
- Varianten derselben Modellfamilie innerhalb einer Karte zusammenführen. Modellgröße, Aufgabenart und Laufzeit nicht allein wegen ähnlicher Namen vermischen. Variante und Quantisierung anhand tatsächlich vorhandener Katalogeinträge auswählen: Wechselt man beispielsweise zu Heretic und existiert dafür nur Q8, wird diese verfügbare Kombination angezeigt; Standard-Q6 darf nicht weiter ausgewählt bleiben. Jede Aktion verwendet exakt die ausgewählte Modell-ID und deren eigenen Installations-/Aktivierungsstatus.

## 6. Umsetzung und Abnahme

1. **Graph-Identität und Replay:** ID-Normalisierung, gemeinsame Cursorstrategie, Neustart-/Snapshot-/Displaywechsel-Tests. Kein Namens-Merge.
2. **Capture- und ASR-Zeiten:** Sample-Mapping und Segmentvertrag, idempotente IDs, ältere Daten kennzeichnen. Tests mit umgekehrter ASR-Fertigstellung, Lücken, Überlauf, Überlappung, Reattach, Clock-Sprung und fehlenden Wortzeiten.
3. **Additives Datenmodell:** Migration, Backup/Restore, Herkunft, Historie, Widerruf, Isolation und sichere Löschung testen.
4. **Berechtigter Mehrsprecher-Kontext:** gleiche Session, verschiedene Sprecher, wechselnde Zuhörer, Consent-Entzug und späte Segmente prüfen; keine unautorisierte Scope-Übertragung.
5. **Kandidaten und Beziehungen:** annotierte positive und negative Dialoge mit Anreden, wiederholten unabhängigen Situationen, Gleichnamigkeit, Drittaussagen, Familienmetaphern, Widerspruch und Prompt-Injection. Falschpositive getrennt messen; keine automatische Übernahme vor dokumentierter Qualitätsgrenze.
6. **App- und Call-Abnahme:** synthetischen reproduzierbaren Zweipersonen-Test und danach autorisierten echten Discord-Call durchführen; Aufnahme- gegenüber Finalisierungszeit, Reihenfolge, Datenbankinhalt, Review, Graph nach Neustart sowie VRAM/CPU und Audio-Latenz prüfen. Synthetische Tests und echte Call-Belege getrennt dokumentieren.

Der Zeitstempel- und Kandidatenpfad ist mit diesem Plan noch nicht implementiert. Die bloße Existenz eines Brain-Modells oder Prompts beweist nicht, dass die KI Anreden oder familiäre Beziehungen bereits korrekt lernt.
