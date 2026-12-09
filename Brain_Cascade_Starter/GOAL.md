# Ziel
Eine lokale, natürliche mehrsprecherfähige Discord-Voice-KI. Standardmäßig Cascade, zwei getrennte LLMs, CPU-Brain, 12-GiB-GPU-Budget. Persistentes, korrekt zugeordnetes, nachvollziehbares Brain mit periodischem Lernen aus neuen Transkriptionen, kontrolliertem automatischem Lernen nach Benchmarks und einer echten animierten Live-Graph-Ansicht.

## Release-Gates
1. Alle ausgewählten Modelle lokal vorhanden und ladbar.
2. Cascade-Default nach Neustart; echtes Audiostreaming und Barge-in, keine Modellkonkurrenz mit dem Audio.
3. Keine Vermischung unterschiedlicher Personen oder Scopes.
4. Persistenter Cursor und atomare Commits, Wiederanlauf ohne Duplikate.
5. Live-Graph und Person-Inspector aktualisieren sich nach echtem Commit.
6. Privacy-/Deletion-Tests bestanden und Einwilligung implementiert.
7. Modellqualität auf synthetischen mehrsprachigen, mehrsprecherfähigen Testdaten evaluiert.
8. Messwerte und bekannte Grenzen dokumentiert. Keine Aussage über 100 % Fertigstellung ohne Nachweis.
