# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).

## Offene Pakete

### P17a – pages: Config-Borrow nicht ueber await halten (worker-pc)
- Stellen: crates/pages/src/server/album.rs:423,491  artist.rs:411,487,589,662  favorites.rs:421,473  library.rs:312,392  search.rs:108,160
- Muster an jeder Stelle (Zeilennummer = Zeile mit `let conf = config.peek();`):
  `let conf = config.peek();` + naechste Zeile `if let Some(server) = &conf.server {`
  -> `let server = config.peek().server.clone();` + `if let Some(server) = &server {`
  Wird `conf.` im selben Block noch anders benutzt: genau dieses Feld ebenfalls vorher klonen
  (`let x = config.peek().x.clone();`), NIE die ganze Config klonen.
  Grund: der peek()-Borrow wird sonst ueber `.await` gehalten (.clippy.toml verbietet das; Panic-Risiko bei Writes).
- Kein `--fix`, kein `fmt`.
- Abnahme: `cargo clippy -p pages -- -A clippy::all -W clippy::await_holding_invalid_type` zeigt 0 "disallowed type" in crates/pages
  UND `cargo test -p pages` gruen. Commit nur dieser 5 Dateien: `fix: P17a no config borrow across await (pages)`.

### P17b – components: Config-Borrow nicht ueber await halten (worker-fw)
- Stellen: crates/components/src/playlist_detail.rs:401,487,562,630
- Muster an jeder Stelle (Zeilennummer = Zeile mit `let conf = config.peek();`):
  `let conf = config.peek();` + naechste Zeile `if let Some(server) = &conf.server {`
  -> `let server = config.peek().server.clone();` + `if let Some(server) = &server {`
  Wird `conf.` im selben Block noch anders benutzt: genau dieses Feld ebenfalls vorher klonen
  (`let x = config.peek().x.clone();`), NIE die ganze Config klonen.
  Grund: der peek()-Borrow wird sonst ueber `.await` gehalten (.clippy.toml verbietet das; Panic-Risiko bei Writes).
- Kein `--fix`, kein `fmt`.
- Abnahme: `cargo clippy -p components -- -A clippy::all -W clippy::await_holding_invalid_type` zeigt 0 "disallowed type"
  UND `cargo test -p components` gruen. Commit nur playlist_detail.rs: `fix: P17b no config borrow across await (components)`.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
| P11 | pages: redundante Klone entfernt, 0 redundant_clone-Warnungen (27 Dateien) | 406d592e |
| P12+P13 | components: redundante Klone + 5-Linten-Vereinfachungen (32 Dateien) | 2de53383 |
| P15 | 13 No-op-Neubindungen `let x = x;` geloescht | 5ee2632b |
| P16 | reader: doppelte Sidecar-/Ordner-Cover-Suche in eine Fn, 1 Test | 02879882 |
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
| O4 | P11-P14 clippy --fix (/fortsetzen) | Warteschlangen | ~36 min | – | 4/4 gruen nach Selbstheilung: P11-Worker setzte fremde components-Dateien zurueck -> P12/P13 neu |
| D1 | P16 direkt worker-fw | ohne Orchestrator | ~7 min | – | gruen |
| D2 | P15 direkt worker-pc, Auftrag "finde selbst" | ohne Orchestrator | >25 min abgebr. | – | 0 Aenderungen (CRLF/BOM-Analyse, Compaction) |
| D3 | P15 direkt worker-pc, exakte Zeilenliste | ohne Orchestrator | 3:30 min | – | gruen |

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
