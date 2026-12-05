# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Status: 2026-12-05, Budget GRUEN. Ziel des Users: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an
diesem Fork testen und verbessern; nebenbei Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake der VS Build Tools auf PATH (siehe Lauf 4). Abnahme immer pro Crate, nie die ganze Workspace-Suite noetig.

## Setup-Aenderungen (lokal, nicht im Repo)
- ~/.config/opencode/agents/orchestrator.md: Regel 4 auf 1 Slot je Rechner (max 1 worker-pc + 1 worker-fw parallel).
- worker-pc/fw.md: Testbefehl sprachneutral (Rust `cargo test -p`), Bash-Timeout 600000. Backup: agents.bak-20261205b.

## Pakete
| ID | Ziel | Dateien | Abnahme | Status | Worker |
|----|------|---------|---------|--------|--------|
| S1 | Kandidaten pages+components | – (nur lesen) | Liste datei:zeile | fertig (7 min, 8 Funde, von Claude stichprobengeprueft) | qwen-pc |
| S2 | Kandidaten server+reader+hooks+utils | – (nur lesen) | Liste datei:zeile | in Arbeit (Qwen FW, plan) | qwen-fw |

### P1 – artist-Seiten: O(n^2)-Cover-Suche + Sortier-Allokationen (worker-pc)
- Dateien: crates/pages/src/local/artist.rs, crates/pages/src/server/artist.rs. Keine anderen.
- local/artist.rs ~Z.61-66: `lib.albums.iter().find(|a| a.id == track.album_id)` in der Track-Schleife ersetzen durch
  EINE vorab gebaute `HashMap<&str, Option<PathBuf>>` (album.id.as_str() -> album.cover_path.clone()) vor der Schleife.
- local/artist.rs ~Z.93 und server/artist.rs ~Z.191: `artists.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()))`
  -> `artists.sort_by_cached_key(|a| a.0.to_lowercase())` (gleiches Ergebnis, stabil).
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Status: offen.

### P2 – showcase-Sortierung ohne Track-Klone (worker-fw)
- Datei: crates/components/src/showcase.rs. Keine anderen (Aufrufer bleiben unveraendert, Signaturen der pub fns gleich).
- Neue private Fn `fn sort_indices<'a>(len: usize, get: impl Fn(usize) -> &'a Track, sort_state: SortState) -> Vec<usize>`
  mit der bisherigen Logik aus sorted_track_indices. Bei Title/Artist/Album die Kleinbuchstaben-Schluessel EINMAL vorab
  berechnen (`Vec<String>`, Index = Trackindex) und im sort_by vergleichen; Duration wie bisher; Gleichstand -> Index.
- `sorted_track_indices` = `sort_indices(tracks.len(), |i| &tracks[i], sort_state)`;
  `sorted_track_pairs` = `sort_indices(tracks.len(), |i| &tracks[i].0, sort_state)` + `.map(|i| tracks[i].clone())`
  (kein `tracks_for_sorting`-Vec mehr). `compare_text` entfernen, falls unbenutzt.
- Neue Tests in `#[cfg(test)] mod tests` am Dateiende (Hilfsfn baut Track mit allen Feldern):
  1) Title Asc ["b","A","c"] -> Indizes [1,0,2]; 2) Title Desc -> [2,0,1]; 3) sort_state None -> [0,1,2];
  4) gleiche Titel "x","X" Asc -> Originalreihenfolge [0,1]; 5) sorted_track_pairs liefert dieselbe Reihenfolge wie 1).
- Abnahme: `cargo test -p components showcase` gruen. Status: offen.

## Messungen Orchestrator
| Lauf | Aufgabe | Worker | Dauer | Ergebnis |
|------|---------|--------|-------|----------|

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
