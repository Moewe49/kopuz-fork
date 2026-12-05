# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).

## Offene Pakete

### P11 – pages: redundante Klone entfernen (Queue worker-pc)
- Befehl: `cargo clippy --fix --lib -p pages --tests --allow-dirty --allow-staged -- -A clippy::all -W clippy::redundant_clone`
- Danach: `cargo clippy -p pages --tests -- -A clippy::all -W clippy::redundant_clone` muss 0 Warnungen fuer pages zeigen
  (Rest von Hand nach Vorschlag "remove this" beheben). Nur Dateien unter crates/pages aendern.
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Melden: `git diff --stat crates/pages | tail -1`.

### P12 – components: redundante Klone entfernen (Queue worker-fw, 1/2)
- Wie P11, aber `-p components` und nur Dateien unter crates/components.
- Abnahme: `cargo check -p components` gruen UND `cargo test -p components` gruen. Melden: diff --stat-Summe.

### P13 – components: einfache Clippy-Vereinfachungen (Queue worker-fw, 2/2, nach P12)
- Befehl: `cargo clippy --fix --lib -p components --tests --allow-dirty --allow-staged -- -A clippy::all -W clippy::collapsible_if -W clippy::redundant_closure -W clippy::map_identity -W clippy::manual_clamp -W clippy::unnecessary_unwrap`
- Nur automatisch angewendete Aenderungen behalten; nichts von Hand umbauen. Nur crates/components.
- Abnahme: `cargo check -p components` gruen UND `cargo test -p components` gruen.

### P14 – scanner: Ordner-Sortierung ohne Allokation pro Vergleich (Queue worker-pc, nach P11)
- Datei: crates/reader/src/scanner.rs (~Z.170).
- `out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));` -> `out.sort_by_cached_key(|a| a.name.to_lowercase());`
- Abnahme: `cargo test -p reader` gruen.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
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
