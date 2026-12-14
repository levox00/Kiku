<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <strong>Deutsch</strong> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**Sprich in einem Discord-Sprachkanal mit einer lokalen KI.** Kiku Discord Studio erkennt Sprache, formuliert Antworten und liest sie auf deinem Windows-PC vor. Für den ersten Anruf brauchst du weder Avatar noch Kamera.

**[Erste Schritte](#erste-schritte)** · [Einrichtung und Updates](../../docs/STUDIO.md#getting-started) · [Modelle und Stimmen](../../VOICE-MODELS.md) · [Rundgang](../../docs/STUDIO.md#desktop-tour) · [Version](https://github.com/levox00/Kiku/releases/latest)

> **Erster Anruf**
>
> Tritt nach der Einrichtung einem Sprachkanal bei und gib `/join` ein. Frag „Was ist zwei plus zwei?“ Du solltest Kikus Antwort im Kanal hören. Mit `/leave` beendest du den Anruf.

[![Übersicht mit Beispieldaten, Anrufsteuerung, den drei Sprachstufen und dem Grafikspeicher.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*Übersicht mit Beispieldaten, Anrufsteuerung, den drei Sprachstufen und dem Grafikspeicher.*

## Erste Schritte

Du brauchst Windows 10 oder 11 (64 Bit), eine dedizierte NVIDIA-Grafikkarte mit aktuellem Vulkan-Treiber, Git, Rust und die MSVC-Buildtools für C++. Plane **9,9 GB für Modelle** sowie Platz für zwei Python-Umgebungen und CUDA-Bibliotheken ein. VoxCPM2 erfordert CUDA mit BF16-Unterstützung.

Das Setup kann Node.js ab 22.13, FFmpeg und Python 3.12 x64 über WinGet installieren. Um den automatischen Modelldownload zu überspringen, setze vor der Installation in PowerShell `$env:KIKU_INSTALL_NERVE='0'`. [Bestehende Installationen und Alternativen](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

**Ohne Discord** startest du `KIKU-CONTROL.cmd` und wählst beim ersten Start **Use microphone**. Unter **Call → Local microphone** wählst du dein Mikrofon aus. **Start conversation** öffnet es, **Leave call** schließt es. Unter **Playback device** wählst du den Windows-Standard oder ein bestimmtes Ausgabegerät.

**Mit Discord**

1. Erstelle im [Discord Developer Portal](https://discord.com/developers/applications) einen Bot. Lade ihn mit `bot` und `applications.commands` ein und erlaube im Sprachkanal **View Channel**, **Connect** und **Speak**.
2. Starte `KIKU-CONTROL.cmd`. Füge das Token unter **Connect Discord** ein und wähle **Save and connect**. Nutzt du den Bot auf mehreren Servern, trage die **Server ID** ein. Gib die Datei `.env` niemals weiter. Sie enthält das Token im Klartext.
3. Bei einer Neuinstallation ist [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve) voreingestellt. Prüfe in **Models**, ob Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B und VoxCPM2 ausgewählt sind. Die erste Antwort kann länger dauern, weil die Modelle noch laden.
4. Tritt dem Sprachkanal bei, gib `/join` ein und sag einen kurzen Satz. Beende den Test nach Kikus Antwort mit `/leave`.

<details>
<summary>Kiku tritt bei, bleibt aber stumm</summary>

Prüfe **Speak** im Kanal und warte, bis die Modelle geladen sind. Teste dann unter **Test Center → Voice speed test** eine kurze Aufnahme, etwa im MP3- oder FLAC-Format. Der [Offline-Test](../../control/docs/TEST_STUDIO.md) zeigt die Laufzeiten an. Dabei ist keine Tonausgabe vorgesehen.

</details>

## Kiku Nerve

Die native Version von Nemotron erkennt Englisch und Deutsch bei einem einzelnen Sprecher. Wähle für mehrere Mikrofone **Parakeet v3**. Unter **Voices** kannst du eine Stimme beschreiben oder eine 1 bis 30 Sekunden lange Aufnahme als **Reference audio** verwenden, sofern du die nötigen Rechte hast. [Modelle einstellen und aktualisieren](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

Unter **Models → [Compare setups](../STUDIO.md#compare-setups)** kannst du deine Stimme beibehalten, bis zu drei Kombinationen vergleichen und ihren geschätzten VRAM-Bedarf sehen. **Use next call** übernimmt alle drei Cascade-Modelle gemeinsam.

In einem privaten Nerve-Anruf kann Kiku [nach einem kurzen „mhm“ weitersprechen](../../control/docs/PIPELINES.md#short-listener-responses), ohne eine neue Antwort zu erzeugen.

[Entwicklungsplan für ein einziges Full-Duplex-Modell](../KIKU-FULL-DUPLEX-PLAN.md) · Geplant sind eine gemeinsame Stimme und Werkzeugaufrufe für Studio, Discord und Brain.

## So entsteht eine Antwort

**Cascade** wandelt Sprache in Text um, formuliert eine Antwort und liest sie vor. **Duplex** verarbeitet Audio direkt, etwa mit Haru-4B Q6_K (5,61 GB). [Stimmen vergleichen](../../VOICE-MODELS.md).

Bewege in [Brain](../../control/docs/LIVE_BRAIN.md) die Maus über eine Person, um ihre Erinnerungen zu sehen. Klicke auf eine Linie, um beide Endpunkte zu öffnen. Kiku ruft nur Erinnerungen ab, die für die Anwesenden freigegeben sind.

<details>
<summary>Erinnerungsgraph</summary>

[![Brain mit Beispieldaten. Ein Klick auf eine Linie führt zur Person oder zur verknüpften Erinnerung.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## Rundgang

Verknüpfe für einen Avatar den [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.de.md) unter **Companion → Kiku Waifu**. Die Vorschau bleibt im Anruf auf diesen Tab beschränkt. Die Kamera ist anfangs aus. [Bewegung ausprobieren](https://levox00.github.io/Kiku-Waifu/) oder [mit Kiku Waifu selbst planen](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.de.md).

<details>
<summary>Avatar einrichten</summary>

[![Kiku Waifu · Rundgang](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Discord-Funktionen

Probiere zuerst [Chat und Erwähnungen](../../control/docs/DISCORD.md#chat-and-recaps) aus. Lass bei der [Sprachmoderation](../../control/docs/UI.md#voice-moderation) **Preview only** aktiviert, während du Erkennungsfehler und Berechtigungen prüfst. [Studio erkunden](../../docs/STUDIO.md#desktop-tour).

Unter [Companion → Autonomy](../../control/docs/AUTONOMY.md) legst du pro Server fest, wann Kiku in einer Gruppe mitredet, wie sie neckt und wann sie eigene Mutes, Deafens und Kanalwechsel zurücknimmt. Autonomy ist anfangs ausgeschaltet.

Wähle unter **Discord → Moderation → Rules** einen Server, um die Rechte des Bots zu prüfen. Mit **Check permissions** öffnest du den [Berechtigungsbericht](../../control/docs/UI.md#actions-and-permissions) erneut.

## Leistungsmessung

Der Sprachtest misst die Dauer der einzelnen Schritte. Die lokale Opus-Wiedergabe misst die Zeit vom Ende der Spracheingabe bis zum ersten hörbaren Audioblock. [Auf deinem PC vergleichen](../../docs/BENCHMARKS.md#compare-on-your-system).

## Community

[Fragen](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Beispiel teilen](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Ideen](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Fehler und Wünsche](https://github.com/levox00/Kiku/issues/new/choose)

Beschreibe deine Schritte. Entferne vor dem Veröffentlichen Zugangsdaten, private Dateien und personenbezogene Angaben.

[Hilfe](../../SUPPORT.md) · [Mitmachen](../../CONTRIBUTING.md) · [Verhaltenskodex](../../CODE_OF_CONDUCT.md) · [Vertrauliche Sicherheitsmeldungen](../../SECURITY.md)

Für das Projekt gilt die [PolyForm Noncommercial 1.0.0](../../LICENSE). Modelle und externe Laufzeitumgebungen haben [eigene Lizenzen](../../LICENSING.md).

*Weiterführende Anleitungen gibt es auf Englisch oder Deutsch. Die Bedienelemente heißen hier so wie in der App.*
