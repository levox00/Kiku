# Kiku: Voice-Modelle und Brain

Für Discord-Gruppen verarbeitet Cascade mit Parakeet bis zu acht Mikrofone getrennt. **Autonomy → Group replies** regelt für alle Cascade-Dialogmodelle, ob Kiku antwortet. Das native Semi-Full-Duplex-Modell bekommt einen gemeinsamen Audiomix. Die [Anleitung für Gruppen](docs/STUDIO.md#group-call-profiles) erklärt Gesprächskontext, Profilbilder und die separate Einwilligung für Erinnerungen.

**Models → Lab builds** zeigt Textexperimente und das Archiv. Die Seite erscheint nur bei lokal eingerichteten [Forschungsmodellen](control/docs/MODELS.md#kiku-lab). Die Modellkarten zeigen Dateigröße, Speicherbedarf und verfügbare Messwerte. Unter **Voices → Lab voices** findest du die experimentellen Stimmen und ihre Profile. Unter **Voice presets → Add reference audio** kannst du bei kompatiblen Modellen eine [eigene Aufnahme](control/docs/MODELS.md#add-a-personal-reference-voice) mit 2 bis 10 Sekunden Sprache, Namen und genauem Wortlaut speichern. Die rote Warnung markiert unfertige Varianten. Stimme, GPU-Budget, Modell und Persona-Einstellungen bleiben auf diesem PC gespeichert. Mit **Use** übernimmst du eine kompatible Stimme samt Referenz für [Discord- und Mikrofonanrufe mit Cascade](control/docs/MODELS.md#use-a-lab-voice-in-calls). Die Auswahl bleibt nach dem Neustart erhalten. Unter **Live voices** kannst du wieder eine andere Stimme wählen. Unter **Saved references → Edit** kannst du Namen und Wortlaut ändern. Mit **Start at** wählst du bei längeren Dateien den Anfang des Ausschnitts. **Save & use** speichert und aktiviert die Stimme. **Overview** zeigt das aktive Modell. Conversation und Brain nutzen den gemeinsamen Worker nur bei bestätigter Unterstützung. Experimentelle Stimmen benötigen eigene lokale Gewichte und einen passenden Worker. Das Laden kann eine Minute dauern.

Die App nutzt im Cascade-Modus vier getrennte Rollen: ASR, Dialog, TTS und den CPU-Brain-Builder. Der optionale E5-Embedding-Worker läuft ebenfalls auf der CPU. Im Duplex-Modus nutzt PersonaPlex ein eigenes Speech-to-Speech-Modell; der gemeinsame Brain-Dienst bleibt separat.

## Wenn sich eine Antwort wiederholt

Im Cascade-Modus schreibt das **Dialogmodell** den Antworttext. Ein Wechsel zwischen MOSS, Piper und anderen Stimmen ändert die Vertonung. Für ein anderes Antwortverhalten wähle unter **Models** das Dialogmodell. **Loaded models** zeigt den gestarteten Worker. Bei automatischer Platzierung kann der Gerätestatus Auto bleiben.

Bei lokal von Kiku gestarteten Dialogmodellen vergleicht die App eine neue Antwort mit der letzten Antwort für dieselbe Person und dasselbe Publikum. Wenn die neue Frage anders ist und die vollständige Antwort übereinstimmt, versucht Kiku vor der Ausgabe einmal eine neue Formulierung ohne den letzten Austausch im Prompt. Der Versuch kann länger dauern und dieselbe Antwort liefern. Die Prüfung greift ab vier Wörtern und 16 Zeichen ohne Ziffern. Ausdrückliche Wiederholungswünsche auf Deutsch und Englisch, kurze Antworten und direkt bestätigte Erinnerungen sind ausgenommen. Unmittelbar doppelte längere Sätze innerhalb einer Antwort entfallen auch im Gesprächsverlauf. Die geschützte Zeitdiagnose meldet bei Bedarf `repeatRetry` und `duplicatesSkipped` ohne Antworttext.

MOSS Nano und die englischen Piper-Stimmen sind für Englisch eingetragen. Für deutsche Texte eignet sich beispielsweise Piper Thorsten oder eine mehrsprachige Stimme. Der Auto-Modus kann auch deutschen Text an eine englische Stimme weiterreichen. Die CPU-Sitzungen von MOSS deaktivieren ab v0.24 die ONNX-Speicherarena und gespeicherte Speicherpläne. Der Effekt auf RAM und Latenz bei längeren Gesprächen ist noch offen.

Die automatischen Integrationstests prüfen die Auswahl aller sechs ASR-Einträge, den Prozessstart der 13 Dialog- und acht Brain-Modelle, die Verfügbarkeit der sieben Sprachmodelleinträge und die Übergabe an 18 lokale Stimmeinträge und acht API-Modellvarianten. Der E5-Test prüft die Warteschlange und den Abbruch. Die Tests simulieren Prozesse und HTTP-Antworten. Sie prüfen keine Stimmqualität und keine Live-Verfügbarkeit eines Anbieters.

## Fish Audio S2-Pro

**Built with Fish Audio** · [S2-Pro auf Hugging Face](https://huggingface.co/fishaudio/s2-pro) · [Fish Audio Research License](licenses/fish-audio/S2-Pro.md) · [Einrichtung](docs/STUDIO.md#local-s2-pro)

**Kiku Wave Pro · S2-Pro** ist eine optionale CUDA-Stimme für kurze englische und deutsche Texte in Cascade. Der separate API-Eintrag nutzt den Dienst von Fish Audio. Die lokale Variante braucht keinen API-Schlüssel. Die Modelllizenz erlaubt Forschung und nichtkommerzielle Nutzung. Für kommerzielle Nutzung verlangt Fish Audio eine eigene Lizenz.

1. Richte die [Fish-Speech-Umgebung](docs/STUDIO.md#local-drama-3) mit CUDA und BF16-Unterstützung ein. Eine vorhandene Drama-3-Umgebung kannst du wiederverwenden.
2. Registriere S2-Pro im Kiku-Ordner mit `node setup/configure-drama3.mjs --model s2-pro --python .venv-drama3/Scripts/python.exe --fish vendor/fish-speech`. Passe die Pfade an. Für bereits vorhandene Gewichte ergänze `--weights "D:/Models/s2-pro"`. Ein identischer, gemeinsam genutzter Codec lässt sich dann mit `--codec "D:/Models/drama-3/codec.pth"` angeben. Kiku prüft die Dateien per SHA-256.
3. Starte Studio und Bot neu. Lade die Gewichte bei Bedarf unter **Voices → Choose local voice** herunter. Wähle **Voices → Choose local voice → Kiku Wave Pro · S2-Pro → Use**. Teste zunächst einen kurzen Satz über **Speed test**.

| Speicher | S2-Pro lokal | Drama 3 lokal |
|---|---:|---:|
| Modelldateien inklusive Codec | 10,25 GiB | 38,65 GiB |
| Freier Grafikspeicher beim Start | 8 GiB | 9 GiB |
| Freier Arbeitsspeicher beim Start | 10 GiB | 10 GiB |
| Anteil des RAM für ausgelagerte Gewichte | 2,82 GiB für 15 Schichten | Bis zu 4,5 GiB für Experten |
| Laufende Last | Pro Schritt etwa 2,82 GiB vom RAM zur GPU | Bei Bedarf weitere Experten von der SSD |

Die Startwerte gelten für die Stimme allein. Spracherkennung, Dialog und andere Apps benötigen zusätzlichen Speicher. S2-Pro führt alle 36 Hauptschichten und vier schnellen Schichten aus. Der Generator nutzt FP16, der Audiodecoder BF16. Kiku gibt den fertigen Clip aus. Referenzstimmen, Voice Design und Streaming sind in dieser lokalen Variante deaktiviert. Ohne Endsignal verwirft Kiku den Clip.

## Fish Audio Drama 3

**Built with Fish Audio** · [Modell und Lizenz](https://huggingface.co/fishaudio/drama-3/blob/78e5ab79e49aa9a25abe8799eff2c4d73a1c3216/LICENSE) · [Einrichtung auf Englisch](docs/STUDIO.md#local-drama-3)

Ab v0.22.0 findest du die lokale Variante unter **Voices → Choose local voice → Kiku Echo Studio · Drama 3**. Die Option **Fish Audio API** sendet Text an den Anbieter. Für die lokale Variante brauchst du keinen API-Schlüssel. Die aktuelle Stimme bleibt aktiv, bis du ausdrücklich eine andere auswählst oder mit ihr einen Test startest.

**SSD-Offloading** lädt die ausgewählten Experten während der Synthese nach. Bei vier aufgezeichneten englischen und deutschen Modellläufen ergab die Simulation mit Kikus echter Cache-Logik etwa **17–44 GiB angeforderte Daten je Clip**. Die Clips dauerten 0,98–3,48 Sekunden. Pro Clip startete der 4,5-GiB-Cache leer. Windows kann einen Teil der Anfragen aus dem Arbeitsspeicher bedienen. Bei kleinerem Cache können mehr Daten anfallen. Die Angaben beschreiben Lesevolumen und verursachen keinen entsprechend höheren Platzbedarf.

- **Voraussetzungen** sind CUDA mit FP8-Unterstützung ab SM 8.9, Triton, etwa 9 GiB freier Grafikspeicher und mindestens 10 GiB freier Arbeitsspeicher beim Start. Plane eine schnelle SSD ein. ASR, Dialogmodell und andere Apps brauchen zusätzlich Speicher. Bei knappem VRAM kannst du unter **Loaded models** ungenutzte Modelle entladen.
- **Modelldateien** lädt **Voices → Choose local voice → Kiku Echo Studio · Drama 3** auf Wunsch von Hugging Face. Der Download umfasst 41,5 GB. Ein vorhandener Ordner lässt sich mit `--weights` einbinden. Dabei prüft Kiku die Dateien per SHA-256 und liest sie direkt vom bisherigen Laufwerk. Das dauert beim Einrichten einen Moment.
- **Laufzeit** und Gewichte werden getrennt eingerichtet. Folge der [Anleitung für Fish Speech](docs/STUDIO.md#local-drama-3). Nach der Konfiguration Studio und Bot neu starten. **Use** wählt die lokale Stimme aus. **Speed test** prüft die Stimme allein und **Test Center** die gesamte Kaskade.
- **Grenzen** der experimentellen Ausgabe sind kurze Texte auf Englisch oder Deutsch und höchstens 256 Audioframes pro Anfrage. Bei fehlendem Satzende wird der Clip verworfen. Referenzaufnahmen, Voice Design und Live-Streaming sind für diese lokale Integration deaktiviert. Ohne Referenz kann sich die Stimme zwischen Anfragen ändern. Auf der getesteten RTX 5070 ist die Synthese langsamer als die Wiedergabe. VoxCPM2 bleibt die Voreinstellung.

### Zweite SSD für Drama 3

Unter **Voices → SSD offloading** fragt Kiku bei einer geeigneten zweiten SSD nach deiner Zustimmung. **Not now** lässt die bisherige Auswahl bestehen. Mit **Check SSDs** suchst du erneut. Eine zusätzliche Partition auf derselben SSD reicht nicht. Plane mindestens 23 GiB freien Platz ein.

**Create cache on** legt auf dem gewählten Laufwerk rund 20 GiB geprüfte Gewichtsdaten an. Starte die Vorbereitung außerhalb eines Anrufs und lass Studio geöffnet. Erst **Split reads** nutzt beide SSDs. **Model drive** schaltet zurück und behält die Datei. Die Geschwindigkeit hängt vom System ab. Der [Leitfaden](docs/STUDIO.md#optional-ssd-cache) erklärt das Entfernen und die experimentelle Verteilung auf drei Laufwerke.

Bei **Conversation** und **Brain building** speichert Kiku **Share if verified** getrennt pro lokaler Fish-Stimme. Die getesteten Checkpoints bestanden die [Textprüfungen](docs/STUDIO.md#fish-text-compatibility) nicht. Die eingestellten Textmodelle bleiben für beide Rollen zuständig. Für S2-Pro gilt weiterhin RAM-Offloading.

## Gesprächskontext und Brain

Bei „Wo wohne ich?“ berücksichtigt Cascade die Angaben der fragenden Person. Auch wenn mehrere Leute denselben Anzeigenamen haben, bleiben ihre Beiträge getrennt. Bei eindeutigen Folgefragen kann Kiku für bis zu 20 Sekunden einen Namen aus dem vorherigen Beitrag desselben Sprechers aufgreifen. In einer laufenden Antwort zieht „Kiku, vergiss meine Frage“ die eigene offene Frage zurück. „Kiku, stopp“ bricht die Ausgabe ab. Beide Befehle lassen gespeicherte Erinnerungen unverändert.

„Mira und ich sind ein Paar“ kann einen Vorschlag mit dem Namen Mira ergeben. Kiku ordnet dem Namen kein Discord-Konto zu. Korrekturen können einen älteren Vorschlag im selben Verarbeitungsabschnitt zurückhalten. Bereits freigegebene Einträge bleiben bestehen.

Erkläre einen Begriff im Gespräch, zum Beispiel „Nee, bei uns bedeutet Waffel einfach Feierabend“. Kiku legt belegte Vorschläge unter **Brain → Kiku → Vocabulary → Slang** ab. Insider landen bei der jeweiligen Person unter **Communication → Inside jokes**. Beide Teile müssen im selben Transkript stehen. Öffne **Review suggestion**, prüfe den Originalsatz und wähle **Approve memory** für den späteren Abruf im erlaubten Zuhörerkreis.

## Gesprächsmodell per API

Kiku erkennt unterstützte Windows-Installationen von OpenCode, OpenCode Dev und OpenCode Rune. Öffne **OpenCode** in der Modellauswahl. Die Liste zeigt Installation, Anbieter und Modell. Unter **Thinking** stehen die vom Modell angebotenen Stufen zur Wahl. **Auto** überlässt die Auswahl dem Anbieter. **Off** erscheint nur bei einer passenden Variante. Der gewählte Anbieter kann Sprachtexte verarbeiten und Kosten berechnen. [Einrichtung und Grenzen](docs/STUDIO.md#opencode)

Unter **Models → API models** kannst du außerhalb eines Anrufs **9Router**, **OpenRouter** oder **OpenCode** wählen und die Liste eingrenzen. **Test latency** sendet je Treffer eine kurze Testanfrage, auch auf weiteren Seiten. Dabei können Kosten entstehen. Die Liste zeigt die Zeit bis zum ersten Text und sortiert nach der gesamten Antwortzeit. **Stop test** bricht den Test ab. Die Modellzuordnung bleibt erhalten.

Im Discord-Gruppenanruf erhält eine langsame API-Antwort kurz Vorrang. **Next queued** zeigt die neueste wartende Rückfrage. Mit „Kiku, stopp“ brichst du ab. Die Brain-Anzeige unterscheidet laufende Prüfungen und Vorschläge zur Freigabe. Bereits gespeicherte Texte können nach dem Auflegen noch geprüft werden.

Unter **Models → By task → Brain builder** oder **Discord tools** kannst du mit **Choose model** für jede Aufgabe ein eigenes Modell aus 9Router, OpenRouter, OpenCode oder **Installed** auswählen. **Use Conversation** übernimmt wieder das Gesprächsmodell. Die Auswahl der Stimme bleibt erhalten. Jedes separat zugeordnete lokale Textmodell startet bei Bedarf auf der CPU und benötigt zusätzlichen Arbeitsspeicher. Bei einer API gehen freigegebene Gesprächsausschnitte an den jeweiligen Anbieter.

Unter **Models → By task** wählst du zuerst **Conversation**, **Brain builder** oder **Discord tools**. Im Reiter **API models** ist dann genau diese Aufgabe vorausgewählt. Wähle ein Modell von 9Router, OpenRouter oder OpenCode und schalte weitere Aufgaben bei Bedarf auf **Apply**. Aufgaben mit **Keep** behalten ihr bisheriges Modell. Mit **Models → By task → Conversation → Use local replies** wechselst du für Antworten zurück zum lokalen Modell.

Der Anbieter erhält Gesprächsinhalte, Namen und relevante Erinnerungen. Das gilt auch für das Testtranskript im Test Center. Der Brain-Worker und die Stimme bleiben getrennt konfiguriert. Preise, Kontingente und Weiterleitungen hängen vom Anbieter und vom Gateway ab.

## Persönlichkeit

Unter **Personality → Character → Persona prompt** kannst du Stichpunkte direkt mit **Save personality** speichern. **Improve prompt** zeigt daneben das gewählte Gesprächsmodell und erstellt bei Leerlauf einen Vorschlag. **Use suggestion** übernimmt ihn zum Bearbeiten, **Discard** verwirft ihn. Erst beim Speichern ändert sich das Profil.

Für die Überarbeitung verwendet Kiku das ausgewählte Gesprächsmodell. Ein installiertes lokales Modell kann vorübergehend auf der CPU starten. Bei einer API-Auswahl erhält der Anbieter nach dem Klick den Entwurf und die Anweisung zur Überarbeitung. Dabei können Kosten entstehen. Fehlt ein Modell, zeigt Kiku einen Hinweis auf **Models → Conversation**. Die manuelle Eingabe bleibt verfügbar. Der gespeicherte Text gilt als Standard für Mikrofon und Discord. Eigene Vorgaben im Profil einer Person haben Vorrang.

Die Beschreibung einer Discord-Figur ergänzt die Vorgaben. Öffne auf dem betreffenden Server **`/character` → Open saved profile**, wähle das aktive Profil und dann **Profile actions → Edit profile fields → Description**.

## Gesprächsdiagnose

In Discord ist Brain für neue Teilnehmer und bisher unkonfigurierte Gäste automatisch aktiv. Kiku speichert geeignete Transkripte je Sprecher und Server. Informiere alle vor dem Gespräch. `/callstatus memory:false` stoppt die Speicherung für die eigene Person. `/callstatus memory:true` aktiviert sie wieder. Bestehende Sperren bleiben wirksam. Die separate Gesprächsdiagnose behält ihre eigene Einstellung.

Bei **Local microphone** gilt die unter **Settings → Connection → Target user** gespeicherte Discord-ID ab dem nächsten Anruf für alle Stimmen am Mikrofon. Ohne ID bleibt das Profil lokal. Die Speicherfreigabe eines Serverprofils lässt sich persönlich über `/callstatus` prüfen und mit `/callstatus memory:true` oder `memory:false` ändern. Für private Profile gibt es **Local microphone memory**. Bestehende Einträge werden nicht verschoben.

Unter **Settings → Debug** kannst du für Discord-Gespräche mit Cascade die erkannten Sätze, Antworttexte und den Beginn der Wiedergabe lokal protokollieren. Die Funktion ist standardmäßig aus. Gäste entscheiden mit `/callstatus debug:true` und `/callstatus debug:false` selbst über ihre Teilnahme. Rohaufnahmen werden nicht gespeichert. [Details zur Aufbewahrung](docs/STUDIO.md#channel-debugging)

## Sprachsynthese über eine API

Für **Cascade** kannst du Fish Audio, ElevenLabs oder OpenRouter wählen. Die Stimme braucht dann weder einen lokalen TTS-Download noch eigene GPU-Kapazität. Die Spracherkennung und das Dialogmodell laufen weiterhin mit deinen bisherigen Einstellungen.

1. Öffne **Settings → API keys**, füge deinen Schlüssel bei Fish Audio, ElevenLabs oder OpenRouter ein und wähle **Save key**. Studio speichert ihn lokal im Klartext in der `.env`. **Saved** bestätigt nur das Speichern. Der Anbieter prüft den Schlüssel beim Abruf der Liste oder bei einer Sprachanfrage.
2. Öffne **Voices** und wähle **Fish Audio API**, **ElevenLabs API** oder **OpenRouter API**. OpenRouter aktualisiert den Katalog beim Öffnen. **Free only** zeigt kostenlose Varianten. Bei Fish Audio über OpenRouter ist die Stimm-ID optional, wenn keine Stimmenliste vorliegt. Reine Batch-Modelle sind für Live-Anrufe gesperrt. Kiku lädt beim ersten Öffnen die Stimmen und speichert die Liste lokal. Bei OpenRouter kannst du die Liste auch ohne Schlüssel über **Fetch models** aktualisieren. **Lowest cost** und **Highest cost** sortieren nach den geschätzten Kosten in USD pro Beispielminute (900 Zeichen, 225 Eingabe- und 1.500 Ausgabetokens oder 60 Sekunden Audio). Unbekannte Preise stehen jeweils am Ende. Für die anderen Anbieter gibt es **Fetch**. Mit **Preview** und **Stop** kannst du außerhalb eines Calls bis zu acht Sekunden einer vorhandenen Hörprobe von Fish Audio oder ElevenLabs anhören. Kiku erzeugt dafür keine neue Sprache. Wähle das Sprachmodell und klicke auf eine Stimme, die du verwenden darfst. Kiku trägt die ID ein. Bei Fehlern oder leerer Audioausgabe erscheint ein Hinweis. Für Fish Audio ist das die `reference_id`, für ElevenLabs die `voice_id`.
3. **Use API voice** aktiviert die Auswahl. Unter **Test Center → Voice speed test** lässt sich die Laufzeit messen. Über **Choose local voice → Use** wechselst du zurück. Auch **Use next call** im lokalen Modellvergleich ersetzt die aktive API-Stimme.

Der Anbieter erhält den zu sprechenden Text mit allen darin enthaltenen Erinnerungen. Das gilt auch für gesprochene Hinweise und Testantworten. Dabei können Kosten entstehen. Die TTS-Anbindung lädt keine Mikrofonaufnahmen oder lokalen Referenzdateien hoch. [Modelle und Konfiguration](docs/STUDIO.md#speech-apis)

## Qwen3.5 4B Abliterated

Unter **Models → Conversation → All models → Qwen3.5 4B** gibt es **Abliterated · Q6_K** als eigenen Download mit 3,46 GB. [Die Community-Variante von Huihui und mradermacher](control/docs/MODELS.md#qwen35-4b-abliterated) hat eine eigene Bewertung. Erst **Use** wechselt das Dialogmodell. Standard Q6_K und Heretic Q8_0 bleiben erhalten.

## Dialogmodelle vergleichen

Unter **Models → Conversation → ↓ Kiku rating** kannst du einzelne Varianten nach Gesamtwertung oder nach Sprecherzuordnung, Korrekturen, Fakten und Dialogführung sortieren. Pro Variante wurden zwölf Antworten in vier englischen Gruppengesprächen bewertet. **Unrated** kennzeichnet ungetestete Varianten. Die Bewertung bezieht sich auf den Antworttext. Stimmqualität, Geschwindigkeit und Brain fließen nicht in die Wertung ein. [Ablauf und Ergebnisse](docs/CONVERSATION-RATING.md)

## Kleine Dialogmodelle

Unter **Models → Conversation → 1–3B** findest du LFM3, MiniCPM5, Ministral 3 und Granite 4.2. Wähle auf der Karte die gewünschte Variante und danach den Download-Pfeil. Erst **Use** aktiviert das installierte Modell. Bei Ministral stehen neben den beiden Originalen in Q4 und Q8 auch Unsloth und Abliterated zur Auswahl. [Alle Varianten und Größen](control/docs/MODELS.md#small-conversation-models)

## LFM3 1.7B für Conversation

Unter **Models → Conversation → All models** stehen drei eigene Downloads bereit. **Original** von LiquidAI und **Abliterated** von Vortecks benötigen jeweils 1,43 GB. **Uncensored** von AtomicChat benötigt 1,59 GB. Wähle eine Variante aus und klicke nach dem Download auf **Use**. Unter dem Filter **Mixture of Experts** ist LFM3 ausgeblendet. [Quellen und Speicherbedarf](control/docs/MODELS.md#lfm3-17b-for-conversation)

## Mixture of Experts für Conversation

Unter **Models → Conversation → Mixture of Experts** stehen fünf Modellfamilien mit je drei GGUF-Varianten bereit. Zuerst **Original**, **Unsloth** oder **Abliterated** wählen, dann den Download-Pfeil und nach der Installation **Use** drücken. Die Stimme bleibt unabhängig auswählbar.

Für 12 GiB VRAM sind Granite 4.0 H Tiny und LFM2.5 8B die kleinsten Optionen. Bei den drei größeren Familien verwendet **Auto** die CPU und benötigt entsprechend viel Arbeitsspeicher. [Dateigrößen, Quellen und Schätzverfahren](control/docs/MODELS.md#mixture-of-experts-for-conversation)

## Modelle vergleichen

Öffne **Models → Compare setups** und wähle **Balanced**, **Fast replies**, **Voice quality** oder **Gaming**. Beim ersten Vergleich bleibt eine installierte GPU-Stimme wie VoxCPM2 angeheftet, sofern du keine andere Komponente festgelegt hast. **Unpin** löst diese Auswahl. Unter **Filters** kannst du mit **Both** eine Stimme verlangen, die Voice Design und Referenzaufnahmen unterstützt. **Multiple** berücksichtigt mehrere Mikrofone. **Use next call** speichert alle drei Cascade-Modelle gemeinsam und lässt Brain sowie deine Stimmprofile unverändert. Die VRAM-Werte sind Schätzungen. [Details zur Auswahl](control/docs/MODELS.md#compare-setups)

## Start und Auswahl

Ab v0.28.0 öffnest du **Kiku Studio** über das Windows-Startmenü. Die App prüft beim Start und stündlich, ob ein stabiles GitHub-Release verfügbar ist. Unter **Settings → Runtime → Studio updates** kannst du selbst prüfen. **Update now** bereitet den Build vor. **Restart and install** installiert ihn nach dem Gespräch. Deine heruntergeladenen Modelle bleiben erhalten. [Einrichtung und Voraussetzungen](control/docs/UI.md#studio-updates)

Falls der Bot in v0.15.0 oder v0.16.0 beim Laden der lokalen Stimmen mit `existingTts is not defined` abbricht, beende laufende Calls und schließe Studio. Aktualisiere auf mindestens v0.16.1 und starte `KIKU-CONTROL.cmd` erneut. Token und Stimmen bleiben erhalten.

Ab v0.26.0 ist **Call → Local microphone** ohne Bot-Token vorausgewählt. Starte `KIKU-CONTROL.cmd` und wähle beim ersten Mal **Use microphone**. Wähle das Mikrofon und unter **Playback device** das Ausgabegerät aus. Klicke auf **Start conversation**. **Leave call** schließt den Eingang. Kiku nutzt Cascade und ein eigenes Gesprächsprofil. Die beiden Pegel zeigen Eingang und Ausgabe getrennt an. Nutze Kopfhörer gegen Echo. Externe Dialog- und Sprachdienste bleiben aktiv, falls du sie konfiguriert hast.

Mit gespeichertem Token kann Studio den Discord-Bot automatisch starten. Unter **Settings → Connection → Discord bot** kannst du das Token ändern und **Start with Studio** ausschalten. Bei genau einem Server erkennt Kiku die Server-ID automatisch. Die lokale `.env` enthält das Token im Klartext und muss privat bleiben.

Für den separaten Betrieb mit Konsolenausgabe gibt es weiterhin `START.cmd`. Beide Startwege unterstützen dieselben Modelle. Wähle unter **Models** die gewünschte Variante. Haru-4B ist als Q6_K verfügbar. Die bisherigen Haru-Auswahlen Q4, Q5, Q8 und PyTorch werden beim Laden auf Q6_K abgebildet.

1. Beim Bot-Start wird bei Bedarf auch der lokale Brain-Dienst gestartet, wenn die vorhandene SQLite-Datenbank bereits migriert wurde. Ein fehlender oder nicht migrierter Datenbestand wird dabei nicht automatisch migriert.
2. In **Models** können unterstützte Modelle einzeln heruntergeladen, ausgewählt und gemessen werden. Ein Wechsel zu einem Dialogmodell entlädt das aktive Duplexmodell; beim Wechsel zu einem Duplexmodell wird der von der App gestartete Dialogprozess beendet. Fremde Prozesse werden nicht beendet.
3. Ab v0.13.0 lädt eine Neuinstallation für **Kiku Nerve** drei Modelle mit zusammen rund 9,9 GB. Nemotron 3.5 ASR Streaming 0.6B (native) hört zu, Qwen3 0.6B FP32 antwortet im Modus Auto auf der CPU und VoxCPM2 spricht über CUDA. Brain bleibt separat. Für mehrere Mikrofone wähle Parakeet v3. Gespeicherte Auswahlen bleiben bei Updates erhalten. [Installation und Modellwechsel](control/docs/MODELS.md#kiku-nerve-and-upgrades)
4. Unter **Voices** kannst du mit demselben VoxCPM2-Modell zwischen **Voice Design** und **Reference audio** wechseln. Wähle eine gespeicherte Beschreibung oder eine Aufnahme von 1 bis 30 Sekunden, die du verwenden darfst. VoxCPM2 braucht dafür kein Transkript.
5. Für neue Erinnerungen in Duplex-Calls unter **Settings → Voice → Full-duplex memory** die zusätzliche lokale Transkription einschalten. Das persönliche Auto-Memory bleibt eine separate Einstellung und ist standardmäßig aus. Ohne Sidechannel kann der Duplex-Pfad vorhandenen freigegebenen Kontext beim Callstart lesen, aber keine neuen Transkripte erzeugen.

Über **Add reference audio** kannst du unter anderem WAV, MP3, FLAC, M4A, AAC, Ogg, Opus, AIFF, WMA, CAF, WavPack und reine Audioaufnahmen in MP4 oder WebM importieren. Verwende eine einzelne Tonspur ohne Video mit maximal 20 MB. Kiku prüft die Aufnahme mit FFprobe und speichert über FFmpeg eine lokale Mono-WAV-Kopie mit der Abtastrate des gewählten Modells. Die Dateiendung spielt dabei keine Rolle. Die Originaldatei bleibt unverändert. Qwen3-TTS Base und ZipVoice brauchen den genauen Wortlaut der Aufnahme. Chatterbox Turbo braucht mehr als 5 und höchstens 30 Sekunden. Für separate Discord-Sprachprofile gelten 3 bis 180 Sekunden. [Formate und Modellanforderungen](control/docs/TTS.md#reference-recordings)

Unter **Settings → Runtime → Dialog Runtime** lassen sich Auto, CPU, CUDA oder Vulkan für den lokalen Dialogprozess wählen. Das CPU-Profil verwendet zwei Threads für die Ausgabe und vier für die Prompt-Verarbeitung. **22 layers** und **26 layers** verlagern die übrigen Schichten auf die CPU. Die Auswahl gilt beim nächsten Laden. [Einrichtung und Speicherabschätzung](control/docs/MODELS.md#dialog-gpu-offload)

Mit **CUDA** und **26 layers** lässt sich bei **Qwen3.5 4B Q6_K** die
Mehrtoken-Vorhersage des lokalen Dialogmodells testen. [Einrichtung](control/docs/MODELS.md#experimental-q6-multi-token-prediction)

## Aktuell angebundene Modelle

Für deutsche Solo-Cascade-Anrufe gibt es ein optionales CPU-Profil mit
Cohere Transcribe 2 Nano und Parakeet v3 als Fallback. Die Modelle für
den Offline-Sprachtest wählst du weiterhin separat. [Einrichtung](control/docs/ASR-SIDECHANNEL.md#experimental-cohere-nano-profile)

Mit **Qwen3.5 4B Q6_K** kann Cascade den Dialog bei kurzen Sprechpausen
vorbereiten. Die experimentelle Option nutzt lokale Modelle und das
Cohere-Profil. [Dialogentwurf aktivieren](control/docs/ASR-SIDECHANNEL.md#experimental-local-dialogue-draft)

- Die native Nemotron-Variante erzeugt während des Sprechens Zwischenergebnisse. Kiku kann damit im Einzelgespräch die erste Antwort vorbereiten. Für Parakeet TDT 0.6B v3 stehen unter **Models → Speech recognition** die Varianten Q8_0 (668 MB) und F16 (1,26 GB) zur Wahl. Beide verwenden speech.cpp auf der CPU, ebenso wie Nemotron 3.5 ASR 0.6B und Qwen3-ASR 0.6B oder 1.7B in Q8.
- Für den Dialog bietet Kiku neben Qwen3 0.6B FP32 auch Qwen3.5 4B Q6_K / Q8_0, Qwen3.5 9B Q4_K_M, Qwen3 4B Instruct 2507, Gemma 3 4B IT, Ministral 3 3B Instruct und Qwen3.5 4B Heretic über llama.cpp an. Die Ergebnisse variieren je nach Modell und Backend.
- Brain: Qwen3.5 2B Q6_K / Q8_0, Qwen3.5 0.8B, Qwen3 1.7B und 0.6B, Gemma 3 1B IT und SmolLM3 3B via llama.cpp und CPU. Nur Qwen3.5 2B Q6 wurde bisher mit echten Gewichten getestet. Der Brain-Dienst verarbeitet neue Transkripte zeitversetzt und speichert Vorschläge zunächst zur Prüfung.
- Neben VoxCPM2 stehen Qwen3-TTS Base 0.6B / 1.7B (Referenzaufnahme plus Transkript), lokale Piper-Stimmen, ZipVoice und MOSS zur Wahl, sofern deren jeweilige Dateien und Laufzeiten installiert sind. Qwen unterstützt laut [offiziellem Modellprojekt](https://github.com/QwenLM/Qwen3-TTS) mehrere Sprachen; die aktuelle App-Auswahl umfasst unter anderem Deutsch und Englisch. Die vorhandene deutsche Piper-Stimme Thorsten und englische Piper-Stimmen sind separat auswählbar. Eine explizit eingestellte Sprache muss zur Stimme passen; bei Auto hängt die Ausgabe von der gewählten Stimme ab. Qwen bevorzugt die GPU und fällt bei zu wenig freiem VRAM auf CPU zurück. Die deutsche Piper-Ausgabe wurde isoliert mit synthetischem Text geprüft; die mehrsprachige Qwen-Laufzeit und ein Discord-Call wurden für diese Änderung noch nicht real getestet.
- Die persistenten Python-TTS-Worker behalten bei einer Unterbrechung ihren Prozess: Die abgebrochene Anfrage wird verworfen und vor der nächsten Anfrage zu Ende gelesen. Das Verhalten ist mit simulierten Antworten und isoliert mit dem echten ZipVoice-CPU-Worker sowie einer synthetischen Referenz geprüft. Auch Piper verwendet standardmäßig einen persistenten Worker; die CLI bleibt als Ersatz verfügbar. Zwei synthetische deutsche Sätze wurden mit demselben echten Piper-Prozess erzeugt. Die Latenz im Discord-Call wurde noch nicht gemessen.
- Referenzbasierte Stimmen können zuerst ausgewählt werden. Bis eine passende Referenz (bei ZipVoice und Qwen Base zusätzlich deren exaktes Transkript) hinterlegt ist, ist keine Sprachausgabe möglich. Qwen VoiceDesign benötigt stattdessen eine Stimmbeschreibung.
- Embedding: Multilingual E5 Small auf der CPU. Mit einem geprüften lokalen Export nutzt Kiku ONNX Runtime und hält Passage-Vektoren im Arbeitsspeicher. Beim Nachschlagen prüft Brain erneut, welche Einträge für die Zuhörer freigegeben sind. E5 bewertet bis zu 50 aktive Einträge und bevorzugt unterschiedliche Inhalte bei der Trefferauswahl. Bei eindeutigen Fragen zu bekannten Begriffen kann Kiku die Erklärung direkt aus den freigegebenen Einträgen auswählen. Startet der Worker noch, fällt er aus oder braucht die Sortierung länger als 350 ms, übernimmt die freigegebene Textsuche. [Einrichtung und Messwerte](control/docs/TEST_STUDIO.md)
- Duplex: Haru-4B Q6_K über speech.cpp und Vulkan sowie PersonaPlex, Moshika und Moshiko über moshi.cpp. PersonaPlex kann beim Start einen kurzen Charakter- und autorisierten Erinnerungskontext übernehmen. Moshika und Moshiko unterstützen in Kiku keine Charakterprompts.

### Autonomy ab v0.16.0

Ab v0.21.0 kann Kiku über [Conversation tools](control/docs/AUTONOMY.md#conversation-tools) in einer Gesprächspause selbst eine passende Aktion auswählen. Aktiviere **Events**, lass alle im Call „Kiku events on“ sagen und wähle **Cascade voice** und zunächst **Preview only**. Für Umfragen brauchst du in **AI Actions** die Schalter **Discord actions**, **Voice requests**, **Natural requests** und **Discord polls**. Prüfe **Request access**. Erst **Automatic** mit **Publish polls** lässt Kiku die Abstimmung selbst posten. **Context moderation** wird separat freigegeben.

Die Auswahl nutzt das konfigurierte Textmodell mit strukturierter JSON-Ausgabe. Es erhält bis zu acht kurze Beiträge aus höchstens einer Minute sowie Hinweise zu Freundschaft, Neckereien und optional zur Stimmung. Das gilt auch bei externen Anbietern. Der zusätzliche Puffer liegt im Arbeitsspeicher. Gesprächsverlauf und Brain haben eigene Einstellungen. Ein isolierter CPU-Test mit Qwen3 0.6B und simuliertem Discord prüfte sieben Gesprächsverläufe. Spracherkennung und echte Discord-Aktionen waren dabei nicht Teil des Tests.

Unter **Companion → Autonomy** wählst du den Server und aktivierst **Enable Autonomy**. In Cascade entscheidet Kiku nach dem erkannten Satz, ob sie antwortet. **Balanced** berücksichtigt Anreden, Fragen, kurze Bestätigungen und den Abstand zum letzten Beitrag. Für spontane Einwürfe brauchen alle Zuhörer **Events** und die Zustimmung über „Kiku Events an“. Ohne eigene Startzeilen kann das konfigurierte Textmodell die letzte freigegebene Bemerkung erhalten. Die Haru-Duplex-Pipeline steuert ihre Antworten selbst.

Unter **Moderation recovery** kannst du eigene Server-Mutes, Server-Deafens und Moves für Funny, Serious oder beide zeitlich begrenzen. Aktiviere die gewünschten Timer und klicke **Save**. Die Rücknahme läuft unabhängig vom Anruf. Nach einem Neustart braucht sie **View Audit Log** und einen eindeutigen Nachweis. Bei geänderten Rechten, Kanalwechsel oder unklarer Zuordnung prüfst du den Status selbst in Discord. [Anleitung und Vorschau](control/docs/AUTONOMY.md)

Im Cascade-Modus richtet sich der Ton je Antwort nach dem Freundschaftsstatus der sprechenden Person. Der Status und die persönliche Einstellung für Neckereien gelten auf allen Servern derselben Kiku-Installation. Private Erinnerungen und Moderationsregeln bleiben serverbezogen.

Haru und PersonaPlex übernehmen den Ton beim Start eines Einzelgesprächs. Nach einer Änderung in `/personality bond` ist dafür ein neuer Duplex-Anruf nötig. In Duplex-Gruppen bleibt persönliches Necken aus. Der Wortlaut hängt vom Modell ab. Die Prüfung vor einer Funny-Aktion greift sofort und läuft unabhängig vom Sprachmodell. Discord-Aktionen benötigen in beiden Modi eine aktive Transkription.

In der Seitenleiste von Studio findest du **Discord → Moderation** direkt unter **Call**. Unter **Rules** kannst du Funny und Serious einzeln einschalten. **Serious → Points** zählt Treffer erst im fertigen Transkript und speichert Strafpunkte pro Person und Server. Zitate und Fehler der Spracherkennung können ebenfalls einen Treffer auslösen. Probiere die Regeln mit **Preview only** aus. Dabei zählt Kiku getrennte Testpunkte. **Safety** hat eine eigene Vorschau für Wiederholungen, Lautstärke und Überschneidungen. Diese Signale vergeben keine Strafpunkte. [Regeln, Rechte und Grenzen](control/docs/UI.md#voice-moderation)

Wählst du unter **Discord → Moderation → Rules** einen Server aus, öffnet sich die Rechteübersicht. Über **Check permissions** kannst du sie erneut öffnen. Bei einem Kanalwechsel berücksichtigt Kiku den Quell- und Zielkanal. Bei fehlenden, eingeschränkten oder unbekannten Rechten erscheint ein Hinweis für die betreffende Aktion. **Refresh** fragt die Rollen des Bots erneut ab. Die Live-Prüfung berücksichtigt zusätzlich die konkrete Person und ihre Rolle. [Vorschau der Rechteprüfung](docs/media/kiku-moderation-permissions.png)

### Discord-Integrationen ab v0.11.0

- Ab v0.18.1 sind die Beispiele und Vorgaben in Studio auf Englisch. In **Relationships**, **Gaming** und **Events** lässt sich **Reply language** jeweils auf **German** stellen. Gespeicherte Auslöser, Warntexte und Sprachwahlen bleiben erhalten. Für neue Server kannst du eigene deutsche Auslöser in **Moderation → Rules** und **Soundboard** eintragen.

- Ab v0.18.0 erlaubt **Discord → AI Actions → Natural requests** die freie Formulierung für einzeln aktivierte Aktionen. Wähle **Chat mentions** oder **Voice requests** und speichere pro Server. Das konfigurierte Textmodell muss strukturierte JSON-Ausgaben unterstützen. Kiku sendet dem Modell die aktuelle Anfrage ohne Brain-Verlauf. Prüfe den Vorschlag vor **Confirm**. Die Listen für Umfragen und Spitznamen sind optional. Beispiel für eine Auslosung ist `@Kiku such mir per Nickname Roulette einen Namen aus Fuchs, Hase und Bär aus.`

- Ab v0.17.0 kannst du auf dem Server für Slash-Befehle unter **Discord → AI Actions** die Schalter **Discord actions**, **Chat mentions** und **Join call** aktivieren. Prüfe **Request access** und speichere. Geh in einen Sprachkanal, wähle im Chat die echte Bot-Erwähnung aus und schreibe `@Kiku komm in den Call`. Bestätige mit **Confirm**. Die Erkennung braucht kein geladenes Chatmodell. Für den Anruf gilt derselbe Ablauf wie bei `/join`.

- Für Chat-Antworten, Rückblicke und die optionale Erkennung von Umfrageoptionen nutzt Kiku das geladene Textmodell am Dialog-Endpunkt. Diese Anfragen enthalten keinen persönlichen Brain-Verlauf. Bei einem extern konfigurierten Dienst gehen die Eingaben an diesen Dienst. Der SOV-Omni-Audiopfad unterstützt diese Textanfragen hier nicht.
- Vorlesen, gesprochene Rückblicke, Insider und spontane Beiträge verwenden die aktive Cascade-Stimme. Sie brauchen einen laufenden Anruf und freie Sprachausgabe. Ein Sprecherwechsel kann die Ausgabe abbrechen. Die nativen Discord-Sounds brauchen kein TTS-Modell. Befehle per Sprache erfordern eine fertige Transkription. In Duplex verarbeitet das Sprachmodell den Ton unabhängig davon weiter.
- Für Bilder ist optional ein separat gestartetes, lokal erreichbares [Bildmodell](control/docs/DISCORD-VISION.md) nötig. Kiku sieht nur angeforderte Anhänge oder ein frisch exportiertes Einzelbild des Operators. Ein Discord-Livestream wird nicht ausgelesen.

Die neuen Wege wurden mit simuliertem Discord, lokalen Testdaten, synthetischen Audiodaten und simulierten Modellantworten geprüft. Ein echter Anruf, Live-Bildanalyse und Ausgaben über Discord wurden für dieses Update nicht getestet. [Einrichtung und Befehle](control/docs/DISCORD.md)

Nicht alle weiteren in der Wunschliste genannten Modelle besitzen bereits Adapter. Modelle ohne integrierte Runtime werden nicht als lauffähig ausgegeben. Vorhandene Gewichte bleiben erhalten. Downloads verwenden feste Revisionen und prüfen für große Dateien die veröffentlichte SHA-256-Prüfsumme.

### Moshiko 7B

Unter **Models → Speech to speech** lädt der Download-Pfeil bei **Kyutai
Moshiko 7B** die offiziellen BF16-Dateien (15,8 GB). Kiku lädt sie nur auf
Anfrage. Stelle zum Ausführen die Modellsprache auf **Auto** oder **English**.
Beim ersten **Use** erzeugt moshi.cpp einen Q4_K-Cache auf
derselben Festplatte. Plane insgesamt mindestens 21 GB freien Speicher
für die Modelldateien und den Cache ein. Der erste Start kann mehrere
Minuten dauern. Weitere Starts verwenden den Cache. Die Originaldateien
müssen für die Runtime vorhanden bleiben. Kiku schätzt den VRAM-Bedarf auf
rund 8 GiB. Download, Inferenz und Echtzeitbetrieb wurden für diese Integration
nicht ausgeführt. Moshiko spricht Englisch mit fester Stimme.
[Kyutai-Modellkarte](https://huggingface.co/kyutai/moshiko-pytorch-bf16) · [moshi.cpp](https://github.com/Codes4Fun/moshi.cpp) · [Lizenzhinweise](LICENSING.md)

### Salesforce SOV-Omni-1-Mini

Der Download unter **Models → External audio models** speichert das englische
BF16-Modell in `models/external/sov-omni-1-mini` unter dem Kiku-Ordner.
Kiku lädt 62,8 GB. Plane etwa 70 GB freien Speicher für den Download ein.
Salesforce dokumentiert für vLLM eine H100 oder H200 mit 80 GB VRAM.

Starte den Checkpoint auf dem Rechner mit dieser GPU in einem separat
eingerichteten vLLM-Server. Ersetze den Beispielpfad durch den dort erreichbaren
Modellordner. Unter WSL sind Windows-Laufwerke zum Beispiel unter `/mnt/d`
eingehängt. `--trust-remote-code` erlaubt vLLM, den Modellcode aus diesem
Ordner auszuführen.

```bash
vllm serve "/path/to/Kiku/models/external/sov-omni-1-mini" \
  --served-model-name salesforce-sovereign-intelligence/SOV-Omni-1-Mini \
  --host 127.0.0.1 --max-model-len 32768 --trust-remote-code --dtype bfloat16 \
  --enable-auto-tool-choice --tool-call-parser gemma4 --reasoning-parser gemma4
```

Wähle in Kiku **Cascade**, **English**, eine verfügbare englische TTS-Stimme
und ein speech.cpp-ASR-Modell wie Parakeet v3. Setze dann in der lokalen
`.env` die Adresse und starte Kiku neu.

```dotenv
KIKU_SOV_OMNI_URL=http://127.0.0.1:8000
# Optional if vLLM is started with --api-key:
# KIKU_SOV_OMNI_KEY=
```

Kiku verwendet ASR für die Sprechgrenzen und den Textkontext für Brain.
An vLLM sendet es den aktuellen Audioabschnitt im RAM als 16-kHz-Mono-WAV.
Die ausgewählte lokale TTS-Stimme spricht den Antworttext. Abschnitte über
30 Sekunden oder ohne verlässliche Samplegrenzen werden übersprungen.
Der Adapter arbeitet zugweise und verarbeitet Antworttext. Tool-Ausführung
und natives Full-Duplex gehören nicht zu diesem Pfad. Bei einem Server auf
einem anderen Rechner nutze einen lokalen Tunnel zu einem Server, dem du die
Audiodaten und den Gesprächskontext anvertrauen willst. Entferne
`KIKU_SOV_OMNI_URL` und starte Kiku neu, um zum normalen Dialog zurückzukehren.

Die Integration wurde mit synthetischem PCM und simulierten API-Antworten
geprüft. Gewichte, vLLM-Inferenz und Discord-Lauf blieben ungetestet.
[Salesforce-Modellkarte](https://huggingface.co/salesforce-sovereign-intelligence/SOV-Omni-1-Mini) · [Lizenzhinweise](LICENSING.md)
[Salesforce-Modellkarte](https://huggingface.co/salesforce-sovereign-intelligence/SOV-Omni-1-Mini) · [Voice-Agent-Cookbook](https://huggingface.co/salesforce-sovereign-intelligence/SOV-Omni-1-Mini/tree/7afe5258479f60e3a1f00d44070fd8ced82f3bb4/cookbook) · [Lizenzhinweise](LICENSING.md)

## Weitere englische TTS-Optionen

- **Kokoro 82M INT8:** Drei weibliche US-englische Preset-Stimmen (Heart, Bella, Nova) teilen sich dieselben Modellgewichte. Die optionale Ausführung verwendet `sherpa-onnx >= 2.0`, das US-Lexikon und CPU; seit Version 2.0 ignoriert sherpa das frühere eSpeak-Datenverzeichnis. Unbekannte Wörter können deshalb bei der Aussprache problematisch sein. Die Stimmen unterstützen weder Referenzklonen noch Textbeschreibungen. [Modell und Stimmenzuordnung](https://k2-fsa.github.io/sherpa/onnx/tts/pretrained_models/kokoro.html), [konvertierte Gewichte](https://huggingface.co/csukuangfj/kokoro-int8-multi-lang-v1_0).
- **Chatterbox Turbo 350M:** Englisch mit einer eigenen Referenzaufnahme von **mehr als 5 bis höchstens 30 Sekunden**; ein Transkript ist nicht nötig. Das Modell bestimmt den Stimmcharakter aus der Aufnahme. [Offizielles Modell und Laufzeit](https://huggingface.co/ResembleAI/chatterbox-turbo). Die ca. 4 GB VRAM sind eine grobe Schätzung, kein auf diesem PC gemessener Wert. Nicht gleichzeitig geladene Komponenten müssen zusätzlich eingeplant werden.

Diese experimentellen Adapter sind an die lokale App angebunden. Für Kokoro ist das bereits separat installierte `.venv-tts` mit `sherpa-onnx >= 2.0` nötig. Chatterbox benötigt eine eigene `.venv-chatterbox` mit Python 3.11 und `chatterbox-tts`; die offizielle Dokumentation beschreibt die Installation. Das Python-Paket, Torch und ggf. CUDA sind groß und werden **nicht** automatisch beim Anzeigen der Modellkarte installiert. In der Modellbibliothek zeigt „Runtime missing“, wenn die jeweilige Laufzeit fehlt. Bei einem ausdrücklichen Download werden ausschließlich die dort gelisteten, versionsgebundenen Gewichte geholt; Referenzen werden lokal gespeichert. Die neuen Gewichte wurden nicht heruntergeladen, und weder eine echte Synthese noch Laufzeit oder Qualität wurden auf diesem PC verifiziert. Die Protokolle wurden mit simulierten Workern getestet.

Wer Chatterbox ausprobieren möchte, kann die separate Runtime anschließend manuell einrichten (Python 3.11 und Internet erforderlich):

```powershell
py -3.11 -m venv .venv-chatterbox
.\.venv-chatterbox\Scripts\python.exe -m pip install chatterbox-tts==0.1.7
```

Das Paket installiert eigene große Abhängigkeiten; ob PyTorch auf der lokalen GPU läuft, hängt von der installierten Torch-/CUDA-Kombination ab. Eine Windows-Installation oder GPU-Synthese wurde hier nicht überprüft.

## Parakeet für mehrere Discord-Mikrofone

Unter **Models → By task → Speech recognition** lassen sich drei weitere lokale Modelle wählen. [Parakeet Ultra](https://huggingface.co/moondream/parakeet-ultra) eignet sich für Deutsch und Englisch. [Parakeet RNNT 1.1B](https://huggingface.co/nvidia/parakeet-rnnt-1.1b) und [Multitalker Parakeet](https://huggingface.co/nvidia/multitalker-parakeet-streaming-0.6b-v1) sind hier für Englisch vorgesehen. Multitalker zeigt vorläufige Untertitel während des Sprechens. Alle drei nutzen die getrennten Discord-Audiospuren und laden die Gewichte einmal für bis zu acht Mikrofone. Mehrere Personen vor demselben Mikrofon trennt Kiku dabei nicht.

Bei einer hörbaren Erklärung kann Kiku nach einem kurzen „Ah, okay“, „Verstehe“ oder „Mhm“ an derselben Stelle weitersprechen. Das gilt bei Parakeet auch für Gruppen und bei nativem Nemotron für Einzelgespräche. Kiku wertet ein einzelnes „Ja“, „Nein“ oder „Okay“ weiterhin als möglichen eigenen Beitrag. Ein „Kiku, stopp“ bricht die Antwort ab. Fehlt die Bestätigung nach 1,6 Sekunden oder wechselt der Zuhörerkreis, verwirft Kiku die pausierte Ausgabe. [Ablauf und Grenzen](control/docs/PIPELINES.md#short-listener-responses)

Bei Live-Anrufen prüft Kiku das Parakeet-Signal pro Mikrofon. Gleichförmiges Summen, kurze Rauschimpulse und isolierte Fülllaute können dadurch entfallen, bevor Kiku eine Antwort abbricht. Die Prüfung verwendet keine Sperrliste für Sprachen oder Schriftsysteme. Ein kurzes „Ja“, „Nein“ oder „Stopp“ kann weiterhin durchkommen. Sehr gleichförmig gesprochene Laute können fehlen, und wechselnde Hintergrundgeräusche können weiterhin als Sprache erkannt werden.

Die Laufzeit verwendet die vorhandene Python-Umgebung von Nemotron. Bei Bedarf im Installationsordner `.\setup\install-parakeet.ps1` ausführen. Modellgewichte sind separate Downloads. [Einrichtung, Speicherbedarf und Grenzen](control/docs/MODELS.md#parakeet-for-discord-groups)

## Parakeet Redux (experimentell)

Parakeet Redux 0.6B ist eine ternäre Variante von Moondream. Die verwendete
[TQ1_G128/Q8-GGUF](https://huggingface.co/Nairod785/parakeet-redux-gguf)
belegt etwa 159 MB auf der Festplatte und benötigt die separate, gepinnte
[transcribe.cpp-Laufzeit](https://github.com/NairoDorian/transcribe.cpp/tree/18184bff7cd17ce2f0e35570c08d9139738c6c5b);
das bestehende `speech.cpp` kann diesen speziellen GGUF-Typ nicht laden.

Auf Windows lässt sich der CPU-Worker mit Git, CMake und Visual Studio C++
Build Tools erstellen: `powershell -NoProfile -File setup/install-redux.ps1`.
Das Skript lädt Quellcode, aber keine Modellgewichte. Das Modell wird separat
über die Modellkarte heruntergeladen. Die aktuelle Maschine hat das Modell
mit SHA-256 geprüft; ein echter WAV-Test und ein isolierter Test durch den
24-kHz-Audio-Hub lieferten eine Transkription, und der Test-Worker wurde
bestätigt beendet. Ein echter Discord-Call mit Redux wurde nicht getestet.

Redux verarbeitet feste fünfsekündige Abschnitte mit einfacher Energie-Grenze,
keine native Streaming-ASR und kein Silero-VAD. Audio wird für den Worker im
Arbeitsspeicher auf 16 kHz umgerechnet und nicht auf Platte zwischengespeichert.
Kurze Äußerungen und Wortgrenzen können an Segmentgrenzen beeinträchtigt sein;
Geschwindigkeit und Erkennungsqualität müssen im eigenen Call geprüft werden.

## Messungen

Benchmarks laufen lokal und nur, wenn kein Call oder Preview aktiv ist. Für ASR kannst du eine lokale Aufnahme bis 120 Sekunden verwenden. **Choose test audio** und der ASR-Benchmark unterstützen dieselben Formate wie **Add reference audio**. Kiku wandelt die Aufnahme bei Bedarf vor der Messung in eine temporäre Mono-WAV-Datei mit 16 kHz und 16 Bit um. Wenn `assets/benchmark-english.wav` bereits vorhanden ist, wird diese weiterhin automatisch verwendet; sie ist nicht in jedem Paket enthalten. Alternativ `data/companion-studio/asr-benchmark.json` anlegen und dort den Dateipfad konfigurieren, zum Beispiel:

```json
{ "wavPath": "C:/Users/Example/Music/asr-test.flac" }
```

Ein relativer Pfad beginnt im Kiku-Projektordner. Die App lädt keine Testaufnahme aus dem Internet. Für vergleichbare ASR-Messungen dieselbe Aufnahme verwenden. Die Audiodauer ergibt sich aus den dekodierten Daten. Bei einem Fehler bricht Kiku den Import ab. Qwen-TTS nutzt die ausgewählte eigene Referenz. RTF ist Laufzeit / Dauer des erzeugten bzw. erkannten Audios; ein Wert unter 1 bedeutet schneller als Echtzeit. Eine einzelne Messung garantiert keine Call-Latenz. Kaltstart, freier VRAM und andere Programme beeinflussen die Ergebnisse erheblich.

Falls die isolierte Qwen-Python-Umgebung erneut eingerichtet werden muss: `powershell -ExecutionPolicy Bypass -File setup/install-qwen-tts.ps1`. Diese verwendet Python 3.12 und verändert die vorhandenen Piper-/ONNX-Umgebungen nicht.
