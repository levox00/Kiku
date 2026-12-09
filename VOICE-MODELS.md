# Kiku: Voice-Modelle und Brain

Die App nutzt im Cascade-Modus vier getrennte Rollen: ASR, Dialog, TTS und den CPU-Brain-Builder. Der optionale E5-Embedding-Worker läuft ebenfalls auf der CPU. Im Duplex-Modus nutzt PersonaPlex ein eigenes Speech-to-Speech-Modell; der gemeinsame Brain-Dienst bleibt separat.

## Start und Auswahl

1. `START.cmd` startet den Bot und, wenn die vorhandene SQLite-Datenbank bereits migriert wurde, bei Bedarf auch den lokalen Brain-Dienst. Ein fehlender oder nicht migrierter Datenbestand wird dabei nicht automatisch migriert.
2. In **Models** können unterstützte Modelle einzeln heruntergeladen, ausgewählt und gemessen werden. Ein Wechsel zu einem Dialogmodell entlädt das aktive Duplexmodell; beim Wechsel zu einem Duplexmodell wird der von der App gestartete Dialogprozess beendet. Fremde Prozesse werden nicht beendet.
3. Die erste Cascade-Auswahl ist Nemotron 3.5 ASR Q8, Qwen3.5 4B Q6 und Qwen3.5 2B Q6 als CPU-Brain. Falls die Dateien noch nicht vorhanden sind, zuerst **Download** wählen. Dialog und Brain werden beim Callstart geladen; der Brain-Worker läuft ausschließlich auf CPU.
4. In **Settings → Cascade Voice** eine weibliche englische WAV-Referenz und ihren exakten Transkripttext hinzufügen, dann **Qwen3-TTS 0.6B Base** auswählen. Änderungen wirken ab dem nächsten Satz. Qwen verwendet hier satzweise Generierung; tokenweises TTS-Streaming ist nicht implementiert.
5. Für neue Erinnerungen in Duplex-Calls unter **Settings → Full-duplex memory** die zusätzliche lokale Transkription einschalten. Das persönliche Auto-Memory bleibt eine separate Einstellung und ist standardmäßig aus. Ohne Sidechannel kann der Duplex-Pfad vorhandenen freigegebenen Kontext beim Callstart lesen, aber keine neuen Transkripte erzeugen.

## Aktuell angebundene Modelle

- ASR: Parakeet TDT 0.6B v3, Nemotron 3.5 ASR 0.6B, Qwen3-ASR 0.6B und 1.7B jeweils Q8 via speech.cpp. Der bestehende Discord-Pfad arbeitet mit VAD/Segmenten; native End-to-End-Streaming-Latenz ist nicht zugesichert.
- Dialog: Qwen3.5 4B Q6_K / Q8_0, Qwen3.5 9B Q4_K_M, Qwen3 4B Instruct 2507, Gemma 3 4B IT, Ministral 3 3B Instruct und Qwen3.5 4B Heretic via llama.cpp und GPU. Nur die Qwen3.5-4B-Q6-Baseline wurde hier bisher mit echten Gewichten gemessen; die übrigen Modelle sind experimentell.
- Brain: Qwen3.5 2B Q6_K / Q8_0, Qwen3.5 0.8B, Qwen3 1.7B und 0.6B, Gemma 3 1B IT und SmolLM3 3B via llama.cpp und CPU. Nur Qwen3.5 2B Q6 wurde bisher mit echten Gewichten getestet. Der Brain-Dienst verarbeitet neue Transkripte zeitversetzt und speichert Vorschläge zunächst zur Prüfung.
- TTS: Qwen3-TTS Base 0.6B / 1.7B (englisches Referenz-WAV plus Transkript), vorhandene englische Piper-Stimmen, ZipVoice und MOSS, sofern deren jeweilige Dateien und Laufzeiten installiert sind. Die herunterladbaren Piper-Stimmen Kristin, LJ Speech und Southern English sind weibliche englische Einzelstimmen; die Datensatzlizenzen stehen im jeweiligen [Piper-Modellkatalog](https://huggingface.co/rhasspy/piper-voices). Qwen bevorzugt die GPU und fällt bei zu wenig freiem VRAM auf CPU zurück.
- Referenzbasierte Stimmen können zuerst ausgewählt werden. Bis eine passende Referenz (bei ZipVoice und Qwen Base zusätzlich deren exaktes Transkript) hinterlegt ist, ist keine Sprachausgabe möglich. Qwen VoiceDesign benötigt stattdessen eine Stimmbeschreibung.
- Embedding: das bereits vorhandene Multilingual E5 Small auf CPU. Die aktuelle semantische Suche bewertet maximal die ersten 50 aktiven, für alle aktuellen Zuhörer freigegebenen Einträge eines Snapshots. Bei Fehlern fällt sie auf die vorhandene Textsuche zurück. Ein dauerhafter Vektorindex und EmbeddingGemma sind noch nicht integriert.
- Duplex: die bestehenden PersonaPlex- und Moshika-Backends. PersonaPlex kann beim Start einen kurzen Charakter- und autorisierten Erinnerungskontext übernehmen; Moshika unterstützt diesen Prompt in der vorhandenen Runtime nicht. Modell- und Sprachunterstützung beachten.

Nicht alle weiteren in der Wunschliste genannten Modelle besitzen bereits Adapter. Modelle ohne integrierte Runtime werden nicht als lauffähig ausgegeben. Vorhandene Gewichte bleiben erhalten. Downloads verwenden feste Revisionen und prüfen für große Dateien die veröffentlichte SHA-256-Prüfsumme.

## Messungen

Benchmarks laufen lokal und nur, wenn kein Call oder Preview aktiv ist. Für ASR wird eine eigene lokale, unkomprimierte PCM- oder Float-WAV-Aufnahme benötigt. Wenn `assets/benchmark-english.wav` bereits vorhanden ist, wird diese weiterhin automatisch verwendet; sie ist nicht in jedem Paket enthalten. Alternativ `data/companion-studio/asr-benchmark.json` anlegen und dort den Dateipfad konfigurieren, zum Beispiel:

```json
{ "wavPath": "C:/Users/Example/Music/asr-test.wav" }
```

Ein relativer Pfad beginnt im Kiku-Projektordner. Die App lädt keine Testaufnahme aus dem Internet. Für vergleichbare ASR-Messungen dieselbe Aufnahme verwenden. Die Audiodauer wird aus den WAV-Daten gelesen; ungültige oder abgeschnittene Dateien werden vor dem Benchmark mit einer Fehlermeldung abgelehnt. Qwen-TTS nutzt die ausgewählte eigene Referenz. RTF ist Laufzeit / Dauer des erzeugten bzw. erkannten Audios; ein Wert unter 1 bedeutet schneller als Echtzeit. Eine einzelne Messung garantiert keine Call-Latenz. Kaltstart, freier VRAM und andere Programme beeinflussen die Ergebnisse erheblich.

Falls die isolierte Qwen-Python-Umgebung erneut eingerichtet werden muss: `powershell -ExecutionPolicy Bypass -File setup/install-qwen-tts.ps1`. Diese verwendet Python 3.12 und verändert die vorhandenen Piper-/ONNX-Umgebungen nicht.
