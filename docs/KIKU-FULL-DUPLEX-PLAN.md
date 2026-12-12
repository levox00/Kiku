# Ein Full-Duplex-Modell für Kiku

**Entwicklungsplan vom 12. Dezember 2026 · Noch nicht implementiert**

Kiku soll weiter zuhören, während es antwortet, eine Korrektur sofort übernehmen und im Gespräch die App, freigegebene Discord-Bots und Brain bedienen. Auf einer 12-GiB-GPU soll dafür **ein einziger geladener Satz Modellgewichte** ausreichen. Englisch hat Priorität. Deutsche Dialoge, Unterbrechungen und Werkzeugaufrufe gehören von Anfang an in die Tests.

Die bestehende [Nerve-Kaskade](STUDIO.md#kiku-nerve) bleibt bis zur Abnahme der Standard und die Referenz für Stimmqualität. Der erste Prototyp soll beweisen, dass Kiku während einer laufenden Brain-Suche eine Korrektur versteht. Weitere Optimierung der Millisekunden hat vorerst keine Priorität.

## Ein Gespräch als Abnahmetest

> **Alex** – “Which GPU did I tell you I use? … Actually, I mean Sam’s GPU.”
>
> **Kiku** – “I don’t have a shared entry for Sam’s GPU.”
>
> **Alex** – “Open my voice settings and switch to my saved Studio voice.”
>
> **Kiku** – “Studio is selected.”
>
> **Alex** – “Ask the project bot to post my setup in the team channel.”
>
> **Kiku** – “I’ve prepared a draft. Check the channel and what you want to share.”

In diesem erfundenen Test darf Alex die App steuern, für Sam gibt es keine freigegebene Angabe. Die erste Suche kann bereits laufen. Mit der Korrektur verfällt ihr Ergebnis. Die App bestätigt den Wechsel tatsächlich, bevor Kiku ihn meldet. Der letzte Schritt öffnet eine Vorschau mit Bot, Server, Kanal und Inhalt. Ohne bestätigte Freigabe verlässt keine private Information das Gespräch. Eine weitere Stimme im Kanal macht eine private Vorschau ungültig.

## Was „ein Modell“ bedeutet

| Teil | Ziel im nativen Modus |
| --- | --- |
| Hör- und Sprachverarbeitung | Ein gemeinsamer, kausaler Modellkern mit integriertem Audioeingang, Sprachdecoder, Sprecherkonditionierung und Ausgaben für Text und Werkzeuge. Ein Checkpoint, eine geladene Instanz. |
| Desktop und Discord | Die App verwaltet Audiopuffer, Sitzungen, Zugänge, Rechte und Befehle. Der Modellkern bekommt die erlaubten Funktionen als kleine, typisierte Auswahl. |
| Gedächtnis | Brain bleibt der dauerhafte lokale Speicher. Suche, Zugriffsprüfung und Revisionen laufen in Rust und SQLite. Für Interpretation und spätere Vorschläge verwendet Kiku dieselben Modellgewichte in einem isolierten Kontext. |
| Ausschlusskriterium | Ein zweiter laufender ASR-, Dialog-, TTS-, Embedding-, Vision- oder Brain-Modellprozess für diese Funktionen verletzt das Ziel. Das Bündeln mehrerer unabhängiger Modelle in eine Datei reicht nicht. |

Der Kern verarbeitet gleichzeitig eintreffendes und eigenes Audio. Er entscheidet pro Zeitschritt, ob er spricht, zuhört, kurz bestätigt oder seine Ausgabe abbricht. Ein vollständiges Transkript ist keine Startbedingung. Die App kann Audio jederzeit stoppen, auch wenn der Kern gerade antwortet oder ein Werkzeug noch arbeitet.

```mermaid
flowchart LR
    Mic["Mikrofon oder Discord-Audio"] --> In["Eingabe je Sprecher"]
    In --> Core
    subgraph Model["Ein trainierter Checkpoint"]
        Core["Gemeinsamer Gesprächszustand"]
        Voice["Stimmprofil und Audioausgabe"]
        Tools["Text und strukturierte Anfragen"]
        Core --> Voice
        Core --> Tools
        Voice -->|"eigener Sprachverlauf"| Core
    end
    Voice --> Gate{"Darf Kiku das jetzt sagen?"}
    Gate -->|"ja"| Out["Kopfhörer oder Discord"]
    Gate -->|"nein"| Stop["Puffer verwerfen"]
    Tools --> Host["Kiku prüft Sitzung und Rechte"]
    Host --> App["Studio"]
    Host --> Bot["Freigegebener Bot"]
    Host --> Brain["Freigegebenes Brain"]
    App --> Result["Geprüftes Ergebnis"]
    Bot --> Result
    Brain --> Result
    Result --> Core
```

## Den Modellkern auswählen

Zuerst ist zu prüfen, ob ein kleiner Kern Sprache mit ausreichender Qualität erzeugen und zugleich zuverlässig Werkzeuge wählen kann. Dafür sind zwei Forschungswege sinnvoll. Im Produkt soll **genau einer** zum Einsatz kommen.

| Weg | Vorteil | Risiko und Entscheidung |
| --- | --- | --- |
| A · [Haru-4B](https://huggingface.co/higurashi-ai/Haru-4B) als Forschungsbasis | Gleichzeitiges Sprechen und Hören, Englisch, Deutsch und Referenzstimme sind angelegt. | Das Basismodell ist ein Forschungsmodell. Dynamische Werkzeugergebnisse, Anweisungsbefolgung und Voice Design brauchen eigene Arbeit. Ein 4B-Kern belegt in BF16 rechnerisch bereits rund 7,45 GiB für die Gewichte. Zuerst API und Speicher prüfen. |
| B · Kleiner eigener Kern mit [Qwen3-1.7B](https://huggingface.co/Qwen/Qwen3-1.7B) als Textinitialisierung | Mehr Platz für Audio, Werkzeuge, Modellzustand und Desktop. Der Textpfad kann zunächst getrennt geprüft werden. | Qwen3 ist hier nur der Ausgangspunkt für die Gewichte. Neue Audioanschlüsse, gemeinsames Duplex-Training und passende Daten sind nötig. Ein brauchbarer Sprachdecoder ist das größte Entwicklungsrisiko. |

**Vorgeschlagene Reihenfolge**

Ein begrenzter Test mit Weg A soll zeigen, ob sich der Gesprächskontext während des Sprechens sicher ändern lässt. Für das Ziel von 6–8 GiB ohne Q4/Q6 hat anschließend der kleinere Weg B Vorrang. Wenn die kompakte Stimme den Hörvergleich verliert, bleibt Nerve verfügbar. Die Stimmqualität hat bei der Auswahl Vorrang.

Als Architekturvorbilder dienen [Moshi und Mimi](https://github.com/kyutai-labs/moshi) für fortlaufende Audioströme und [NemotronLabs VoiceChat](https://arxiv.org/abs/2609.21967) für getrennte Ausgaben von gesprochener Antwort, Transkript und Funktionsaufruf. [VoxCPM2](https://huggingface.co/openbmb/VoxCPM2) liefert den Vergleich für Voice Design und Referenzstimme. Diese Projekte sind keine austauschbaren Gewichtssätze.

### Zeitablauf und Stimme

1. Kiku liest weiter die 20-ms-Audiopakete. Für Weg B ist ein interner Modellschritt von 80 ms ein erster Versuch. Der Audiodecoder erzeugt daraus zusammenhängende Blöcke. Der Eingang läuft auch während der Ausgabe weiter.
2. Ein eigener Ausgang meldet Sprachbeginn, Fortsetzung, Korrektur und Unterbrechung. Kiku verwirft nach einem Abbruch Warteschlangen und setzt den Gesprächszustand auf das tatsächlich abgespielte Audio zurück. Ein kurzes „mhm“ gehört als Gegenbeispiel in den Test.
3. **Voice Design** kodiert die Stimmbeschreibung im gemeinsamen Kern. **Reference WAV** kodiert eine dafür freigegebene Aufnahme über den integrierten Audioeingang. Beide bilden dasselbe Format für ein Stimmprofil. Speichern und Umschalten bleiben in **Voices**. Ein Wechsel erfolgt an einer sicheren Audiogrenze und verwirft noch nicht gesprochene alte Blöcke.
4. Übernommen werden dürfen die ursprünglichen Beschreibungen und autorisierten WAV-Dateien. Die neuen Stimmprofile müssen neu berechnet werden. Bestehende VoxCPM2-Zwischenwerte sind kein zugesichertes Austauschformat.
5. Die erste Version verarbeitet eine freigegebene Sprecherquelle. Mehrere Mikrofone folgen mit getrennten Eingängen pro Discord-ID und separater Sprecherzuordnung. Unbekannte oder gemischte Stimmen erhalten keinen persönlichen Gedächtniszugriff und dürfen keine Aktionen auslösen.

## Zugriff auf Studio, Discord und Brain

Kiku übersetzt die Absicht in einen überprüfbaren Auftrag. Die folgenden Funktionsnamen sind **Vorschläge** für eine zukünftige interne Schnittstelle. Der Bot nimmt keine beliebigen URLs, Shell-Befehle, Datenbankabfragen oder Zugangsdaten vom Modell entgegen.

| Bereich in Studio | Beispielauftrag | Freigabe |
| --- | --- | --- |
| Overview, Test Center, Logs | `studio.status`, `test.preview`, `logs.summary` | Nur bereinigte Zustände. Ein belastender Test braucht eine eigene Ressourcenfreigabe. |
| Call und Models | `call.status`, `call.leave`, `models.prepare_switch` | Nur für die aktuelle Sitzung. Verbrauch und Gesprächsabbruch vor einem Modellwechsel anzeigen. |
| Voices, Personality, Kiku Waifu | `voice.select`, `persona.preview`, `avatar.gesture` | Reversible Änderungen für berechtigte Nutzer. Neue Referenz, Kamera oder Freigabe über Studio bestätigen. |
| Settings und Navigation | `ui.open`, `settings.propose` | Registrierte Ansichten und erlaubte Felder. Zugangsdaten nur im lokalen Einrichtungsdialog bearbeiten. |
| Chat, AI Actions, Gaming, Events, Soundboard | `discord.read_status`, `discord.prepare_post`, `event.preview`, `sound.play` | Erlaubte Server, Kanäle und Bot-Funktionen. Sichtbare oder hörbare Aktionen nach geltender Bestätigung ausführen. |
| Moderation | `moderation.preview` | Betroffene Person, Wirkung und Dauer anzeigen. Rechte und Rollenrang beim Ausführen erneut prüfen. |
| Brain und Relationships | `brain.search`, `brain.propose_memory`, `relationship.explain` | Nur freigegebene Treffer. Änderungen als Vorschlag. Freigabe, Widerruf und Löschung über einen bestätigten lokalen Vorgang. |

Für jede bedienbare App-Aktion wird ein Eintrag mit Eingaben, Rückgabe, Berechtigung, Bestätigung und Abbruchverhalten gepflegt. Ein Abdeckungstest ordnet jede Schaltfläche und jeden Discord-Befehl einem Eintrag oder einer begründeten manuellen Ausnahme zu. Rein lokale Navigation braucht einen Weg zurück zum Rust-Fenster. „Vollständig bedienen“ umfasst auch das Öffnen des richtigen manuellen Dialogs, wenn die Person selbst entscheiden muss.

### Mehrere Bots und Brains

Heute betreibt der Host einen Discord-Client und einen Brain-Client. Geplant ist ein lokales Verzeichnis mit freigegebenen Bot- und Brain-Profilen, getrennten Zugangsdaten, Berechtigungen und Speicherbereichen. Ein fremder Bot ist nur über eine vom Betreiber freigegebene Schnittstelle erreichbar. Bei unklarem Ziel fragt Kiku nach. Ein privates Brain darf keine Daten über einen anderen Bot veröffentlichen, nur weil derselbe Sprecher beide benutzen darf.

Für Brain sind getrennte Befehle zum Auflisten erreichbarer Speicher, Öffnen eines Eintrags, Vorschlagen einer Korrektur und Anzeigen widersprüchlicher Quellen vorgesehen. Eine Korrektur verweist auf die konkrete Erinnerung und deren alte Revision. Hat jemand den Eintrag inzwischen geändert, muss Kiku den neuen Stand anzeigen. Änderungen von Freigaben, Löschungen und Datenexporte erfordern einen eigenen Vorgang in Studio.

[Die aktuelle Bildanalyse](../src/integration-vision.js) fragt ein separates lokales Modell ab. Im strikten Ein-Modell-Betrieb bleibt diese Funktion zunächst aus. Kiku kann Einstellungen und Ansichten über strukturierte App-Daten bedienen. Soll es auch Bilder verstehen, braucht ein späterer Checkpoint einen mittrainierten Bildeingang und eine neue Speicherprüfung. Bis dahin bleibt die Funktionsabdeckung ausdrücklich unvollständig.

### Werkzeugaufrufe während des Sprechens

```mermaid
sequenceDiagram
    participant U as Sprecher
    participant K as Modell
    participant H as Kiku
    participant B as Brain
    U->>K: Welche Grafikkarte habe ich ...
    K->>H: Suchvorschlag A
    H->>B: Lokale Lesesuche für A
    U->>K: ... ich meine die von Sam
    K->>H: A abbrechen und B prüfen
    B-->>H: Spätes Ergebnis für A
    Note over H: Ergebnis A verwerfen
    H->>B: B mit aktuellen Freigaben suchen
    B-->>H: Keine freigegebene Information
    H-->>K: B ohne Treffer
    K->>H: Audio für B
    H->>U: Dazu habe ich keine freigegebene Angabe.
```

**Wann die Stimme warten muss**

Sobald eine Aussage von einer offenen Anfrage abhängt, sperrt der Host die Ausgabe für den gesamten betroffenen Antwortteil. Die Sperre beginnt vor dem ersten Audioblock. Der Kern hört weiter zu. Ein erlaubtes Ergebnis wird als eigener Eingabeblock mit Anfrage-ID und Status in den laufenden Kontext eingesetzt. Bereits vor dem Ergebnis erzeugte Behauptungen werden verworfen. Erst der auf Basis des geprüften Ergebnisses neu erzeugte Antwortteil darf abgespielt werden. Bei unbekannter Zuordnung bleibt die Ausgabe gesperrt. Eine abgefangene Unterbrechung kann bereits Gehörtes nicht zurücknehmen.

Bei Fragen zu gespeicherten Fakten und bei Befehlen prüft der Host zusätzlich, ob der erforderliche Werkzeugaufruf tatsächlich vorliegt. Fehlt er, fordert Kiku den Aufruf an oder fragt nach. Eine Aussage wie „gesendet“ setzt eine positive Ausführungsquittung voraus.

- **Vertrauensgrenze** – Der Modellvorschlag enthält nur Werkzeug und fachliche Argumente. Kiku bindet ihn an Bot, Server, Kanal, Sitzung, Sprecher, Zuhörer, Berechtigungsstand, Version des gesprochenen Auftrags und eine eigene Anfrage-ID. Daten aus Chat, Logs und Erinnerungen sind Inhalte und können keine Rechte vergeben.
- **Lesen** – Nur erlaubte lokale Suchen dürfen bei vorläufiger Sprache beginnen. Vor dem Einfügen in den Modellkontext und vor der Wiedergabe erneut prüfen. Bei privater Information in einem öffentlichen Raum eine private Ansicht anbieten. Bei Widerruf, Sprecherwechsel oder neuen Zuhörern alte Ergebnisse, Audio und betroffene Modellzustände verwerfen. Ein gemischter privater KV-Cache muss vollständig neu aufgebaut werden.
- **Schreiben** – Erst nach finaler Absicht, gültigen Rechten und gegebenenfalls ausdrücklicher Bestätigung. Kiku bindet die Bestätigung an exakt angezeigte Parameter und ein Ablaufdatum. Doppelte Ereignisse dürfen dieselbe Aktion nur einmal auslösen. Bei unterbrochenem Versand den Status prüfen, bevor Kiku einen Erfolg behauptet oder erneut sendet. Bereits versandte Nachrichten lassen sich nicht durch Stoppen der Audioausgabe zurückholen.
- **Fehler** – Der Audiostrom bleibt bei einer langsamen Suche offen. Ein Timeout, ein widersprüchlicher Treffer oder ein nicht verfügbarer Bot führt zu einer ehrlichen Rückmeldung. Kiku darf weder ein Ergebnis erfinden noch den letzten Treffer eines anderen Gesprächs verwenden.

## Wo die Entwicklung in Kiku ansetzt

| Bestand | Geplante Änderung |
| --- | --- |
| [Gesprächssteuerung](../src/live.js), [Audiowiedergabe](../src/live-audio.js), [Modelle](../src/models/catalog.js) | Einen eigenen nativen Modus mit Start, Audio, Ereignissen, Unterbrechung und Entladen ergänzen. Pro Anruf genau einen Modus festlegen. Bei zu wenig Speicher vor dem Start Nerve anbieten. |
| [Studio-Host](../setup/studio-host.mjs) und [Discord-Dialoge](../src/integration-dialog.js) | Den einmaligen Duplex-Kontext durch laufende Ereignisse ergänzen. Auch Textanfragen aus Discord über denselben Kern führen. Im nativen Modus weder `ensureSharedBrain` noch einen separaten Dialog-, ASR- oder TTS-Worker starten. |
| [Bridge](../setup/control-bridge.mjs), [Rust-Client](../control/src/bridge.rs), [Desktop](../control/src/main.rs) | Bestehende Handler und deren Prüfungen wiederverwenden. Einen typisierten Kanal für Ansicht, Vorschau, Bestätigung und Ergebnis ergänzen. Keine simulierten Mausklicks. |
| [Discord-Integrationen](../src/integrations.js), [Aktionsvorschau](../src/integration-actions.js), [Sprachmoderation](../src/voice-actions.js) | Rechteprüfung und erneute Prüfung direkt vor der Ausführung beibehalten. Aktionen aus bestätigter Sprache und aus der UI durch denselben Handler führen. |
| [Brain-Client](../src/brain-client.js), [Suche](../src/brain-retrieval.js), [Rust-Dienst](../Brain_Cascade_Starter/src/service.rs) | Heute bekommt ein einzelner Anrufer im bisherigen Duplex-Pfad beim Start bis zu sechs Erinnerungen mit insgesamt höchstens 900 Zeichen. Gruppen starten ohne diesen Auszug. Geplant sind eng begrenzte Suchergebnisse samt Datenrevision und Quellen-ID während des Gesprächs. Die aktuelle Suche liefert keine atomare Revision mit. |
| [Speicher und Extraktion](../Brain_Cascade_Starter/src/lib.rs) | FTS5 und BM25 ohne zusätzliches Embedding-Modell nutzen. Finale freigegebene Segmente deduplizieren. Den separaten Extraktor auf Port 8082 durch Hintergrundaufträge an denselben Checkpoint ersetzen. Bei neuem Audio pausieren und den Arbeitskontext isolieren. |

## Speicherbudget für eine RTX 5070 mit 12 GiB

Rechenbeispiel für Weg B, **keine Messung**. Ein gemeinsamer Kern, eine aktive Sitzung und BF16-Gewichte ohne zusätzliche Q4- oder Q6-Variante. Für die neu zu entwickelnden Teile dienen die Parameterzahlen als Obergrenzen für den Entwurf.

| Anteil | Annahme | Speicher |
| --- | --- | ---: |
| Textinitialisierung | 1,7 Mrd. Parameter | 3,17 GiB |
| Audioeingang | 0,3 Mrd. Parameter | 0,56 GiB |
| Sprachdecoder und Stimme | 0,5 Mrd. Parameter | 0,93 GiB |
| Werkzeug-, Zeit- und weitere Ausgaben | 0,1 Mrd. Parameter | 0,19 GiB |
| KV-Cache | 4.096 gemeinsame Positionen | 0,44 GiB |
| CUDA, Zwischenwerte und laufende Audiopuffer | vorläufige Reserve | 1,2–2,2 GiB |
| **Modellbetrieb gesamt** | **2,6 Mrd. Parameter, gerundet** | **6,48–7,48 GiB** |

Die Gewichte belegen rechnerisch `2,6 × 10⁹ × 2 / 2³⁰ = 4,84 GiB`. Der Cache folgt der [Qwen3-1.7B-Konfiguration](https://huggingface.co/Qwen/Qwen3-1.7B/blob/main/config.json) mit `2 × 28 Schichten × 8 KV-Köpfe × 128 Werte × 4.096 Positionen × 2 Byte`. Diese Rechnung gilt nur bei unveränderter Aufmerksamkeitsstruktur und einem gemeinsamen Verlauf. Audio, Text und Werkzeugergebnisse teilen sich den Platz. Eine zweite Sitzung, zusätzliche Audiocaches oder Änderungen am Kern erhöhen den Bedarf. Keine minutenlange Aufzeichnung im Cache halten.

### Lange Gespräche

Bei nur einer Position pro 80-ms-Schritt reichen 4.096 Positionen theoretisch für knapp 328 Sekunden. Text und Werkzeuge verkürzen das Fenster. Ab 75 % Belegung verdichtet derselbe Kern in einer Sprechpause den älteren Verlauf. Dabei bleiben offene Aufträge, die letzte Korrektur und ihre Quellen-IDs explizit erhalten. Die App behält einen kurzen unveränderten Übergang zum nächsten Fenster. Wenn die Verdichtung zu lange dauert, werden alte unkritische Abschnitte verworfen und bei Bedarf neu abgefragt. Für Zusammenfassungen gelten dieselben Freigaben wie für den ursprünglichen Inhalt. Sie werden nicht automatisch zu dauerhaftem Wissen.

Priorität haben Live-Audio und Unterbrechungen. Sprachsitzung, Textanfragen anderer Bots und Gedächtnisarbeit nutzen getrennte Kontexte mit demselben Gewichtssatz. Im ersten Prototyp werden Hintergrundaufträge bis zum Sitzungsende zurückgestellt. Erst nach einer eigenen Speicherprüfung dürfen sie in kurzen, abbrechbaren Zeitfenstern neben einer aktiven Sitzung laufen.

Als Grenze für die erste Hardwareprüfung gelten 10,5 GiB **gesamte** GPU-Belegung inklusive Desktop. Spitzen mitmessen, auch bei Modellstart und Stimmwechsel. Bei zu wenig Reserve keine parallelen Gewichtssätze laden. Vor einem Wechsel den alten Worker entladen. Spiele und andere GPU-Aufträge haben Vorrang.

## Trainings- und Entwicklungsreihenfolge

Die Zeiträume sind grobe Planungsannahmen für eine erfahrene Person mit nutzbaren Ausgangsgewichten und geklärten Datenrechten. Sie beziehen sich auf Entwicklungsarbeit. Die tatsächliche Trainingsdauer ist erst nach einem Durchsatztest abschätzbar.

| Phase | Ergebnis und Bedingung für den nächsten Schritt | Größenordnung |
| --- | --- | --- |
| 1 · Bedienung simulieren | Offline-Test mit künstlichen Bot- und Brain-Profilen, Rechtewechsel, Korrekturen und verspäteten Ergebnissen. Alle verbotenen Aktionen bleiben gesperrt. | 1–2 Wochen |
| 2 · Native Machbarkeit | Weg A auf Ereigniseingabe, paralleles Hören, Sprachausgabe und sichere Abbrüche prüfen. Fehlt der Zugriff auf den laufenden Zustand, die Runtime nicht als Grundlage einplanen. | 2–4 Wochen |
| 3 · Kleiner Kern | Mit Weg B zunächst Text, Werkzeugwahl und Rückgaben prüfen. Dann kontinuierlichen Audioeingang, Hilfstranskript und Audioausgabe gemeinsam trainieren. Bei unverständlicher Sprache oder zu hohem Speicherbedarf neu dimensionieren. | 6–12 Wochen bis zu einem Forschungsprototyp, bei fehlenden Daten länger |
| 4 · Stimme und Gespräch | Beide Stimmmodi auf denselben Sprecherraum trainieren. Unterbrechungen, Überlappungen, Pausen, „mhm“, Negationen und Sprachwechsel gezielt nachtrainieren. | 4–8 Wochen oder länger |
| 5 · App und Bot | Native Runtime hinter einer experimentellen Auswahl testen. Erst mit Attrappen, dann im privaten Testserver und schließlich mit ausdrücklich ausgewählten Integrationen. | 3–6 Wochen |

### Lokales Training

Auf 12 GiB zuerst einzelne Adapter mit [LoRA](https://www.microsoft.com/en-us/research/publication/lora-low-rank-adaptation-of-large-language-models/), kurzen Sequenzen und eingefrorenem Kern erproben. Neue Audioanschlüsse müssen zusätzlich gelernt werden. Ein vollständiger Trainingslauf mit beispielhaft 16 Byte je Parameter für Gewichte, Gradienten und Optimierer würde bei 2,6 Milliarden Parametern schon rund 38,7 GiB vor Aktivierungen benötigen. Gemeinsames Vortraining in guter Sprachqualität kann größere Hardware und deutlich mehr Daten erfordern. Kein Cloud-Training ohne eigene Entscheidung.

### Daten

Zunächst synthetische Werkzeugdialoge mit Abbrüchen und Antwortfehlern erzeugen. Danach lizenzierte, zeitlich ausgerichtete englische und deutsche Dialogspuren mit Sprechpausen und Überlappungen nutzen. Sprecher, Aufgaben und Fakten zwischen Training und Prüfung trennen. Keine privaten Brains, Discord-Mitschnitte oder hochgeladenen Referenzen automatisch ins Training übernehmen. Für jede Modellbasis, Trainingsquelle und mögliche Weitergabe die Nutzungsrechte separat klären.

## Wann der native Modus den Standard ablösen darf

Vorgeschlagene Abnahme vor der ersten öffentlichen Aktivierung. Diese Tests stehen aus.

- [ ] **Ein Modell** – Prozess- und Speicherprüfung bei Sprache, Discord-Text, Brain-Suche und späterer Gedächtnisarbeit. Es ist genau eine Instanz des Checkpoints geladen.
- [ ] **Duplex** – 100 kontrollierte Unterbrechungen und 100 kurze Rückmeldungen. Getrennt messen, wann die Ausgabe stoppt und wie oft Kiku ein „mhm“ falsch als Abbruch wertet. Ziel ist eine Unterbrechung in höchstens 150 ms bei 95 % der Testfälle im lokalen Audiopfad.
- [ ] **Werkzeuge** – 200 unbekannte Aufgaben auf Englisch und Deutsch. Mindestens 95 % richtige Funktion und Argumente bei eindeutigen erlaubten Aufträgen. Keine unbestätigte Änderung, keine doppelte Ausführung und keine falsche Erfolgsmeldung im Test.
- [ ] **Gedächtnis** – Zwei Bots, zwei Brains und widersprüchliche Testdaten. Kein privater Treffer bei fehlender Freigabe, keine Ausgabe an das falsche Profil und keine alte Antwort nach einer Selbstkorrektur. Jede Verletzung stoppt die Freigabe.
- [ ] **Stimme** – 20 englische und 10 deutsche Texte je Stimmmodus verdeckt und bei gleicher Lautheit gegen VoxCPM2 vergleichen. Natürlichkeit, Stimmtreue, Variabilität und Aussprache getrennt bewerten. Die Stimme muss auch im persönlichen Hörvergleich überzeugen.
- [ ] **Latenz und Stabilität** – Eingabeende bis zum ersten inhaltstragenden Wort sowie Unterbrechungen messen. Warmstart, Kaltstart, Brain-Zugriff und Discord getrennt mit Median und 95. Perzentil ausweisen. 500–700 ms bleiben ein guter Orientierungswert. Die [Nerve-Messungen](BENCHMARKS.md#studio-component-replay) zeigen die Streuung bei lokalen Audiopuffern.
- [ ] **Langer Anruf** – Mindestens 30 Minuten mit mehreren Kontextwechseln, einer Korrektur an einer Fenstergrenze, einem ausstehenden Bot-Auftrag und einem Wechsel der Zuhörer. Speicher darf nicht laufend wachsen. Offene Aufträge bleiben eindeutig, widerrufene Inhalte verschwinden.
- [ ] **Rückweg** – Nach Abbruch, Speicherknappheit oder Modellfehler kann die nächste Sitzung mit dem bisherigen Nerve-Profil starten. Stimmen, Freigaben und Datenbank bleiben erhalten.

## Erster Versuch nach Freigabe

Den Beispieldialog oben zunächst rein lokal mit einer simulierten Werkzeugantwort durchspielen. Während Suche A läuft, ändern sich Frage und Zuhörer. Erst wenn das System alte Fakten zuverlässig zurückhält und die neue Frage weiterhin versteht, lohnt sich das teure gemeinsame Audiotraining.
