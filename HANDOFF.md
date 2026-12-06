# HANDOFF – perf/qwen-round3 (Lauf 7, baut auf perf/qwen-round2 / PR #7 auf)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).
Stand 2026-12-06: 18 perf/fix/refactor-Commits, 69 Dateien, `cargo check --workspace --all-targets` gruen,
467 Tests gruen (pages, components, utils, server, reader, hooks, kopuz, player, config). Branch ist nicht gepusht.

## Offene Pakete

### P23 – track_list_view: Track-Liste einmal statt 8x pro Render kopieren (worker-pc, direkt)
- Datei: crates/components/src/track_list_view.rs.
- Z.64-71 (8 Zeilen `let tracks_xxx = props.tracks.clone();`) ersetzen durch:
  `let tracks = std::sync::Arc::new(props.tracks.clone());` und darunter dieselben 8 Namen als `let tracks_xxx = tracks.clone();`
- Stellen, die einen `Vec<Track>` brauchen, auf `(*tracks_xxx).clone()` umstellen: ~Z.126 und ~Z.128 (`play_queue_shuffled(tracks_play_all.clone())`
  / `play_queue_linear(tracks_play_all.clone())`) und ~Z.132 (`ctrl.queue.set(tracks_play.clone())`). `.iter()`/`.get()` bleiben unveraendert.
- Abnahme: `cargo check -p components` gruen UND `cargo test -p components` gruen. Fehler in FREMDEN Crates: 60 s warten, einmal wiederholen.
  Commit nur diese Datei: `perf: P23 share track list via Arc in track_list_view`.

### P24 – player: automatische Clippy-Vereinfachungen (worker-fw, direkt)
- ZUERST (Befund aus Eskalation 02:14, vorbestehender Fehler): crates/config/Cargo.toml Z.7 `serde = "1.0"` ->
  `serde = { workspace = true }` (Workspace definiert serde mit derive-Feature). Danach muss `cargo check -p config` gruen sein.
  Diese Zeile als eigenen Commit: `fix: config builds standalone (serde derive via workspace)`.
- Befehl genau so: `cargo clippy --fix --lib -p player --allow-dirty --allow-staged -- -A clippy::all -A unused_variables -W clippy::collapsible_if -W clippy::redundant_clone -W clippy::needless_borrow`
- Nur Aenderungen unter crates/player behalten; fremde Dateien NICHT zuruecksetzen, nur melden.
- Abnahme: `cargo check -p player` gruen UND `cargo test -p player` gruen. Commit nur crates/player: `refactor: P24 clippy simplifications (player)`.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
| P20 | hooks: Suche contains_ci ohne Allokation fuer ASCII (13 Stellen, 5 Testfaelle) | 2bcbc275 |
| P18+P19 | kopuz: Queue-Snapshot nur bei echter Aenderung + Anker-IDs per HashSet (5 Tests) | f91a8e26 |
| P11 | pages: redundante Klone entfernt, 0 redundant_clone-Warnungen (27 Dateien) | 406d592e |
| P12+P13 | components: redundante Klone + 5-Linten-Vereinfachungen (32 Dateien) | 2de53383 |
| P21 | embed: Vektor-Store/Labels per block_in_place statt im async-Executor laden | d299cee9 |
| P22 | pages: clippy collapsible_if/redundant_closure (14 Dateien, -21 Zeilen) | 7856ba37 |
| P15 | 13 No-op-Neubindungen `let x = x;` geloescht | 5ee2632b |
| P17a/b | Config-Borrow nicht mehr ueber await gehalten (16 Stellen, pages+components) | 4ea61547, b1b3e75e |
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
| D4 | P17a/P17b direkt, crate-getrennt (pages / components) | ohne Orchestrator | ~11 min | – | 2/2 gruen |
| Scout3/4 | Agent scout (PC) reader+config+radio+embed / player+hooks+kopuz | – | 7 / 9 min | – | 6 + 5 verifizierte Funde |
| O5 | P18-P20 (/fortsetzen), inkl. neuer Logik P18 | Warteschlangen | 10:17 min | 73 / 56 / 4 % | 3/3 gruen, 0 Korrekturen |
| D5/D6 | P21 (PC) + P22 (FW) direkt, mit guard.ts + watchdog.ps1 (ereignisgesteuert) | ohne Orchestrator | 3:30 / 6:30 min | – | 2/2 gruen, 0 Guard-Eingriffe, DONE-Ereignis sofort beim Supervisor |
| Review | Claude-Workflow, 3 Blickwinkel + Verifikation, ganzer Diff | – | 1,5 min | – | 0 bestaetigte Defekte, 4 widerlegte Randfaelle |

## Setup seit Lauf 6
- Supervisor startet `C:i\scripts\watchdog.ps1` (Monitor) statt fester Wartezeiten; OpenCode-Plugin
  `~/.config/opencode/plugins/guard.ts` erkennt Loops/Stillstand/vollen Kontext und gibt Workern das Tool `escalate`.
- Agenten ohne Denkphase getestet und verworfen (mehr Tool-Runden, langsamer): ~/.config/opencode/agents.experiments/README.txt.

## Naechste Schritte fuer Qwen
Kandidaten aus Scout3/4 – vor dem Start von Claude (oder einem PC-Scout) mit exakten `datei:zeile` + Abnahme in
"Offene Pakete" ausformulieren lassen (nie "finde selbst" an einen Worker geben):
1. crates/hooks/src/use_search_data.rs ~Z.427: ganze Library wird vor jeder (nicht-leeren) Suche geklont -> Arc/Memo.
2. crates/reader/src/metadata.rs ~Z.194 und ~Z.570: `library.albums.iter().find(|a| a.id == album_id)` pro Track beim Scan
   -> Album-Index (HashMap id -> usize) in Library oder im Scanner.
3. crates/hooks/src/use_library_items.rs ~Z.54-79: Sortier-Keys (lowercase) bei jeder Library-Aenderung neu berechnet.
5. crates/components/src/track_list_view.rs ~Z.64-71: 8 Klone von `props.tracks` pro Render -> ein Arc.
6. crates/components/src/normal|modern/showcase.rs: `Path::exists()` je Track im Render (all_downloaded).
7. Rest-Clippy: collapsible_if/redundant_closure in pages erledigt (P22); components/player/utils noch offen.
Sonnet-Kandidat (Design, nicht an Qwen): reader-Scan ist O(n^2) - `Library::add_track` (models.rs ~Z.210) sucht per
`tracks.iter().position(path)` und metadata.rs Z.212/576 per `albums.iter().find(id)` pro gescanntem Track. Braucht Index in Library,
der bei allen Mutationen konsistent bleibt (viele Stellen aendern lib.tracks direkt) -> erst Design, dann Pakete.
Nicht machen (geprueft): radio/registry.rs tokio::fs (kein fs-Feature, WASM), reader/scanner.rs existing_paths (ist HashSet).
