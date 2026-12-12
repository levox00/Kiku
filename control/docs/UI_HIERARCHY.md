# Kiku Studio · Visuelle Hierarchie und Wiedererkennung

> Wer eine wichtige Funktion einmal benutzt hat, soll sie beim nächsten Mal
> wiedererkennen und ihre Wirkung vorhersehen können, auch auf einer anderen Seite.

Diese Richtlinie gilt für neue und überarbeitete Oberflächen in Kiku Studio.
Besonders wichtig ist sie für häufige Aufgaben, für die Orientierung zwischen
Ansichten und für Aktionen, die ein Gespräch beenden, Daten verändern oder die Kamera aktivieren.
Die [Bedienungsanleitung](UI.md) beschreibt den aktuellen Funktionsumfang.

## 1. Was zuerst ins Auge fallen soll

Bestimme für jede Ansicht die wichtigste Aufgabe. Ordne die Elemente danach,
welche Frage sie für den Nutzer beantworten.

| Priorität | Frage | Gestaltung |
| --- | --- | --- |
| 1 · Hauptaufgabe | Was mache ich hier gerade? | Gib dem Arbeitsinhalt die größte zusammenhängende Fläche. Hebe pro zusammengehöriger Gruppe höchstens eine Aktion hervor. |
| 2 · Zustand und Steuerung | Was passiert gerade und was kann ich ändern? | Platziere Status und häufige Aktionen direkt am betroffenen Inhalt. Halte ihre Reihenfolge stabil. |
| 3 · Details | Was brauche ich nur gelegentlich? | Verschiebe Erklärungen, Diagnosen und seltene Optionen in den Inspektor, ein Menü oder die Einstellungen. |

Die **Anrufansicht** gehört ausschließlich in den Inhaltsbereich
von **Kiku Waifu**. Wer bei Anrufbeginn in **Brain** arbeitet, bleibt dort.
Seitenleiste, Kopfzeile und Fenstersteuerung behalten ihren Platz.
Im Tab steht das Live-Modell im Mittelpunkt. Der deckende Hintergrund greift
die Akzentfarbe auf. Feine Linien bleiben am Rand, damit das Gesicht auch bei
Mausbewegungen gut erkennbar ist. Oben zeigt eine kleine Anzeige,
ob Kiku spricht. Unten stehen **Controls** als hervorgehobener Rückweg und
die Wahl des Bildausschnitts. **Leave call** bleibt in der Kopfzeile.

## 2. Welche Merkmale gleich bleiben

Verwende für dieselbe Funktion denselben Namen, dasselbe Symbol und dieselbe
Bedienlogik. Behalte innerhalb vergleichbarer Ansichten auch die Position bei.
Wenn Platz fehlt, bewahre Symbol, Reihenfolge und zugängliche Beschriftung.

| Wichtige Funktion | Wiedererkennbares Merkmal | Erwartetes Verhalten |
| --- | --- | --- |
| Navigation | Seitenleiste und Seitentitel teilen sich ein Symbol. Eine senkrechte Linie markiert die aktive Seite, ein Unterstrich den aktiven Reiter. | Zurück und Vorwärts wechseln die Ansicht. Eine bereits ausgeführte Aktion wird dabei nie erneut ausgelöst. |
| Anruf | **Overview** und **Call** nutzen dasselbe Anrufbanner. Abheben und Auflegen haben unterschiedliche Hörersymbole. | Am vertrauten Platz steht je nach Zustand **Set target user**, **Join user** oder **Leave call**. Die Beschriftung nennt die nächste Wirkung. |
| Kiku Waifu | Das Unendlichkeitszeichen öffnet den Tab. Das Rahmensymbol kennzeichnet **Call view** und den Bildausschnitt. | **Controls** oder **Esc** zeigen wieder die Avatar-Steuerung im selben Tab. Der Anruf läuft weiter. Nur **Leave call** legt auf. |
| Sprachverarbeitung | Mikrofon für **Speech recognition**, Sprechblase für **Conversation**, Lautsprecher für **Voice**. | In **Overview**, **Models** und **Test Center** bleiben Zuordnung und Reihenfolge der drei Stufen gleich. |
| Modelle | **Models** bezeichnet die Bibliothek, **Loaded models** die geladenen Modelle. Der Status steht direkt beim Modell. | **Installed**, **Selected** und **Loaded** zeigen, ob ein Modell installiert, ausgewählt oder bereits in den Speicher geladen ist. Das Öffnen einer Liste verändert die Auswahl nicht. |
| Brain | Name und Profilbild identifizieren dieselbe Person im Graphen und im Inspektor. Hohle Markierungen kennzeichnen Einträge zur Prüfung. | Beim Wechsel zwischen Person, Verbindung und Erinnerung bleibt der Bezug sichtbar. **Full brain** führt zur Übersicht zurück. |
| Moderation | Das Schild kennzeichnet **Moderation** unter **Discord** in der Seitenleiste und im Seitentitel. Der gewählte Server, **Preview only** und **Save rules** stehen zusammen. | Vor dem Speichern ist klar, für welchen Server die Änderung gilt und ob Discord-Aktionen ausgeführt werden können. |
| Discord-Integrationen | **Chat**, **AI Actions**, **Gaming**, **Events**, **Soundboard**, **Relationships** und **Moderation → Safety** verwenden dieselbe Serverauswahl mit **Refresh** und **Save**. | Speichern gilt nur für die gewählte Seite und den gewählten Server. Die Vorschau für Konfliktsignale ist von der Regelvorschau getrennt. |

### Beispiel für den Wechsel zwischen zwei Seiten

Vergleiche [Overview](../../docs/media/kiku-overview.png) und
[Call](../../docs/media/kiku-call.png). Auf beiden Seiten steht das Anrufbanner
direkt unter dem Seitentitel. Der Hörer, der Verbindungsstatus und **Set target user**
bleiben an derselben Stelle. Darunter zeigt **Overview** die Arbeitsbereiche
und **Call** die Sprachkanäle. Wer die Seite wechselt, erkennt die vertraute
Aufgabe sofort und sieht zugleich, welche Möglichkeiten hinzukommen.

## 3. Wie sich ein Bedienelement verhält

- **Schaltfläche** — Benenne die Wirkung mit einem Verb. Zeige beim Auslösen unmittelbar eine Rückmeldung. Melde Erfolg erst nach Bestätigung durch den zuständigen Dienst.
- **Schalter** — Verwende ihn für einen binären Zustand. Stellung und Beschriftung müssen auch in Schwarz-Weiß eindeutig sein. Bei einem Entwurf muss die zugehörige Speicheraktion sichtbar sein.
- **Auswahlliste** — Das Häkchen zeigt die gültige Auswahl. Die Hervorhebung folgt Maus oder Tastatur. **Esc** verwirft die Vorschau und gibt dem Feld den Fokus zurück.
- **Statusanzeige** — Beschreibe den aktuellen Zustand in Text oder mit einem eindeutigen Symbol. Wird eine Aktion vorübergehend gesperrt, erkläre am Element, was sie wieder verfügbar macht.
- **Fehler** — Erhalte die Eingabe, nenne die betroffene Funktion und biete den nächsten sinnvollen Schritt an. Unterscheide etwa einen fehlenden Viewer von einem getrennten Bot.

### Farbe und Bewegung

Prüfe zuerst die schwarz-weiße Standardansicht. Eine gewählte Akzentfarbe darf
Auswahl und Fokus verstärken. Form, Text und Position tragen die Bedeutung
auch ohne Farbe. Tastaturfokus, Mauszeiger und gespeicherte Auswahl müssen
voneinander unterscheidbar bleiben.

Nutze Übergänge, um einen Wechsel des Kontexts zu zeigen. Beim Öffnen und
Schließen der Anrufansicht wechselt nur der Inhalt von **Kiku Waifu**.
Die Navigation bleibt sichtbar und bedienbar. Shader, Mausreaktionen und Ruheanimationen
dürfen weder Klickflächen verschieben noch eine Aktivität vortäuschen.
Bei reduzierter Bewegung bleiben Ziel, Zustand und Rückweg verständlich.

## 4. Umsetzung im Projekt

Suche vor dem Entwurf die vergleichbare Funktion in einer zweiten Ansicht.
Nutze nach Möglichkeit dieselbe Komponente und dieselbe Quelle für ihren Zustand.
Wenn zwei Aktionen unterschiedliche Folgen haben, mache diesen Unterschied
bereits vor dem Klick sichtbar.

| Änderung | Einstieg im Quellcode |
| --- | --- |
| Ziele, Symbole und Verlauf | [navigation.rs](../src/navigation.rs) |
| Anrufbanner und Sprachstufen | [dashboard.rs](../src/dashboard.rs) |
| Schaltflächen, Menüs und Tastatur | [controls.rs](../src/controls.rs) und [dropdown.rs](../src/dropdown.rs) |
| Anrufansicht, Hintergrund und Rückkehr | [call_view.rs](../src/waifu/call_view.rs) und [backdrop.wgsl](../src/waifu/backdrop.wgsl) |
| Personen und Erinnerungen | [brain_ui.rs](../src/brain_ui.rs) |

## 5. Abnahme vor dem Zusammenführen

**Wiedererkennung prüfen.** Nutze die Funktion in einer Ansicht. Wechsle dann
in eine andere Ansicht, die dieselbe Funktion anbietet. Prüfe vor dem Klick,
woran sich die Funktion erkennen lässt und welche Wirkung zu erwarten ist.
Wer etwa in **Overview** das Mikrofon kennengelernt hat, sollte damit im
**Test Center** die Spracherkennung finden können.

- [ ] Die wichtigste Aufgabe ist auf den ersten Blick erkennbar. Nebensächliche Aktionen konkurrieren visuell nicht mit ihr.
- [ ] Name, Symbol, Reihenfolge und Wirkung stimmen an allen relevanten Stellen überein.
- [ ] Beim Laden, bei einem Fehler und nach einer Aktualisierung bleiben wichtige Ziele auffindbar. Ein Statuswechsel verschiebt keine Aktion unter den Mauszeiger.
- [ ] Tastatur und Maus erreichen dieselben wichtigen Aktionen. Abbrechen, Zurückkehren und Beenden sind eindeutig unterscheidbar.
- [ ] Bei Anrufbeginn bleiben der aktive Tab und der Tastaturfokus erhalten, wenn der Nutzer außerhalb von **Kiku Waifu** arbeitet.
- [ ] Die Ansicht funktioniert in einem schmalen und einem breiten Fenster, in Schwarz-Weiß und mit Farbtönung sowie mit reduzierter Bewegung.
- [ ] Für geändertes Verhalten gibt es einen passenden Test. Sichtbare Änderungen sind mit geprüften Aufnahmen und anonymen Beispieldaten dokumentiert.

Weitere Hinweise stehen in der [Bedienungsanleitung](UI.md#finding-your-way-around)
und im [Leitfaden für Beiträge](../../CONTRIBUTING.md).
