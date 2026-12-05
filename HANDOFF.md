# HANDOFF – perf/qwen-orchestrator-run (Lauf 5)

Ziel: lokales Qwen-Setup (OpenCode-Orchestrator, worker-pc/fw) an diesem Fork testen und verbessern; nebenbei
Fork schneller/kuerzer machen. Claude nur Uebersicht + Zusammenfuehrung.
Build: cmake ist ueber ~/.cargo/config.toml `[env] CMAKE` gesetzt – nichts auf PATH legen, nicht danach suchen.
Abnahme immer pro Crate (`cargo test -p <crate>`), nie die ganze Workspace-Suite.
Erledigte Pakete stehen nur als Einzeiler unten; Details im Commit (`git show <hash>`).

## Offene Pakete

### P18 – Queue-Persistenz: keine 2 Queue-Kopien pro Fortschritts-Tick (Queue worker-pc, 1/2)
- Datei: crates/kopuz/src/main.rs. Grund: der use_effect (~Z.2657, `let queue_snapshot = queue.read().clone();`) laeuft bei
  JEDEM Progress-Tick (1/s), klont die ganze Queue zweimal und verwirft das Ergebnis meist (Progress ist auf 5 s quantisiert).
- (1) Neue Fn direkt ueber `fn build_queue_state_snapshot` (~Z.1236):
  `fn queue_state_position(queue: &[reader::Track], current_queue_index: usize, current_song_progress: u64, is_playing: bool) -> Option<(usize, u64)>`
  = `None` bei leerer Queue, sonst die bisherigen Zeilen fuer `current_idx` und `progress_secs` (inkl. Quantisierung) -> `Some((current_idx, progress_secs))`.
  `build_queue_state_snapshot` ruft sie auf (`let (current_idx, progress_secs) = queue_state_position(...)?;`), Rest gleich.
- (2) Effect-Rumpf nach dem `initial_load_done`-Check ersetzen durch (ALLE Signale zuerst lesen, sonst verliert der Effect Abhaengigkeiten):
```
let queue_ref = queue.read();
let shuffle_order_ref = ctrl.shuffle_order.read();
let shuffle_enabled = *ctrl.shuffle.read();
let index = *current_queue_index.read();
let progress = *current_song_progress.read();
let playing = *is_playing.read();
let unchanged = match (
    pending_queue_state_snapshot.peek().as_ref(),
    queue_state_position(&queue_ref, index, progress, playing),
) {
    (Some(p), Some((idx, secs))) => {
        p.current_queue_index == idx
            && p.progress_secs == secs
            && p.shuffle_enabled == shuffle_enabled
            && p.shuffle_order[..] == shuffle_order_ref[..]
            && p.queue[..] == queue_ref[..]
    }
    (None, None) => true,
    _ => false,
};
if unchanged {
    return;
}
let queue_state = build_queue_state_snapshot(&queue_ref, index, progress, playing, &shuffle_order_ref, shuffle_enabled);
drop(queue_ref);
drop(shuffle_order_ref);
pending_queue_state_snapshot.set(queue_state);
pending_queue_state_revision.with_mut(|revision| *revision += 1);
```
- (3) Tests am Ende von main.rs in `#[cfg(test)] mod queue_state_position_tests` (Track-Literal mit allen Feldern wie in
  crates/components/src/showcase.rs Testmodul, `duration: 100`): leer -> None; spielend 37 s -> Some((0, 35));
  pausiert 37 s -> Some((0, 37)); Index 5 bei 1 Track -> Index 0; spielend 150 s -> Some((0, 100)).
- Abnahme: `cargo test -p kopuz queue_state_position` gruen UND `cargo check -p kopuz` gruen.

### P19 – Anker-IDs: Dedupe per HashSet statt Vec::contains (Queue worker-pc, 2/2, nach P18)
- Datei: crates/kopuz/src/main.rs (~Z.1992-1997): Schleife `for (id, _) in plays { if !ids.contains(&id) { ids.push(id); } }` ->
  `let mut seen = std::collections::HashSet::new(); for (id, _) in plays { if seen.insert(id.clone()) { ids.push(id); } }`
- Abnahme: `cargo check -p kopuz` gruen.

### P20 – Suche: case-insensitive Vergleich ohne Allokation (worker-fw)
- Datei: crates/hooks/src/use_search_data.rs. Diese Fn oberhalb von `fn search_local` einfuegen (woertlich):
```
/// Case-insensitive substring test; `needle_lc` must already be lowercase.
/// ASCII text is compared without allocating; anything else falls back to
/// `to_lowercase()` so Unicode case folding stays exactly as before.
fn contains_ci(haystack: &str, needle_lc: &str) -> bool {
    if haystack.is_ascii() && needle_lc.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle_lc.as_bytes());
        n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        haystack.to_lowercase().contains(needle_lc)
    }
}
```
- Alle 13 Stellen `X.to_lowercase().contains(query)` (Z.38-43, 60-62, 91-93, 145-147) -> `contains_ci(&X, query)`.
  Nichts anderes aendern (auch nicht `seen.insert(...)`).
- Tests in `#[cfg(test)]` am Dateiende: ("Hello World","world") true; ("abc","") true; ("Ärger","ärg") true; ("abc","abd") false; ("ab","abc") false.
- Abnahme: `cargo test -p hooks contains_ci` gruen UND `cargo check -p hooks` gruen.

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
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

## Naechste Schritte fuer Qwen
(wird bei Abbruch gefuellt)
