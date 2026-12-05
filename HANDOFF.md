# HANDOFF – perf/qwen-round2 (Lauf 6, baut auf perf/qwen-orchestrator-run / PR #6 auf)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).
Stand 2026-12-06: 18 perf/fix/refactor-Commits, 69 Dateien, `cargo check --workspace --all-targets` gruen,
467 Tests gruen (pages, components, utils, server, reader, hooks, kopuz, player, config). Branch ist nicht gepusht.

## Offene Pakete

### P21 – embed: Vektor-Store nicht im async-Executor laden (worker-pc, direkt)
- Datei: crates/embed/src/job.rs, Fn `analyse` (~Z.139-141). Vorbild: dieselbe Datei Z.191 (`tokio::task::block_in_place`).
- `let mut store = VectorStore::load(&paths.store, N_STYLES).map_err(|e| format!("vector store: {e}"))?;` ->
  `let mut store = tokio::task::block_in_place(|| VectorStore::load(&paths.store, N_STYLES)).map_err(|e| format!("vector store: {e}"))?;`
  und die naechste Zeile `let mut labels = server::mixes::load_labels(&paths.labels);` ebenso in `tokio::task::block_in_place(|| ...)`.
- Abnahme: `cargo check -p embed --features job` gruen UND `cargo test -p embed --features job` gruen.
  Commit nur job.rs: `perf: P21 load vector store off the async executor`.

### P22 – pages: automatische Clippy-Vereinfachungen (worker-fw, direkt)
- Befehl genau so: `cargo clippy --fix --lib -p pages --allow-dirty --allow-staged -- -A clippy::all -A unused_variables -W clippy::collapsible_if -W clippy::redundant_closure`
- Nur Aenderungen unter crates/pages behalten (`git status` pruefen; fremde Dateien NICHT zuruecksetzen, nur melden).
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Commit nur crates/pages: `refactor: P22 clippy collapsible_if/redundant_closure (pages)`.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
| P20 | hooks: Suche contains_ci ohne Allokation fuer ASCII (13 Stellen, 5 Testfaelle) | 2bcbc275 |
| P18+P19 | kopuz: Queue-Snapshot nur bei echter Aenderung + Anker-IDs per HashSet (5 Tests) | f91a8e26 |
| P11 | pages: redundante Klone entfernt, 0 redundant_clone-Warnungen (27 Dateien) | 406d592e |
| P12+P13 | components: redundante Klone + 5-Linten-Vereinfachungen (32 Dateien) | 2de53383 |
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
| Review | Claude-Workflow, 3 Blickwinkel + Verifikation, ganzer Diff | – | 1,5 min | – | 0 bestaetigte Defekte, 4 widerlegte Randfaelle |

## Naechste Schritte fuer Qwen
Kandidaten aus Scout3/4 – vor dem Start von Claude (oder einem PC-Scout) mit exakten `datei:zeile` + Abnahme in
"Offene Pakete" ausformulieren lassen (nie "finde selbst" an einen Worker geben):
1. crates/hooks/src/use_search_data.rs ~Z.427: ganze Library wird vor jeder (nicht-leeren) Suche geklont -> Arc/Memo.
2. crates/reader/src/metadata.rs ~Z.194 und ~Z.570: `library.albums.iter().find(|a| a.id == album_id)` pro Track beim Scan
   -> Album-Index (HashMap id -> usize) in Library oder im Scanner.
3. crates/hooks/src/use_library_items.rs ~Z.54-79: Sortier-Keys (lowercase) bei jeder Library-Aenderung neu berechnet.
4. crates/embed/src/job.rs ~Z.139: `VectorStore::load` (MB-gross, sync) direkt im async `analyse` -> spawn_blocking.
5. crates/components/src/track_list_view.rs ~Z.64-71: 8 Klone von `props.tracks` pro Render -> ein Arc.
6. crates/components/src/normal|modern/showcase.rs: `Path::exists()` je Track im Render (all_downloaded).
7. Rest-Clippy (nicht automatisch): collapsible_if in pages, `holding ... across await` ist erledigt.
Nicht machen (geprueft): radio/registry.rs tokio::fs (kein fs-Feature, WASM), reader/scanner.rs existing_paths (ist HashSet).
