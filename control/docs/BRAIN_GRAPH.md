# HARU BRAIN — INTERACTIVE LIVE KNOWLEDGE GRAPH

## Mandatory UI Redesign, Graph Engine & Real-Time Visualization

# 1. Korrektur des bisherigen Entwicklungsauftrags

Die bisherige Implementierung der Brain-Seite entspricht nicht meinen Anforderungen.

Du hast eine gewöhnliche Dashboard-Seite erstellt, auf der Informationen über Haru, Personen, Erinnerungen und Memory-Events in großen, vertikal angeordneten Containern dargestellt werden.

Das ist ausdrücklich nicht das gewünschte Ergebnis.

Ich möchte eine visuelle, interaktive Darstellung des tatsächlichen Gedächtnisses der KI, ähnlich der Graph View von Obsidian.

Das Brain soll als zusammenhängendes, dynamisches Wissensnetzwerk dargestellt werden.

Die aktuelle Ansicht muss deshalb grundlegend überarbeitet werden.

## Nicht akzeptabel

- Ein Event-Log als Hauptansicht.
- Eine Liste mit Memory-Einträgen als Hauptansicht.
- Große Cards, die untereinander angeordnet sind.
- Ein Self-Container oberhalb einer riesigen Activity-Liste.
- Ein Knowledge Graph, der erst nach unten gescrollt werden muss.
- Ein kleiner Graph innerhalb einer gewöhnlichen Dashboard-Karte.
- Eine rein statische Graph-Darstellung.
- Eine SVG-Illustration ohne tatsächliche Interaktionsmöglichkeiten.
- Eine Visualisierung mit fest eingebauten Beispieldaten.
- Eine Oberfläche, die manuell aktualisiert werden muss.
- Eine weitere separate Brain-Demo, die nicht mit der eigentlichen Anwendung verbunden ist.

Du sollst die vorhandene Brain-Seite ersetzen beziehungsweise umbauen, nicht einfach zusätzliche Komponenten darunter hinzufügen.

# 2. Bestehende Anwendung als Grundlage

Die Anwendung heißt Haru Control.

Die aktuelle Oberfläche enthält bereits:

- Overview
- Call
- Models
- Brain
- Personality
- Settings
- Logs
- GPU- und VRAM-Anzeige
- Modellinformationen
- Discord-Call-Status
- Informationen über Haru selbst
- Ein Memory-Event-Log
- Node- und Edge-Zähler

Im aktuellen Screenshot werden beispielsweise 17 Nodes, 11 Edges und 25 Events angezeigt.

Diese Daten sind ein wichtiger Ausgangspunkt für die Untersuchung der bestehenden Implementierung.

Analysiere, woher diese Zahlen kommen und ob ein tatsächlich verwendbares Graph-Datenmodell existiert.

Verwende die vorhandenen Daten, APIs, Events und Memory-Strukturen.

Erfinde keinen zweiten unabhängigen Graphen, der nicht mit dem tatsächlichen Brain verbunden ist.

Die bestehende globale Navigation, Titelleiste, Call-Funktionalität, Modellverwaltung und restliche Anwendung sollen erhalten bleiben.

Der Hauptauftrag betrifft die Brain-Seite und die dafür erforderlichen technischen Schnittstellen.

# 3. Zwingendes Hauptlayout

Die Brain-Seite muss ein professioneller, bildschirmfüllender Graph Workspace werden.

Beim Öffnen der Brain-Seite muss unmittelbar das tatsächliche Wissensnetzwerk sichtbar sein.

Der Benutzer darf nicht erst scrollen, einen weiteren Tab öffnen oder einen Button drücken müssen, um zum Graphen zu gelangen.

## 3.1 Layout-Struktur

```text
┌──────────────────────────────────────────────────────────┐
│ HARU CONTROL          GPU / VRAM / MODEL / CALL          │
├───────────┬───────────────────────────────┬──────────────┤
│           │ Brain · LIVE                  │ Inspector    │
│           │ Search / Filter / Layout      │              │
│           ├───────────────────────────────┤              │
│ Existing  │                               │ Selected     │
│ Haru      │       Interactive Graph       │ person       │
│           │                               │              │
│ Sidebar   │           ● Haru              │ Facts        │
│           │         ╱   │   ╲             │              │
│           │     Person  │   Person        │ Memories     │
│           │       ╱ ╲   │     ╲           │              │
│           │    Fact  Memory   Project     │ Sources      │
│           │                               │              │
│           │                               │ Relationships│
│           ├───────────────────────────────┴──────────────┤
│           │ Latest Event · Activity ↑ · Zoom Controls    │
└───────────┴──────────────────────────────────────────────┘
```

## 3.2 Graph-Bereich

Der Graph soll den größtmöglichen Teil des verfügbaren Arbeitsbereichs beanspruchen.

Wenn kein Inspector geöffnet ist, soll der Graph nahezu die gesamte verfügbare Breite einnehmen.

Wenn der Inspector geöffnet ist, soll der Graph weiterhin ungefähr 65–75 % des Brain-Arbeitsbereichs beanspruchen, sofern die Fenstergröße dies zulässt.

Die Brain-Seite selbst soll keine gewöhnliche vertikal scrollbare Dashboard-Seite sein.

Stattdessen:

- Der Graph verwendet die verfügbare Höhe.
- Der Inspector besitzt seinen eigenen Scrollbereich.
- Die Activity-Leiste besitzt ihren eigenen Scrollbereich.
- Die globale Navigation bleibt unabhängig.
- Die Graph-Kamera übernimmt die Navigation innerhalb des Wissensnetzwerks.

Verwende keine unnötigen äußeren Abstände, die wertvollen Graph-Platz verschwenden.

## 3.3 Inspector

Der Inspector befindet sich rechts.

Er ist:

- Einklappbar.
- Größenverstellbar.
- Kontextabhängig.
- Unabhängig scrollbar.
- Über die Graph-Auswahl steuerbar.

Empfohlene Standardbreite auf einem Desktop-Monitor: 320–380 Pixel beziehungsweise entsprechende logische UI-Einheiten.

Der Inspector öffnet sich erst, wenn eine Entität ausgewählt wird, oder zeigt einen kompakten Brain-Überblick an.

## 3.4 Activity

Das bisherige große Live-Activity-Dashboard muss entfernt beziehungsweise in eine kompakte sekundäre Ansicht verschoben werden.

Verwende standardmäßig eine schmale untere Statusleiste.

Diese zeigt beispielsweise das zuletzt eingetroffene Memory-Event.

Bei Bedarf lässt sich darüber ein Activity Drawer öffnen.

Der Drawer darf nicht dauerhaft den gesamten Graph verdecken.

Der Benutzer kann ihn schließen, verkleinern oder vergrößern.

# 4. Obsidian-artiger Knowledge Graph

Die wichtigste Referenz ist die Obsidian Graph View:

https://help.obsidian.md/plugins/graph

Untersuche das grundsätzliche Interaktions- und Visualisierungsprinzip.

Ich möchte keine identische Kopie von Obsidian.

Ich möchte das Gefühl eines lebenden, miteinander verbundenen Wissensnetzwerks, angepasst an Haru und dessen Memory-System.

## 4.1 Graph statt Liste oder Organigramm

Entwickle einen echten interaktiven Graphen mit Nodes und Edges.

Die Nodes sollen frei im zweidimensionalen Raum angeordnet werden.

Beziehungen sollen als sichtbare Linien zwischen den Nodes dargestellt werden.

Die Darstellung darf nicht wie ein vertikales Organigramm aussehen.

Der Graph soll eine organische, räumliche Struktur besitzen.

Er darf auch Querverbindungen, voneinander getrennte Cluster und zyklische Beziehungen enthalten.

Das tatsächliche Datenmodell bestimmt die Verbindungen.

## 4.2 Haru als zentraler Knoten

In der standardmäßigen Character-Centric-Ansicht befindet sich Haru im Zentrum des Graphen.

Haru wird visuell von gewöhnlichen Erinnerungen unterschieden.

Verwende das tatsächlich vorhandene Charakterbild, sofern verfügbar.

Andernfalls verwende ein hochwertiges neutrales Symbol oder den Anfangsbuchstaben des Charakternamens.

Der zentrale Knoten soll:

- Größer als gewöhnliche Memory-Nodes sein.
- Den Namen Haru anzeigen.
- Eine dezente Materialwirkung besitzen.
- Anklickbar sein.
- Den Character Inspector öffnen.
- Mit tatsächlich vorhandenen Entitäten verbunden sein.

Der zentrale Knoten darf nicht dauerhaft pulsieren oder durch unnötige Animationen Aufmerksamkeit erzwingen.

## 4.3 Personen-Nodes

Bekannte Discord-Nutzer sollen als eigenständige Nodes dargestellt werden.

Verwende die tatsächlich gespeicherten Nutzerinformationen.

Beispielsweise existieren in der bisherigen Ansicht Namen wie Alex, Mika, Mikudes und Sam.

Diese Namen dürfen nicht als fest eingebauter Datensatz verwendet werden.

Sie dienen lediglich als Referenz für die vorhandene Darstellung.

Lade die Personen dynamisch aus dem tatsächlichen Brain.

Personen-Nodes sollen:

- Den tatsächlichen Namen anzeigen.
- Wenn verfügbar den Discord-Avatar verwenden.
- Visuell größer als einzelne Memory-Nodes sein.
- Mit ihren tatsächlichen Erinnerungen verbunden sein.
- Beim Anklicken ihr vollständiges Profil öffnen.

Verwende stabile Personen-IDs, nicht Anzeigenamen als eindeutige Identifikatoren.

## 4.4 Memory-Nodes

Erinnerungen werden als kleinere Nodes dargestellt.

Sie können beispielsweise enthalten:

- Fakten
- Interessen
- Präferenzen
- Gesprächszusammenfassungen
- Erfahrungen
- Projekte
- Ziele
- Charakterinformationen
- Relevante Ereignisse

Die tatsächlichen Memory-Typen des bestehenden Systems sind verbindlich.

Erfinde keine zusätzlichen Kategorien mit vorgetäuschten Daten.

Bei größerem Zoom dürfen Memory-Nodes zusätzliche Informationen anzeigen.

Bei kleinem Zoom erscheinen sie als reduzierte Punkte mit optionalen Labels.

## 4.5 Thematische Cluster

Erinnerungen über ähnliche Themen dürfen gruppiert werden, wenn die Gruppierung tatsächlich durch vorhandene Tags, Beziehungen oder einen nachvollziehbaren semantischen Algorithmus begründet ist.

Beispielsweise:

- Programming
- Gaming
- Music
- Projects
- Character
- Conversations

Cluster dürfen nicht automatisch als bestätigte semantische Fakten interpretiert werden.

Unterscheide gespeicherte Beziehungen von rein visueller Gruppierung.

## 4.6 Node-Größen

Verwende eine klare Größenhierarchie.

Als Ausgangspunkt bei 100 % Zoom:

- Haru: 44–56 px Durchmesser.
- Person: 28–40 px.
- Themen oder Projekte: 16–28 px.
- Einzelne Erinnerungen: 6–14 px.

Diese Größen sollen an das bestehende UI und die tatsächliche Informationsdichte angepasst werden.

Die Größe kann optional die tatsächliche Anzahl verbundener Erinnerungen darstellen.

Keine erfundenen Wichtigkeits- oder Intelligenzwerte.

# 5. Dynamische Graph-Physik

Implementiere eine echte Force-Directed-Graph-Simulation oder integriere eine geeignete, tatsächlich kompatible Graph-Layout-Bibliothek.

Die Nodes sollen durch eine Kombination aus Kräften eine organische Anordnung bilden.

Implementiere beziehungsweise berücksichtige:

- Repulsion zwischen Nodes.
- Attraction zwischen verbundenen Nodes.
- Unterschiedliche gewünschte Kantenlängen.
- Collision Avoidance.
- Damping.
- Cluster Separation.
- Optional Center Gravity.
- Stabile Ruhepositionen.
- Begrenzte Bewegung bei Änderungen.
- Fixierbare Nodes.

Die Physik darf nicht dauerhaft unruhig sein.

Der Graph soll sich nach dem Laden weich stabilisieren.

Nach ausreichender Konvergenz muss die Layout-Simulation pausieren.

Wenn neue Daten eintreffen, soll sie lokal oder begrenzt reaktiviert werden.

Verwende möglichst bestehende Node-Positionen.

Bei 100.000 Erinnerungen darf nicht einfach eine naive vollständige O(n²)-Simulation für jede sichtbare Änderung ausgeführt werden.

Implementiere geeignete räumliche Datenstrukturen, Clustering, Barnes-Hut oder andere nachweislich geeignete Optimierungen.

# 6. Interaktion wie in einem hochwertigen Graph-Editor

Implementiere folgende Funktionen tatsächlich:

## Maussteuerung

- Linksklick: Node auswählen.
- Ziehen einer Node: Position verändern.
- Ziehen auf freier Graph-Fläche: Kamera bewegen.
- Mausrad: Zoomen um die tatsächliche Cursorposition.
- Doppelklick auf Node: Node und Umgebung fokussieren.
- Rechtsklick: Kontextmenü.
- Escape: Auswahl beziehungsweise Fokus aufheben.

## Graph-Werkzeuge

- Fit to View.
- Reset Camera.
- Center on Haru.
- Focus Selected.
- Pin Node.
- Unpin Node.
- Expand Neighbors.
- Collapse Neighbors.
- Search Nodes.
- Filter by Entity Type.
- Filter by Date.
- Filter by Relationship Type.
- Show or Hide Labels.
- Show or Hide Isolated Nodes.

Die Interaktionen müssen sich direkt und präzise anfühlen.

Der Benutzer darf niemals das Gefühl haben, dass er lediglich eine animierte Illustration betrachtet.

# 7. Hover- und Selection-Animationen

Wenn der Benutzer eine Node berührt:

- Wird deren Kontur etwas kontrastreicher.
- Werden direkt verbundene Edges hervorgehoben.
- Werden zugehörige Nodes leicht betont.
- Treten nicht relevante Verbindungen etwas zurück.
- Erscheint bei Bedarf ein kompakter Tooltip.

Beim Verlassen der Node müssen diese Effekte weich auslaufen.

Keine abrupten Zustandswechsel.

Keine übermäßigen Skalierungen.

Keine permanente Unruhe im gesamten Graph.

Verwende ein zeitbasiertes Motion-System.

Neue Animationsziele müssen aus dem aktuellen Animationszustand übernommen werden.

Animationen dürfen nicht bei jeder Mausbewegung neu von ihrem ursprünglichen Startwert beginnen.

Optional kann eine subtile cursorabhängige Materialreflexion verwendet werden.

Diese soll auf tatsächlicher Distanz zur Maus basieren und nicht auf einer festen Anzahl benachbarter Nodes.

# 8. Professionelles Rendering und Shader

Das Design soll hochwertig und technisch wirken.

Kein Color Slop.

Keine Galaxy-Effekte.

Keine zufälligen Sterne.
Keine Neon-Kugeln.
Keine übermäßigen Farbverläufe.
Keine leuchtenden Laserlinien.
Keine großen künstlichen Glows.
Keine sinnlosen Partikeleffekte.

Die bestehende neutrale, dunkle Designsprache von Haru soll erhalten bleiben, aber visuell deutlich verbessert werden.

Erhöhe insbesondere den Textkontrast. Im bisherigen Screenshot sind zahlreiche sekundäre Informationen sehr dunkel und schwer lesbar.

## 8.1 Rendering-Technologie

Untersuche zunächst die tatsächliche Rendering-Architektur des Rust-/Rune-Projekts.

Verwende das vorhandene UI-Framework.

Wenn technisch geeignet, integriere:

- wgpu
- WGSL
- Native GPU-Rendering-Pipelines
- Instanced Rendering
- SDF-Geometrie
- GPU-beschleunigtes Antialiasing

Falls bereits ein Web-Renderer existiert, sind WebGPU oder WebGL2 mit entsprechenden WGSL- beziehungsweise GLSL-Shadern geeignete Alternativen.

Führe nicht ohne Notwendigkeit eine zusätzliche Browser-Engine ein.

Rune soll entsprechend seiner tatsächlichen Rolle innerhalb der Anwendung verwendet werden.

## 8.2 Graph Rendering Layers

Trenne das Rendering in logisch unabhängige Schichten:

1. Workspace Background.
2. Adaptives Grid.
3. Normale Edges.
4. Hervorgehobene Edges.
5. Node Geometry.
6. Node Avatars.
7. Selection Outlines.
8. Live Event Effects.
9. Labels und Tooltips.
10. Native UI Controls.

## 8.3 Materialgestaltung

Verwende beispielsweise:

- Neutrale Graphitoberflächen.
- Minimal getönte Metall- oder matte Materialwirkung.
- Subtile gerichtete Beleuchtung.
- Analytische 1-Pixel-Konturen.
- Dezente Specular Highlights.
- Kleine, präzise Schatten.
- Antialiased Shapes.
- Schwache Tiefenwirkung.
- Konsistente Alpha-Blending-Regeln.

Die Oberfläche soll nicht komplett flach und einfarbig sein.
Sie soll jedoch auch nicht wie eine Sammlung bunter KI-generierter Effekte aussehen.

Qualität soll durch Material, Bewegung, Präzision und Interaktionsdesign entstehen.

# 9. VERBINDLICH: Das Brain muss tatsächlich live sein

Der Live-Status darf nicht lediglich ein grüner Punkt oder das Wort „live" sein.

Die bisherige Oberfläche zeigt zwar Live Activity an, aber ein tatsächlich automatisch aktualisierter Knowledge Graph ist damit noch nicht nachgewiesen.

Implementiere eine vollständige Ende-zu-Ende-Synchronisierung zwischen:

- Discord-Integration.
- Harus Memory-Verarbeitung.
- Datenbank.
- Event-System.
- Graph-State.
- Rendering-Engine.
- Person Inspector.
- Memory Inspector.
- Activity Drawer.

Sobald eine neue Erinnerung erfolgreich gespeichert wurde, muss sie automatisch im Graph erscheinen.

Ohne Refresh-Button.
Ohne Neustart.
Ohne erneutes Öffnen der Brain-Seite.
Ohne manuelle Datenaktualisierung.

## 9.1 Event-Integration

Untersuche insbesondere die bereits vorhandenen Events, die im aktuellen Haru-Screenshot angezeigt werden:

- MemoryCreated
- MemoryUpdated
- MemoryDeleted
- MemoryRetrieved
- ConversationSummarized
- PersonSeen

Prüfe, welche Daten diese Events tatsächlich transportieren.

Unterscheide zwischen einem historischen Event-Log und einer echten Live-Subscription.

Erweitere die vorhandenen Schnittstellen nur dort, wo notwendige Informationen fehlen.

Ein MemoryCreated-Event soll beispielsweise die tatsächliche Memory-ID und die zugehörigen Entitätsreferenzen enthalten oder ein gezieltes Nachladen ermöglichen.

Ein Event darf erst nach erfolgreicher Speicherung als neue persistierte Erinnerung dargestellt werden.

Fehlgeschlagene oder zurückgerollte Datenbankoperationen dürfen keine dauerhaft sichtbaren Nodes erzeugen.

## 9.2 Synchronisierungsarchitektur

Verwende bevorzugt:

- Event Bus.
- Async Channels.
- Reactive State.
- Data Subscriptions.
- Incremental Graph Updates.
- Versioned State Snapshots.
- Eindeutige Event-IDs.
- Sequenznummern.
- Transaktionale Änderungsprotokolle.

Wenn die Bot-Engine in einem separaten Prozess läuft, verwende die tatsächlich vorhandene IPC-, WebSocket-, Streaming- oder sonstige Kommunikationsschnittstelle.

Falls keine Subscription-Infrastruktur existiert, implementiere eine geeignete Erweiterung.

Ein begrenztes inkrementelles Abfragen neuer Event-Sequenzen ist als dokumentierter Fallback akzeptabel.

Eine permanente vollständige Neuladung aller Memory-Daten ist nicht akzeptabel.

## 9.3 Initialisierung

Beim Öffnen der Brain-Seite:

1. Lade einen konsistenten Snapshot des tatsächlichen Graphen.
2. Ermittle dessen Datenrevision.
3. Verbinde die Live-Subscription damit.
4. Verarbeite eventuell zwischenzeitlich entstandene Events.
5. Verhindere doppelte oder verlorene Nodes.
6. Zeige den tatsächlichen Verbindungsstatus an.

Historische Nodes sollen beim Laden nicht nacheinander als angeblich neue Live-Events animiert werden.

Nur tatsächlich neu eingetroffene Änderungen erhalten die entsprechende Live-Animation.

# 10. Animation für neu hinzugefügte Erinnerungen

Das ist eines der wichtigsten Features des gesamten Brain Studios.

Wenn Haru eine neue Erinnerung speichert, soll der Benutzer die Entstehung dieser Erinnerung unmittelbar im Graph beobachten können.

## 10.1 Gewünschter visueller Ablauf

Beispiel:

Haru befindet sich in einem autorisierten Discord-Gespräch mit einer Person.

Das Memory-System speichert eine neue Erinnerung über diese Person.

Unmittelbar danach:

1. Die zugehörige Personen-Node erhält eine kurze subtile Hervorhebung.
2. Die Graph-Engine berechnet eine geeignete Position für die neue Memory-Node.
3. Eine neue Verbindung entwickelt sich sichtbar ausgehend von der Person.
4. Die Memory-Node erscheint entlang beziehungsweise am Ende dieser Verbindung.
5. Die Node wächst sanft auf ihre endgültige Größe.
6. Ihre Deckkraft steigt.
7. Benachbarte Nodes bewegen sich leicht, falls Platz benötigt wird.
8. Die neue Erinnerung erhält vorübergehend einen helleren Rand.
9. Ihr Label erscheint weich.
10. Alle Animationen laufen kontrolliert aus.

Das Ganze soll wie die natürliche Erweiterung eines bestehenden neuronalen Wissensnetzwerks aussehen.

Keine Explosionen.
Keine Partikel.
Keine bunten Lichtstrahlen.
Keine unkontrollierten Kamerafahrten.

## 10.2 Animationstimeline

Verwende folgende Werte als Ausgangspunkt:

| Zeitraum | Animation |
|---|---|
| 0–120 ms | Dezente Hervorhebung der zugehörigen Entität |
| 0–350 ms | Animierter Aufbau der neuen Edge |
| 80–380 ms | Neue Node erscheint und wächst |
| 200–550 ms | Lokale Layoutanpassung |
| 250–500 ms | Memory-Label erscheint |
| 400–1600 ms | Temporäre Hervorhebung klingt aus |

Die Zeitangaben müssen anhand tatsächlicher visueller Tests optimiert werden.

Die Animation darf den echten Datenstand nicht verzögern.

Der Datensatz existiert bereits nach erfolgreicher Speicherung; die Animation stellt diesen Zustand lediglich dar.

## 10.3 Edge Reveal

Implementiere einen echten animierten Aufbau der Verbindung.

Eine Edge soll nicht plötzlich vollständig sichtbar werden.

Verwende beispielsweise einen Reveal-Parameter von 0 bis 1, der die sichtbare Länge einer geraden oder gekrümmten Verbindung bestimmt.

Bei Bezier-Verbindungen muss die Animation entlang des tatsächlichen Kurvenverlaufs stattfinden.

Der Effekt soll präzise und ruhig wirken.

## 10.4 Neue Person

Wenn das Memory-System eine tatsächlich neue Discord-Person speichert:

- Erscheint eine neue Personen-Node.
- Wird eine vorhandene Beziehung zu Haru dargestellt, sofern sie tatsächlich existiert.
- Wird die neue Person in den bestehenden Graph integriert.
- Entstehen bei Bedarf weitere zugehörige Memory-Nodes.
- Aktualisiert sich die Personenübersicht.
- Kann die Person sofort ausgewählt werden.

Verwende dieselben stabilen IDs wie das bestehende Memory-System.

## 10.5 Update Animation

Wenn eine vorhandene Erinnerung verändert wird:

- Bleibt die Node bestehen.
- Wird ihre Kontur kurz hervorgehoben.
- Aktualisiert sich der Inhalt.
- Werden geänderte Beziehungen aktualisiert.
- Erscheint ein entsprechendes Activity-Event.

Erzeuge keine doppelte Node für eine aktualisierte Erinnerung.

## 10.6 Delete Animation

Wenn eine Erinnerung gelöscht wird:

- Entferne ihren Inhalt unverzüglich aus allen zugänglichen Ansichten.
- Entferne die betroffenen Beziehungen.
- Verwende optional eine kurze Animation der nun inhaltslosen Node-Geometrie.
- Passe das Layout lokal an.
- Aktualisiere die zugehörigen Zähler.
- Entferne sie aus Such- und Retrieval-Ansichten.

Private gelöschte Inhalte dürfen nicht durch den Animationszustand weiter verfügbar bleiben.

## 10.7 Memory Retrieval Animation

Wenn Haru tatsächlich vorhandene Erinnerungen abruft:

- Hebe die tatsächlich ausgewählten Memory-Nodes kurz hervor.
- Betone ihre Beziehungen.
- Zeige den Retrieval-Vorgang im Activity Drawer.
- Lasse die Hervorhebung wieder auslaufen.

Optional kann ein dezenter gerichteter Impuls entlang einer relevanten Edge dargestellt werden.

Der Effekt muss einem realen Retrieval-Event entsprechen.

Simuliere keine zufälligen Gedanken oder erfundenen neuronalen Aktivitäten.

# 11. Person Inspector

Wenn ich auf eine Person klicke, möchte ich unmittelbar sehen können, was Haru über diese Person gespeichert hat.

Nicht nur die Anzahl der Erinnerungen.
Nicht nur die ID.
Nicht nur den letzten Event.

Ich möchte die tatsächlichen gespeicherten Informationen sehen.

## 11.1 Profilkopf

Zeige, sofern verfügbar:

- Avatar.
- Anzeigename.
- Benutzername.
- Plattform.
- Zeitpunkt der ersten Interaktion.
- Letzte Aktualisierung.
- Anzahl zugeordneter Erinnerungen.

## 11.2 Tabs

Der Inspector besitzt kompakte Tabs:

- Overview
- Facts
- Memories
- Interests
- Preferences
- Relationships
- Sources
- Timeline

Zeige nur Kategorien an, die sinnvoll unterstützt werden.

Wenn keine Informationen vorliegen, verwende einen angemessenen Empty State.

## 11.3 Organisation

Die Daten müssen nach ihrer Bedeutung gegliedert werden.

Keine riesigen Cards für jeden einzelnen Fakt.

Nutze:

- Kompakte Textzeilen.
- Präzise Überschriften.
- Subtile Trennlinien.
- Aufklappbare Gruppen.
- Lesbare Quellenangaben.
- Zeitstempel.
- Klare Unterscheidung zwischen bestätigten, abgeleiteten und historischen Informationen.

## 11.4 Live Profile Update

Wenn ich das Profil einer Person geöffnet habe und Haru währenddessen eine neue Information über diese Person speichert, muss der Inspector live aktualisiert werden.

Neue Informationen erscheinen mit einer kurzen, subtilen Fade-/Slide-Animation.

Die aktuelle Auswahl und Scrollposition sollen erhalten bleiben.

Die neu hinzugefügte Erinnerung muss sowohl im Inspector als auch im Graph dieselbe stabile ID besitzen.

Der Benutzer soll auf eine Erinnerung im Inspector klicken können, um sie im Graph zu fokussieren.

# 12. Haru Character Inspector

Beim Anklicken des zentralen Haru-Knotens öffnet sich der Character Inspector.

Darin befinden sich die tatsächlich vorhandenen Daten über:

- Charakterbeschreibung.
- Personality.
- Kommunikationsstil.
- Hintergrundgeschichte.
- Charakterbezogene Erinnerungen.
- Erfahrungen.
- Ziele.
- Vorlieben.
- Beziehungen.
- Konfigurierte Eigenschaften.

Trenne feste Charakterkonfiguration, gespeicherte Erfahrungen und gegebenenfalls dynamische Laufzeitzustände.

Zeige keine erfundenen Emotionen oder inneren Gedanken.

Der bisherige große Self-Container soll vollständig in diesen Inspector beziehungsweise in eine passende Character-Detailansicht integriert werden.

# 13. Graph Controls

Oberhalb des Graphen befindet sich eine kompakte Toolbar.

Implementiere folgende Einstellungen:

## Layout

- Organic / Force Directed.
- Character-Centric.
- Radial.
- Clustered.
- Optional Hierarchical.

## Display

- Node Size.
- Edge Thickness.
- Labels.
- Avatars.
- Grid.
- Show Relationships.
- Show Orphan Nodes.

## Physics

- Repulsion Strength.
- Link Strength.
- Link Distance.
- Damping.
- Center Gravity.
- Collision Radius.

## Live

- Live Updates.
- Animate New Nodes.
- Animate New Edges.
- Highlight Retrieved Memories.
- Follow Selected Person.
- Follow New Memories.
- Pause Visualization.

## Animation

- Animation Speed.
- Motion Intensity.
- Reduced Motion.
- Optional FPS-Limit.

Verpacke diese Einstellungen sinnvoll in kompakte Menüs.

Nicht alle Slider sollen dauerhaft sichtbar sein.

Der Graph bleibt die Hauptattraktion.

# 14. Live Activity Drawer

Das bisherige Event-Log bleibt als sekundäres Diagnose- und Navigationswerkzeug erhalten.

Gestalte es neu als kompakten Drawer.

Ein Eintrag kann beispielsweise anzeigen:

- Memory created.
- Person updated.
- Memory retrieved.
- Relationship created.
- Conversation summarized.

Zeige tatsächliche Zeitstempel und relevante Entitätsreferenzen.

Beim Anklicken eines Events muss der Graph die zugehörige Entität auswählen können.

Wenn diese bereits gelöscht wurde, zeige lediglich zulässige technische Ereignisinformationen.

Keine erneute Anzeige gelöschter privater Inhalte.

Unterstütze Filter und Virtualisierung.

Die Activity-Ansicht darf nicht erneut zum Hauptinhalt der Brain-Seite werden.

# 15. Live-Status und Zuverlässigkeit

Implementiere nachvollziehbare Zustände:

- Live.
- Connecting.
- Synchronizing.
- Reconnecting.
- Paused.
- Offline.
- Error.

Ein Live-Indikator darf nur dann aktiv sein, wenn die Synchronisierungsverbindung tatsächlich funktionsfähig ist.

Zeige optional:

- Letzte empfangene Event-Sequenz.
- Letzte erfolgreiche Synchronisierung.
- Ausstehende Updates.
- Gemessene Event-Latenz.
- Graph-Datenrevision.

Bei Verbindungsproblemen:

- Erkenne den Fehler.
- Verhindere irreführende Live-Anzeigen.
- Stelle die Verbindung kontrolliert wieder her.
- Lade fehlende Events nach.
- Verhindere Duplikate.
- Synchronisiere bei Bedarf einen neuen Snapshot.

Wenn die Brain-Ansicht pausiert wird, darf dies nicht das eigentliche Memory-System der KI anhalten.

# 16. Performance-Anforderungen

Haru verwendet lokale KI-Modelle und benötigt GPU-Ressourcen für seine eigentlichen Aufgaben.

Der Graph darf nicht unnötig mit LLM, TTS, STT oder Discord-Sprachkommunikation konkurrieren.

Verbindliche Optimierungen:

- Rendering nur bei sichtbarer Veränderung oder aktiver Interaktion.
- Layout-Simulation nach Stabilisierung pausieren.
- Keine permanenten dekorativen Animationen.
- Viewport Culling.
- Level of Detail.
- Räumliche Indizes.
- Instanced Rendering.
- Inkrementelle Buffer-Updates.
- Text- und Avatar-Caching.
- Event Batching.
- Begrenzte Animationen bei Event-Bursts.
- Abbrechbare Hintergrundberechnungen.
- Keine synchronen Datenbankabfragen auf dem UI-Thread.

Implementiere ein ressourcenschonendes Profil, das bei intensiver lokaler KI-Inferenz die Renderfrequenz und nicht notwendige Effekte reduzieren kann.

Datenaktualisierungen müssen dabei vollständig erhalten bleiben.

Animationen dürfen bei hoher Last gruppiert oder übersprungen werden, Daten jedoch nicht.

# 17. Synthetische Testdaten und Entwicklungsmodus

Erstelle einen eindeutig gekennzeichneten Testmodus, mit dem sich das Live-Verhalten reproduzierbar prüfen lässt.

Dieser Testmodus benötigt beispielsweise:

- 1 Haru-Charakter.
- 4 synthetische Personen.
- 20–100 Erinnerungen.
- Unterschiedliche Memory-Typen.
- Tatsächlich definierte Testbeziehungen.
- Neue Memory-Events.
- Update-Events.
- Delete-Events.
- Retrieval-Events.

Ergänze einen Test-Button:

`Inject Test Memory`

Dieser Button darf nicht einfach eine zusätzliche Node in einem lokalen Frontend-Array erzeugen.

Er muss über eine isolierte Testdatenbank und die tatsächliche Memory-Schnittstelle laufen.

Der vollständige Verarbeitungspfad muss identisch oder nachweislich äquivalent zum produktiven Memory-Pfad sein.

Der Testmodus darf keine echten Discord-Personendaten verändern.

Im normalen produktiven Modus darf kein künstlicher Testdatensatz als echtes Brain angezeigt werden.

# 18. Verbindliche Live-Integrationstests

Teste die folgenden Szenarien tatsächlich in der gestarteten Anwendung.

## Test 1 — Initialer Graph

Öffne Haru Control und wähle Brain.

Erwartung:

- Der Graph ist sofort der zentrale sichtbare Arbeitsbereich.
- Die vorhandenen Personen erscheinen.
- Tatsächliche Memory-Nodes und Edges werden dargestellt.
- Es ist kein Scrollen zum Graph notwendig.
- Kein großes Activity-Dashboard verdrängt den Graph.

## Test 2 — Neue Erinnerung

Lasse die Brain-Seite geöffnet und speichere über die echte Memory-API eine synthetische Erinnerung.

Erwartung:

- Die neue Node erscheint automatisch.
- Die Edge wird sichtbar animiert.
- Die zugehörige Person wird kurz hervorgehoben.
- Der Graph bleibt navigierbar.
- Kein Refresh ist erforderlich.
- Der Inspector zeigt die neue Information.

## Test 3 — Tatsächlicher Discord-Pfad

Verwende einen autorisierten Discord-Testkontext.

Führe den vollständigen Ablauf aus:

Discord-Testinteraktion → Haru → Memory-Verarbeitung → erfolgreiche Speicherung → Event → Graph Update → Animation → Inspector.

Prüfe den tatsächlich persistierten Datensatz und vergleiche ihn mit der sichtbaren Node.

Ein ausschließlich künstlich ausgelöstes Frontend-Event reicht nicht als Integrationstest.

## Test 4 — Schnelle Updates

Speichere mehrere Erinnerungen kurz hintereinander.

Prüfe:

- Keine verlorenen Events.
- Keine doppelten Nodes.
- Keine fehlerhaften Edges.
- Keine blockierende Oberfläche.
- Keine vollständige Neuberechnung bei jeder Änderung.
- Keine unkontrollierte Kamerabewegung.

## Test 5 — Offener Person Inspector

Wähle eine Person aus und füge währenddessen eine Erinnerung hinzu.

Der Inspector muss sich automatisch aktualisieren.
Die Auswahl muss erhalten bleiben.

## Test 6 — Update und Delete

Aktualisiere und lösche synthetische Erinnerungen.

Prüfe Graph, Inspector, Zähler, Activity, Suchindex und Retrieval-Konsistenz.

## Test 7 — Unterbrochene Verbindung

Simuliere Verbindungsabbrüche, verspätete Events, doppelte Events und falsche Event-Reihenfolgen.

Prüfe den endgültigen Datenstand gegen die tatsächliche Datenbank.

## Test 8 — Graph-Navigation

Prüfe:

- Cursorzentriertes Zoomen.
- Dragging.
- Panning.
- Selection.
- Focus Mode.
- Pinning.
- Filtern.
- Suche.
- Kamera-Retargeting.

## Test 9 — GPU und lokale KI

Starte das tatsächlich vorhandene lokale Modell.

Öffne währenddessen die Brain-Seite.

Prüfe CPU-, RAM-, GPU- und VRAM-Verbrauch sowie die Reaktionsfähigkeit der Oberfläche und der Sprachverarbeitung.

# 19. Dreifache unabhängige Qualitätskontrolle

Jede zentrale Funktion muss in drei getrennten Prüfphasen untersucht werden.

## Phase A — Technische Korrektheit

- Kompilierung.
- Unit Tests.
- Integrationstests.
- Datenintegrität.
- Graph-Projektion.
- Event-Verarbeitung.
- Shader-Kompilierung.
- Ressourcenverwaltung.

## Phase B — Fehler- und Robustheitsanalyse

- Race Conditions.
- Deadlocks.
- Event-Verluste.
- Duplikate.
- Ungültige Referenzen.
- Fehlerhafte Speicheroperationen.
- NaN-Werte in der Graph-Physik.
- Unendliche Simulationen.
- Fehlerhafte GPU-Buffer.
- Memory Leaks.
- Fehlerhafte Personen-Zuordnungen.

## Phase C — Visuelle Prüfung

Starte die tatsächliche App und überprüfe die gerenderte Oberfläche.

Erstelle Screenshots von mindestens:

1. Brain direkt nach dem Öffnen.
2. Haru als zentrale Node.
3. Ausgewählter Person.
4. Geöffnetem Person Inspector.
5. Neu hinzugefügter Memory-Node.
6. Sichtbarer Memory-Verbindung.
7. Geöffnetem Activity Drawer.
8. Gefiltertem Graph.
9. Großem synthetischen Testgraph.

Teste nach Möglichkeit zusätzlich die Animationen mit einer Bildschirmaufnahme oder deterministischen Frame-Aufzeichnungen.

Überprüfe unterschiedliche Fenstergrößen und DPI-Skalierungen.

Führe die Prüfungen wirklich aus.

Erstelle keine erfundenen Testprotokolle.

Falls keine visuelle Laufzeitprüfung möglich ist, dokumentiere den Blocker und kennzeichne die visuelle Qualität als ungetestet.

# 20. Abnahmekriterien für visuelle Qualität

Die Entwicklung gilt als nicht abgeschlossen, wenn:

- Der Graph unterhalb einer Liste liegt.
- Die Brain-Seite hauptsächlich aus Cards besteht.
- Der Graph nur eine kleine Vorschau ist.
- Die Nodes nicht anklickbar sind.
- Die Beziehungen nur dekorativ sind.
- Die KI erfundene Erinnerungen visualisiert.
- Neue Erinnerungen erst nach Refresh erscheinen.
- Die Live-Anzeige lediglich dekorativ ist.
- Die Node-Animationen nicht mit echten Events verbunden sind.
- Der Graph bei Änderungen vollständig neu angeordnet wird.
- Animationen ruckeln oder ständig zurückgesetzt werden.
- Zu viele Farben oder unnötige Glows verwendet werden.
- Die Texte schwer lesbar sind.
- Die eigentliche KI-Sprachverarbeitung beeinträchtigt wird.

Ein erfolgreich kompilierter Build allein genügt nicht.

Eine statische Demo allein genügt nicht.

Eine existierende Graph-Komponente allein genügt nicht, wenn sie nicht als Hauptansicht verwendet wird.

# 21. Konkrete Implementierungsreihenfolge

## Phase 1 — Brain-Seite umbauen

Entferne das bisherige vertikal angeordnete Dashboard als Standardansicht.

Implementiere den großen Graph Workspace mit Inspector und kompaktem Activity Drawer.

## Phase 2 — Tatsächliche Graph-Daten

Verbinde vorhandene Nodes, Edges, Personen und Erinnerungen mit dem Graph.

Keine fest eingebauten produktiven Mock-Daten.

## Phase 3 — Interaktive Graph Engine

Implementiere Rendering, Kamera, Auswahl, Layout-Physik und Node-Interaktionen.

## Phase 4 — Live Synchronization

Verbinde die tatsächlichen Memory-Events mit der Graph Engine.

Stelle automatische, inkrementelle Aktualisierungen sicher.

## Phase 5 — Live Motion

Implementiere Node Appearance, Edge Reveal, lokale Layoutanpassung, Update-Animationen, Delete-Animationen und Retrieval-Effekte.

## Phase 6 — Inspector

Implementiere vollständige Personen- und Memory-Details mit Live-Aktualisierung.

## Phase 7 — Visual Excellence

Optimiere Materialien, Shader, Kontrast, Typografie, Motion, Abstände und sämtliche Interaktionszustände.

## Phase 8 — Tests und Performance

Führe alle definierten Tests aus, behebe Fehler und überprüfe die laufende Anwendung mehrfach.

# 22. Abschließender Arbeitsauftrag

Arbeite direkt im vorhandenen Repository.

Verwende den aktuellen Haru-Screenshot als Negativreferenz für die bisherige Brain-Darstellung.

Erstelle nicht erneut eine ähnlich vertikal angeordnete Dashboard-Ansicht.

Analysiere zuerst die bestehende Implementierung und beginne anschließend mit dem tatsächlichen Umbau.

Verändere andere funktionierende App-Bereiche nicht ohne Notwendigkeit.

Nutze vorhandene Memory- und Event-Infrastruktur.

Dokumentiere deine Arbeit.

Kompiliere die App.

Starte die App.

Überprüfe die tatsächliche Oberfläche.

Teste echte Memory-Änderungen während geöffneter Brain-Ansicht.

Behebe die gefundenen Fehler.

Wiederhole diesen Prozess bis zu den definierten Abnahmekriterien.

Das endgültige Ziel ist eine hochwertige, native, interaktive, GPU-beschleunigte und tatsächlich live aktualisierte Obsidian-artige Visualisierung des vollständigen Haru-Gedächtnisses.

Ich möchte das Brain wachsen sehen können, während Haru tatsächlich mit Personen interagiert, Erinnerungen speichert und vorhandenes Wissen verwendet.

DER KNOWLEDGE GRAPH IST DIE HAUPTANSICHT.

DAS EVENT-LOG IST NUR EIN SEKUNDÄRES WERKZEUG.

Diese beiden Anforderungen sind verbindlich und dürfen bei der Implementierung nicht anders interpretiert werden.