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
| S2 | Kandidaten server+reader+hooks+utils | – (nur lesen) | Liste datei:zeile | abgebrochen nach 11 min (Compaction), Teilliste genutzt; 1 Fehlfund (scanner.rs ist schon HashSet) | qwen-fw |

### P1 – artist-Seiten: O(n^2)-Cover-Suche + Sortier-Allokationen (worker-pc)
- Dateien: crates/pages/src/local/artist.rs, crates/pages/src/server/artist.rs. Keine anderen.
- local/artist.rs ~Z.61-66: `lib.albums.iter().find(|a| a.id == track.album_id)` in der Track-Schleife ersetzen durch
  EINE vorab gebaute `HashMap<&str, Option<PathBuf>>` (album.id.as_str() -> album.cover_path.clone()) vor der Schleife.
- local/artist.rs ~Z.93 und server/artist.rs ~Z.191: `artists.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()))`
  -> `artists.sort_by_cached_key(|a| a.0.to_lowercase())` (gleiches Ergebnis, stabil).
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Status: fertig (2026-12-05, abgenommen: check gruen,
  test 25/25 gruen; Hinweis: opusic-sys braucht cmake der VS Build Tools auf PATH, sonst Skript-Fehler).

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
- Abnahme: `cargo test -p components showcase` gruen. Status: fertig (2026-12-05, abgenommen: 5/5 Tests gruen).

### P3 – MusicBrainz: HTTP-Client wiederverwenden (worker-pc)
- Datei: crates/utils/src/musicbrainz.rs. Vorbild: crates/utils/src/lyrics.rs `fn http_client()` (~Z.655-666, OnceLock).
- ~Z.33: `reqwest::Client::builder()...build().ok()?` pro Aufruf ersetzen durch private `fn http_client() -> reqwest::Client`
  mit `static CLIENT: std::sync::OnceLock<reqwest::Client>`, gleiche Timeouts (connect 5 s, total 15 s), `.clone()` zurueck.
- Abnahme: `cargo check -p utils` gruen UND `cargo test -p utils` gruen. Status: fertig (2026-12-05, abgenommen: check gruen,
  test 31/31 gruen).

### P4 – deps: Bin-Verzeichnis nur einmal anlegen (worker-fw)
- Datei: crates/server/src/deps.rs. Vorbild: OnceLock-Muster wie in P3.
- `managed_bin_dir()` (~Z.24): Ergebnis in `static DIR: std::sync::OnceLock<PathBuf>` cachen; ProjectDirs-Aufloesung und
  `create_dir_all` nur beim ersten Aufruf. Rueckgabe weiter `PathBuf` (`.clone()`), Signatur unveraendert.
- Abnahme: `cargo check -p server` gruen UND `cargo test -p server deps` gruen.
  Status: fertig (2026-12-05, abgenommen: check gruen, test deps 1/1 gruen; eigener Test managed_bin_dir_is_cached_and_created
  in deps.rs ergaenzt; 1 vorbestehende Warnung in soundcloud/native.rs unbetaetigt).

### P4b – Korrektur P4: Verzeichnis wieder bei jedem Aufruf sicherstellen (worker-pc)
- Datei: crates/server/src/deps.rs. Grund: nach P4 legt managed_bin_dir() ein zur Laufzeit geloeschtes bin-Verzeichnis
  nicht mehr an -> yt-dlp/ffmpeg-Installation schlaegt bis zum Neustart fehl.
- In `DIR.get_or_init(...)` NUR den Pfad aufloesen (ProjectDirs + join("bin")), `create_dir_all` dort entfernen.
  Danach bei JEDEM Aufruf: `let dir = DIR.get_or_init(...).clone(); let _ = std::fs::create_dir_all(&dir); dir`.
  Doc-Kommentar entsprechend anpassen. Vorhandenen Test behalten.
- Abnahme: `cargo test -p server deps` gruen. Status: fertig (2026-12-05, abgenommen: check gruen, test deps 1/1 gruen;
  Statische-Kommentar ueber DIR mitkorrigiert).

### P5 – Activity: Plays einmal berechnen, Referenzen sortieren (worker-fw)
- Datei: crates/pages/src/local/activity.rs (Memo `track_data`, ~Z.35-63). Keine anderen.
- Statt `lib.tracks.clone()` + sort_by mit 2x `to_string_lossy().to_string()` je Vergleich:
  `let mut ranked: Vec<(u64, &Track)> = lib.tracks.iter().map(|t| (plays_of(t), t)).collect();` wobei plays =
  `conf.listen_counts.get(t.path.to_string_lossy().as_ref()).copied().unwrap_or(0)`;
  `ranked.sort_by(|(pa, a), (pb, b)| pb.cmp(pa).then_with(|| a.title.cmp(&b.title)));`
  Danach map auf `(track.clone(), plays, genre, cover_url)` mit dem vorab berechneten plays. Ergebnis-Typ unveraendert.
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Status: fertig (2026-12-05, abgenommen: check gruen,
  test 25/25 gruen).

### P6 – Home „Neuerscheinungen“: Alben nicht komplett klonen (worker-pc, nach P4b)
- Datei: crates/pages/src/local/home.rs (Memo `new_release_albums`, ~Z.126-145). Keine anderen.
- `let mut albums = lib.albums.clone();` -> `let mut albums: Vec<&_> = lib.albums.iter().collect();` (sort_by unveraendert),
  in der Schleife `unique_albums.push(album.clone());`. Rueckgabetyp (Vec mit owned Alben) unveraendert.
- Abnahme: `cargo check -p pages` gruen UND `cargo test -p pages` gruen. Status: fertig (2026-12-05, abgenommen: check gruen,
  test 25/25 gruen; erster Worker-Lauf blieb leer, Retry gruen).

### P7 – Artist-Zaehlung: HashMap statt O(n^2), Duplikat entfernen (Queue worker-pc, 1/3)
- Dateien: crates/server/src/mixes.rs, crates/server/src/recommend.rs.
- mixes.rs `fn artist_counts` (~Z.265) -> `pub(crate) fn artist_counts`; statt `counts.iter_mut().find(eq_ignore_ascii_case)`:
  `HashMap<String, (String, usize)>` mit Schluessel `name.to_ascii_lowercase()`; Wert = (zuerst gesehener Name, Anzahl)
  (`entry(key).or_insert_with(|| (name.clone(), 0)).1 += 1`). Danach in Vec<(String, usize)> und GLEICH sortieren wie bisher.
- recommend.rs `fn seed_artists` (~Z.85-104): Rumpf ersetzen durch
  `crate::mixes::artist_counts(seeds, seeds.len()).into_iter().map(|(n, _)| n).collect()` (Doc-Kommentar behalten).
- Abnahme: `cargo test -p server` gruen (bestehende seed_artists-/mixes-Tests muessen unveraendert gruen sein).
  Status: fertig (2026-12-05, abgenommen: test 134+2 gruen).

### P8 – related_artists: doppelte Linearsuche entfernen (Queue worker-pc, 2/3, nach P7)
- Datei: crates/server/src/recommend.rs, `related_artists` (~Z.110-140).
- `let known` -> `let mut known`; Bedingung `known.contains(&key) || out.iter().any(|n| n.to_lowercase() == key)` ->
  `known.contains(&key)`; direkt vor `out.push(artist.name);` die Zeile `known.insert(key);` einfuegen.
- Abnahme: `cargo test -p server` gruen.
  Status: fertig (2026-12-05, abgenommen: test 134+2 gruen).

### P9 – mixes: Sortierschluessel ohne String-Klon (Queue worker-pc, 3/3, nach P8)
- Datei: crates/server/src/mixes.rs (~Z.444-448).
- `let mut drawn: Vec<&String> = likes.iter().collect(); drawn.sort_by_key(|id| (mix64(hash_str(id) ^ day_seed), (*id).clone()));`
  -> `let mut drawn: Vec<(u64, &String)> = likes.iter().map(|id| (mix64(hash_str(id) ^ day_seed), id)).collect(); drawn.sort();`
  und Schleife `for (_, id) in drawn.into_iter().take(LIKED_ANCHORS)`. Gleiche Reihenfolge wie vorher.
- Abnahme: `cargo test -p server` gruen.
  Status: fertig (2026-12-05, abgenommen: test 134+2 gruen). Hinweis: P7-P9 teilen mixes.rs/recommend.rs, daher ein
  gemeinsamer Commit fuer alle drei.

### P10 – Suche: Bibliothek bei leerer Anfrage nicht klonen (Queue worker-fw)
- Datei: crates/hooks/src/use_search_data.rs (~Z.419-424, `let (tr, al) = { ... }`).
- Wenn `query.trim().is_empty()`: `(Vec::new(), Vec::new())`, sonst wie bisher klonen. Rest (async-Block, frueher return)
  unveraendert lassen.
- Abnahme: `cargo check -p hooks` gruen UND `cargo test -p hooks` gruen.
  Status: fertig (2026-12-05, abgenommen: check gruen, test 32/32 gruen).

## Messungen Orchestrator
| Lauf | Aufgabe | Worker | Dauer | Ergebnis |
|------|---------|--------|-------|----------|
| Scout | S1/S2 Kandidaten (Agent plan) | qwen-pc / qwen-fw | 7 min / >11 min (abgebrochen) | 8 Funde / Teilliste; beide liefen in Auto-Compaction |
| Scout2 | Agent scout (Schrittlimit) server / player+hooks+kopuz | qwen-pc / qwen-fw | 6,5 min / >16 min (abgebrochen) | PC: 6 verifizierte Funde, 0 Fehlfunde; FW: Compaction, zu langsam fuer offene Suche |
| O1 | P1-P4, 2 Runden paarweise | orchestrator(pc) -> worker-pc + worker-fw | 15:45 min (R1 ~10, R2 ~5) | 4/4 gruen, 0 Korrekturen; Claude-Review: 1 Regression (P4) -> P4b; Auslastung PC 52 %, FW 68 % |
| O2 | P4b,P5,P6 per /fortsetzen (Runden) | dito | 16:40 min | 3/3 gruen; FW nur 12 % belegt (Barriere + P6 hinter P4b) |
| O2 | P4b+P5 parallel, dann P6 | orchestrator(pc) -> worker-pc (P4b) + worker-fw (P5), worker-pc (P6) | 2 Runden | 3/3 gruen; P6 erster Lauf leer -> Retry gruen |
| O3 | P7-P9 (Queue worker-pc) + P10 (worker-fw), Warteschlangen-Modus | orchestrator(pc) -> worker-pc + worker-fw parallel | 1 Runde | 4/4 gruen, 0 Korrekturen |

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
