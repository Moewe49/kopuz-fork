# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).

## Offene Pakete

### P15 – No-op-Neubindungen entfernen (worker-pc, direkt)
- Finden: grep-Tool mit Regex `^\s*let ([a-z_][a-z0-9_]*) = ;` in crates/ (NICHT crates/reader). Nur Zeilen OHNE `mut`.
- Jede gefundene Zeile `let x = x;` ersatzlos loeschen (ist ein No-op). `let mut x = x;` NICHT anfassen.
- Ausserdem in denselben Dateien `feld: feld,` (gleicher Name links/rechts in Struct-Literalen/Props) -> `feld,`.
- Kein `cargo fix`/`--fix`/`fmt`. Danach betroffene Crates pruefen.
- Abnahme: `cargo check -p pages -p components -p hooks -p kopuz` gruen UND `cargo test -p pages -p components -p hooks` gruen.
  Dann nur die geaenderten Dateien committen: `perf: P15 remove no-op rebindings`.

### P16 – reader: doppelte Cover-Suche zusammenfassen (worker-fw, direkt)
- Datei: crates/reader/src/metadata.rs. Die zwei identischen Closures `track_path.parent().and_then(|parent| { stem ... ["jpg","jpeg","png","webp"] ... find_folder_cover(parent) })`
  (~Z.202-214 in `read` und ~Z.574-586 in `read_with_symphonia`) in EINE private Fn
  `fn sidecar_or_folder_cover(track_path: &Path) -> Option<PathBuf>` mit demselben Rumpf auslagern; beide Stellen rufen sie auf.
- Test in metadata.rs `#[cfg(test)]` (KEIN tempfile; Vorbild crates/reader/src/utils.rs:133 `std::env::temp_dir()` + eindeutiger Name, am Ende aufraeumen): Ordner mit `song.flac` und `song.jpg` -> liefert Pfad zu `song.jpg`.
- Abnahme: `cargo test -p reader` gruen. Dann nur metadata.rs committen: `refactor: P16 dedupe cover lookup in reader`.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
| P11 | pages: redundante Klone entfernt, 0 redundant_clone-Warnungen (27 Dateien) | 406d592e |
| P12+P13 | components: redundante Klone + 5-Linten-Vereinfachungen (32 Dateien) | 2de53383 |
| P14 | scanner: sort_by_cached_key statt sort_by mit Allokation | a099bab5 |
| P1 | artist-Seiten: Cover-Lookup per HashMap statt O(n^2), sort_by_cached_key | d898e4d8 |
| P2 | showcase: Sortierung ueber Indizes ohne Track-Klone, Keys einmal lowercased, 5 Tests | 081e793d |
| P3 | musicbrainz: OnceLock-HTTP-Client | 15478044 |
| P4+P4b | deps: Bin-Pfad gecacht, Verzeichnis weiter bei jedem Aufruf sichergestellt, 1 Test | 2f929443, 6a314396 |
| P5 | activity: Plays einmal je Track, Sortierung ueber Referenzen | 3d201948 |
| P6 | home Neuerscheinungen: kein Klon aller Alben | 7a4f15b4 |
| P7-P9 | server: artist_counts per HashMap + Duplikat seed_artists entfernt, related_artists ohne Linearsuche, pick_anchors ohne String-Klon | 02dc2851 |
| P10 | Suche: Bibliothek bei leerer Anfrage nicht klonen | d58b6946 |

## Messungen Orchestrator
| Lauf | Aufgabe | Modus | Dauer | Auslastung PC/FW/keiner | Ergebnis |
|------|---------|-------|-------|-------------------------|----------|
| S1/S2 | Kandidatensuche (Agent plan) | – | 7 min / >11 min abgebr. | – | Compaction bei beiden; 1 Fehlfund |
| Scout2 | Kandidatensuche (Agent scout) | – | 6,5 min / >16 min abgebr. | – | PC 6 Funde, 0 Fehlfunde; FW zu langsam fuer offene Suche |
| O1 | P1-P4 | Runden (paarweise) | 15:45 min | 52 / 68 / 16 % | 4/4 gruen; Review: 1 Regression -> P4b |
| O2 | P4b,P5,P6 (/fortsetzen) | Runden | 16:40 min | 81 / 12 / 12 % | 3/3 gruen; 1 leere Worker-Antwort -> Retry |
| O3 | P7-P10 (/fortsetzen) | Warteschlangen | 10:30 min | 90 / 46 / 7 % | 4/4 gruen, 0 Korrekturen |

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
