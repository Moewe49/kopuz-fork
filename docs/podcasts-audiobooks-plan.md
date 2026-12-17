# Podcasts + Hörbücher – Design und Arbeitspakete (Runde 14, Welle 2)

Stand: Schnittstellen und Abnahmetests sind committet (`todo!()`-Rümpfe). Neue Tests: **285**, davon 6 grün (bereits
implementierte Helfer, sie müssen grün bleiben) und **279 rot** – das ist der Auftrag an die Worker. Alle Crates
kompilieren (`cargo check -p kopuz`, `cargo test --no-run` für config/reader/player/hooks/server).

Regeln dieser Runde: nie `cargo fmt` crate-weit; neue Dateien nur mit `rustfmt --edition 2024 <datei>`. Spoken-Inhalte
landen nie in der Musikbibliothek und nie in der Musik-Statistik.

## 1. Entscheidungen

| Frage | Entscheidung | Warum / Folge |
|---|---|---|
| Feed-Parser | `quick-xml =0.39.4` (steht schon in `Cargo.lock`, kommt über `wayland-scanner`; reines Rust, wasm-tauglich) + eigener Parser (`reader::podcast::feed`) | Kein neuer Crate im Baum. Die Podcast-Tags (`itunes:*`, `podcast:chapters`, Atom-Enclosure) und das Härten gegen feindliche Feeds wären mit `feed-rs`/`rss` ohnehin Handarbeit. **Nicht gegen crates.io geprüft** (in dieser Sitzung keine Abfrage); wer `feed-rs` evaluieren will, ersetzt nur `parse_feed` – die Tests bleiben. |
| Datumsformate | Handparser `podcast::date` (RFC 2822 + RFC 3339/ISO, `itunes:duration`) | `chrono` ist im Lockfile, aber nicht in `reader`; ~100 Zeilen reichen, voll testbar. |
| Typen | Persistierte Typen in `config` (`config::podcast`, `config::audiobook`, `config::spoken`), Logik in `reader` | Wie bei Smart Playlists: `config` ist die unterste Schicht, `player` kennt nur `config`. |
| Speicherort | **Pro Profil**: Abos, Episodenlisten, Fortschritt (`profiles/<id>/spoken/…`). **Geteilt**: Hörbuch-Katalog `audiobooks.json` (Dateien liegen auf diesem Rechner), Einstellungen `AppConfig::spoken` | Wer was hört, gehört zur Person; was auf der Platte liegt, nicht. Downloads liegen **nicht** im Config-Ordner: `<download_dir>/Podcasts/<profil>/<feed>/<datei>` |
| Queue-Anbindung | Kein neues Feld in `Track` (wird in über 25 Dateien gebaut). `Track::album_id` = `SpokenRef::to_key()` (`spoken:podcast:<feed>:<ep>` / `spoken:book:<buch>:<datei-index>`). Podcast-Pfad `podcast:<feed>:<ep>` wird beim Abspielen zu Datei oder Stream-URL aufgelöst (wie `jellyfin:…`); Hörbuchdateien haben ihren echten Pfad | Musik-Wiedergabe bleibt unberührt; `reader::spoken::spoken_ref(track)` ist die eine Frage „ist das gesprochen?“ |
| Statistik | **Schreib-Gate**: Hörbuch/Podcast schreiben nie in `listen_counts`, `play_history`, `recently_played`, `plays.jsonl`, Scrobble. Zusätzlich: Hörbuchordner werden vom Musik-Scan ausgeschlossen (`is_in_spoken_root`); Hörbücher stehen nie in `Library.tracks` | Dann sieht For You / Rediscover / Smart Playlists / Mixes nie etwas Gesprochenes, ohne dass jeder Konsument filtern muss. |
| Gapless / Crossfade | Aus bei jedem Übergang von/zu Gesprochenem (`hooks::spoken_policy::{gapless_allowed_for, crossfade_seconds_for}`) | Zusätzliches Gate vor `gapless_wanted` / `should_crossfade`, bestehende Logik bleibt. |
| Geschwindigkeit Desktop | Eigene WSOLA-Zeitdehnung (`player::speed::Stretcher`) zwischen Resampler und Ring-Puffer; Tonhöhe bleibt | Kein DSP-Crate im Lockfile; C++-Crates würden den Android-CI-Build belasten. **Fallback**, falls WSOLA scheitert: lineares Resampling (Tonhöhe ändert sich) – dann nur den Test `pitch_is_preserved` streichen. |
| Geschwindigkeit Android / Web | ExoPlayer `PlaybackParameters(speed, 1f)` per JNI; Web `HtmlAudioElement.playbackRate` + `preservesPitch` | Beides ohne eigenen DSP. Kotlin nur per CI prüfbar → Sonnet. |
| Kapitel Podcast | `podcast:chapters`-URL steht in `Episode::chapters_url`; JSON wird beim Abspielen geholt (`server::podcast::fetch_chapters`) | Feeds bleiben klein. |
| Kapitel Hörbuch | m4b/m4a `chpl`-Box (`audiobook::mp4`); sonst eine Kapitel je Datei | QuickTime-Textspur (Apple-Books-Stil) und ID3-CHAP: **nicht in v1**. |
| Zeichensatz | UTF-8, ungültige Bytes verlustbehaftet | Feeds in ISO-8859-1 ohne UTF-8 zeigen evtl. falsche Zeichen; `quick-xml`-Feature `encoding` wäre die spätere Lösung. |

## 2. Architektur

```
config  ── spoken.rs (Settings, Speed-Helfer, SpokenRef, SpokenPaths, Store-I/O)
        ├─ podcast.rs   (Subscription, Episode, Chapter, EpisodeProgress, EpisodeList)
        └─ audiobook.rs (BookProgress, Bookmark)
reader  ── podcast/  ids date text url_policy feed opml chapters merge paths state   (alles rein, kein I/O)
        ├─ audiobook/ group chapters mp4 scan  (+ Typen Book, BookFile, BookLibrary)
        └─ spoken.rs  (Track-Bau, „ist gesprochen?“, Scan-Ausschluss, „Weiterhören“-Regal)
player  ── speed.rs   (Stretcher + media_position_micros; rein) → später in player.rs eingehängt
server  ── podcast.rs (build_client, fetch_limited, download_enclosure, subscribe, refresh_feed, fetch_chapters)
hooks   ── spoken_policy.rs (rein) → später Controller-Verdrahtung, Store-Hook, Hintergrund-Refresh
pages / components / kopuz_route / kopuz (main.rs)  → UI (Abschnitt 6)
```

Datenfluss Abonnieren: UI → `server::podcast::subscribe` (URL prüfen → laden mit Limits → `parse_feed` →
`subscription_from_feed` + `merge_episodes`) → Hook schreibt `subscriptions.json` + `episodes/<feed>.json`.
Abspielen: UI → `reader::spoken::episode_track` → `PlayerController` (Queue) → Auflösung `podcast:`-Pfad →
Datei (Download) oder Stream → Player (Speed-Stage) → Fortschritt alle 10 s in `progress.json` (`SaveThrottle`).

## 3. Datenmodell und Dateien

```
<config>/config.json                         AppConfig.spoken  (SpokenSettings: Speed, Skip, Smart-Rewind, Auto-Delete, Intervall, Hörbuchordner, Download-Ordner)
<config>/audiobooks.json                     BookLibrary { books: [Book] }          (geteilt, vom Scanner)
<config>/profiles/<id>/spoken/subscriptions.json   SubscriptionList
<config>/profiles/<id>/spoken/progress.json        SpokenProgress { episodes: {SpokenRef-Key → EpisodeProgress}, books: {book_id → BookProgress} }
<config>/profiles/<id>/spoken/episodes/<feed_id>.json  EpisodeList (Metadaten, neueste zuerst, max. `max_episodes_per_feed`)
<download_dir>/Podcasts/<profil>/<feed_id>/<yyyy-mm-dd>-<titel>-<id8>.<ext>   Downloads (EpisodeProgress.download.file_name)
```

* Alle Dateien: JSON, `atomic::write_atomic`, `version`-Feld, unbekannte Felder werden toleriert, neuere Version wird nie überschrieben
  (`StoreError::TooNew`), kaputte Datei → `Corrupt` (nichts wird gelöscht).
* `progress.json` ist klein und wird oft geschrieben (alle 10 s, bei Pause/Seek/Titelwechsel/Beenden); Episodenlisten nur bei Refresh.
* Ids: `feed_id` = FNV-1a-64 der normalisierten Feed-URL, `episode_id` = FNV-1a-64 der GUID (je 16 Hex-Zeichen, pfadsicher).
* Profil löschen entfernt `profiles/<id>/` samt `spoken/`; Downloads in `<download_dir>/Podcasts/<id>/` räumt der Store-Hook (SP-H4) mit auf.
* Episoden-Status: `Unplayed` / `InProgress` (Position ≥ 5 s) / `Played`. „Gespielt“ = bei bekannter Dauer höchstens 30 s Rest.
  Wiederhören eines gespielten Eintrags macht ihn nie wieder „ungespielt“; `resume_position` ist dann 0.
* Hörbuch-Position: `BookProgress { file_index, offset_secs }`; global/lokal umrechnen mit `audiobook::chapters::{locate, global_position}`.

## 4. Einhängen in den Controller (für Sonnet-Paket SP-H2)

Konkrete Stellen (Stand dieses Branches):

* `hooks/src/use_player_controller/playback.rs:71 play_track_local_engine` – dort wird per Schema entschieden (`radio`, `soundcloud`, Server…). Neues
  Schema `podcast`: heruntergeladene Datei → wie lokale Datei (`play_local_file`), sonst Stream (`stream.rs:78 resolve_stream_source`, `RangeStreamSource`
  aus `utils`). Tracking-Weiterleitungen (Podtrac/Chartable) können Range-Anfragen stören: finale URL einmal auflösen und cachen.
* `hooks/src/use_player_controller/gapless.rs classify_source` – `podcast` ist nie verkettbar; zusätzlich `spoken_policy::gapless_allowed_for` vor `gapless_wanted`.
* `playback.rs:118 new_play_request` / `should_crossfade` – Crossfade-Dauer über `spoken_policy::crossfade_seconds_for`.
* Fortsetzen: vorhandener Mechanismus `pending_resume` (`use_player_controller.rs:352`, `:419 set_pending_resume_for_track`) mit `resume_position` /
  `rewound_position` (Smart-Rewind nach Pause) füttern.
* Fortschritt: nach jedem Positions-Tick `record_position` + `SaveThrottle::due`; `force` bei Pause/Seek/Wechsel/Beenden.
* Statistik-Gate: `use_player_task.rs:117 record_play` und die drei `listen_counts`-Stellen (~558, ~1056, ~1134), `record_skip` (~595),
  `recently_played`-Pflege und `scrobbling.rs` → vorher `reader::spoken::counts_as_music_listen(&track)` bzw. `spoken_policy::policy_for(kind).count_as_music_listen`.
  (Paket SP-H3: Claude liefert die exakte Fundstellenliste per `grep`, Qwen setzt um.)
* Android: `hooks/src/android_exo.rs resolve_item` kennt nur Server-Quellen; ein `podcast:`-Zweig (Datei-URI oder http-URL) und `setPlaybackParameters`
  per JNI (`player::systemint`) gehören ins selbe Paket wie die Kotlin-Änderung (SP-P4).
* Schlafmodus: `SleepAfter::EndOfTrack` bedeutet bei Gesprochenem „Ende der Episode / Datei“. Neue Variante `EndOfChapter` (SP-H6). `Deadline` bleibt Wanduhrzeit
  (unabhängig von der Geschwindigkeit). Beim Fortsetzen nach dem Timer greift Smart-Rewind.
* `ListenTracker` (hooks/sleep_timer.rs) vergleicht Positions-Deltas mit der Wanduhr: bei Speed ≠ 1 wächst die Position schneller als die Wanduhr.
  Für Gesprochenes wird der Tracker nicht benutzt (Gate); im Review (SP-X1) prüfen, dass er auch nirgends indirekt läuft.

## 5. Wiedergabe-Geschwindigkeit

* Bereich 0,5–3,0, Raster 0,05 (`config::spoken::clamp_speed`), Presets `SPEED_PRESETS`, Chip-Beschriftung `format_speed`.
* Wirksame Geschwindigkeit: Eintrag → Show → Default (`spoken_policy::effective_speed`); Musik immer 1,0. Gemerkt wird pro Episode/Buch
  (`EpisodeProgress.speed`, `BookProgress.speed`) und pro Show (`Subscription.speed`).
* Desktop: `Stretcher` sitzt in der Decoder-Schleife direkt vor `write_all` (`player.rs` ~1625): `decode → resample → stretch → Ring → cpal (EQ, Lautstärke)`.
  Bei 1,0 ist die Stufe ein Durchreichen. Der Ring enthält Ausgabezeit; die gemeldete **Position muss Medienzeit** sein:
  `media_position_micros(anker_micros, abgespielte_ausgabe_micros, speed)`. Geschwindigkeitswechsel = Re-Anker wie ein Seek (Ring leeren,
  `reset()`, an aktueller Medienposition mit neuer Geschwindigkeit neu starten; kurzer Knackpunkt akzeptiert).
* Gapless-Grenzen und `consumed_samples` bleiben in der Ausgabe-Domäne und brauchen keine Änderung (Gesprochenes ist ohnehin nie gapless).
* Verträge des `Stretcher` (Tests): Länge ≈ Eingang/speed (±2 %), Tonhöhe bleibt (440 Hz ±3 %), Pegel ±15 %, 1,0 = bit-genau, Stereo bleibt getrennt,
  Wechsel mitten im Strom ohne Knacks, Latenz ≤ 200 ms, deterministisch.

## 6. UI-Skizze

`kopuz_route::Route` ist ein einfaches Enum; neue Varianten **`Podcasts`, `Podcast`** (Detail, gewählte Feed-Id im Zustand wie bei Album/Artist),
**`Audiobooks`, `Audiobook`**. Seitenleiste (`components/src/sidebar.rs`): zwei neue Einträge (Icons Mikrofon/Buch), per Einstellung ausblendbar; Platzierung auf Android klärt SP-U1.

| Seite / Teil | Inhalt |
|---|---|
| **Podcasts** (`pages/src/podcasts.rs`) | Raster der Abos (Cover, Titel, Badge „n neu“); „+ Hinzufügen“ (URL-Feld, Einfügen, Fehlertexte für ungültige URL / kein Feed / Netzfehler); „OPML importieren / exportieren“ (`rfd`, Desktop); „Alle aktualisieren“; Leerzustand mit Hinweis. |
| **Podcast-Detail** (`pages/src/podcast_show.rs`) | Kopf (Cover, Titel, Autor, Beschreibung als **reiner Text**, Abbestellen), Schalter Auto-Download / Auto-Löschen (Override) / Geschwindigkeit; Episodenliste (Abspielen, Titel, Datum, Dauer, Status-Punkt/Fortschrittsbalken/Haken, Download-Knopf mit Fortschritt, „⋯“-Menü: gespielt/ungespielt, Download entfernen, als Nächstes, zur Warteschlange); Filter Alle / Ungespielt / Geladen. |
| **Hörbücher** (`pages/src/audiobooks.rs`) | Raster der Bücher (Cover, Titel, Autor, Fortschrittsring, Restzeit); leer → Hinweis auf Einstellungen „Ordner hinzufügen“. |
| **Buch-Detail** (`pages/src/audiobook_detail.rs`) | Kopf, Knopf „Fortsetzen bei 3:12:05 · Kapitel 7“, Kapitelliste (aktuelles hervorgehoben, Dauer je Kapitel), Lesezeichen (v2). |
| **Player-Leiste bei Gesprochenem** (`components`) | Statt Vor/Zurück: ⏪ 15 s / 30 s ⏩ (Werte aus `SpokenSettings`), Geschwindigkeits-Chip (Klick = `next_speed_preset`, Rechtsklick = Preset-Menü), Kapiteltitel unter dem Titel, Kapitel vor/zurück (`next_chapter_start` / `prev_chapter_start`) in der Vollbildansicht, Kapitelmarken auf der Fortschrittsleiste; Shuffle/Repeat/Like/Crossfade ausgeblendet; Schlafmodus bleibt, plus „Ende des Kapitels“. |
| **Home** | Regal „Weiterhören“ (`continue_listening(.., 10)`), nur sichtbar wenn nicht leer; sonst keine Änderung (Gesprochenes taucht in anderen Regalen nicht auf). |
| **Einstellungen** | Abschnitt „Podcasts & Hörbücher“: Skip-Zeiten, Standard-Geschwindigkeit, Smart-Rewind, Auto-Löschen + Wartezeit, Aktualisierungsintervall, Hörbuchordner (hinzufügen/entfernen, löst Scan aus), Download-Ordner. |

Texte (i18n, `locales/*.ftl`, en als Vorlage; Q8): `podcasts-title`, `podcasts-add`, `podcasts-add-placeholder`, `podcasts-import-opml`, `podcasts-export-opml`,
`podcasts-refresh-all`, `podcasts-empty`, `podcast-unsubscribe`, `podcast-mark-played`, `podcast-mark-unplayed`, `podcast-download`, `podcast-remove-download`,
`podcast-filter-all`, `podcast-filter-unplayed`, `podcast-filter-downloaded`, `podcast-new-count`, `podcast-error-invalid-url`, `podcast-error-not-a-feed`,
`podcast-error-fetch`, `podcast-error-too-large`, `audiobooks-title`, `audiobooks-empty`, `audiobook-resume`, `audiobook-chapter-n`, `audiobook-time-left`,
`continue-listening`, `spoken-speed`, `spoken-skip-back`, `spoken-skip-forward`, `spoken-smart-rewind`, `spoken-auto-delete`, `spoken-auto-delete-grace`,
`spoken-refresh-interval`, `spoken-audiobook-folders`, `spoken-download-dir`, `sleep-end-of-chapter`.

## 7. Feindliche Eingaben (Feeds sind nicht vertrauenswürdig) – wo es getestet wird

| Risiko | Gegenmaßnahme | Test |
|---|---|---|
| Riesiger Feed / Antwort | `FeedLimits.max_bytes` 5 MiB, Abbruch beim Lesen (auch ohne/mit falschem `Content-Length`); OPML 4 MiB; Kapitel 512 KiB; Download-Limit | `too_large_is_rejected_before_parsing`, `oversized_*`, `too_large_is_rejected` (OPML), `download_over_the_limit…` |
| Hängender Server | Gesamt-Timeout je Anfrage | `a_silent_server_times_out` |
| Fremdes Schema (`file:`, `javascript:`, `data:`, `ftp:`) | `url_policy` für Feed-URL, Enclosure, Bild, Kapitel-URL, Weiterleitungsziele | `rejects_bad_schemes`, `javascript_and_data_enclosures_are_dropped`, `redirect_to_a_non_http_scheme_is_refused` |
| Zugangsdaten / Tracking | Keine Cookies, kein `Authorization`, URLs mit `user:pw@` abgelehnt, fester User-Agent | `sends_no_credentials…`, `rejects_credentials…` |
| HTML/Skript in Texten | Alles durch `plain_text`; UI zeigt nur Text (kein `dangerous_inner_html`) | `text::*`, `description_is_plain_text…`, `markup_in_titles_is_stripped…` |
| XML-Entity-Bombe / XXE / DOCTYPE | `quick-xml` löst keine externen Entities auf; eigene Entities werden nicht expandiert | `doctype_entities_are_not_expanded` |
| Tiefe Verschachtelung | `max_depth` | `deep_nesting_is_bounded` |
| Abgeschnittene / kaputte Feeds | Teilergebnis mit `truncated` oder `Malformed`, nie Panik | `truncated_*`, `mismatched_tags…` |
| Pfad-Traversal / reservierte Namen | `safe_file_stem`, `is_plain_file_name`, `is_valid_spoken_id` (nur `[A-Za-z0-9_-]`) für Feed-/Profil-Id | `paths::*`, `valid_spoken_ids`, `download_dir_validates_both_ids` |
| Halbe Downloads | `.part` + Umbenennen, Fehler räumen auf, vorhandene Datei bleibt | `download_*` |
| Kaputter/neuer Speicherstand | `Corrupt` / `TooNew`, nichts wird überschrieben | `load_corrupt…`, `load_newer…` |
| Endlose Weiterleitungen | Limit 5, nur http(s) | `redirect_loops_end_in_an_error` |
| Datenschutz | Cover/Bilder werden vom Feed-Host geladen (IP sichtbar) – wie bei allen Online-Covern; im Datenschutz-Hinweis der Einstellungen erwähnen | – |

Bewusst **nicht** blockiert: Loopback/LAN-Adressen (Audiobookshelf, NAS). Deshalb gilt: keine Zugangsdaten senden (siehe oben).

## 8. Risiken

1. **WSOLA-Qualität/-CPU** (SP-P1): Sprache klingt bei 3× nicht perfekt; Tests prüfen Länge/Tonhöhe/Pegel, nicht Klangqualität. Handtest nötig. Fallback siehe Abschnitt 1.
2. **Position bei Geschwindigkeit** (SP-P2): jeder Zähler, der „verbrauchte Samples“ in Zeit umrechnet, muss auf Medienzeit gebracht werden (Position, Fortschritt, Gapless-Position nach Seek).
3. **Android** (SP-P4/SP-H2): Auflösung von `podcast:`-Einträgen in `android_exo`, Kotlin nur in CI; Streaming mit Weiterleitungen.
4. **Feed-Vielfalt**: echte Feeds weichen ab (kaputte Kodierung, HTML in Titeln, Datum in Landessprache → `None`). Parser ist tolerant; Fixtures decken die häufigen Fälle ab, nicht alle.
5. **m4b-Kapitel**: nur `chpl`; Apple-Books-Dateien ohne `chpl` zeigen je Datei ein Kapitel.
6. **Musik-Scan vs. Hörbuchordner**: liegt der Hörbuchordner unter dem Musikordner, muss der Scan ihn auslassen (SP-T1), sonst landen Hörbücher in der Bibliothek.
7. **Profilwechsel**: Stores müssen neu geladen werden; laufende Wiedergabe speichert vorher (SP-H4).
8. **Mobile Daten**: kein „nur WLAN“ in v1 (v2).
9. **Discord/MPRIS/SMTC**: zeigen den Episodentitel; Vor/Zurück-Tasten bleiben Titelwechsel (v2: auf Skip abbilden).

Nicht in v1: Podcast-Verzeichnissuche (iTunes-Search ohne Schlüssel wäre der Einstieg), Lesezeichen-UI, Kapitel-Bearbeitung, Silence-Trimming, Warteschlange „Neue Episoden“,
Chromecast/Jam für Gesprochenes, ID3-`CHAP`, QuickTime-Kapitelspur, Zeichensatz-Erkennung.

## 9. Arbeitspakete

Stufen nach `~/.claude/CLAUDE.md` (Q1–Q8). Jedes Qwen-Paket nennt Datei(en) und Testbefehl; die Tests sind der Sensor und werden **nicht** geändert (steht ein Test
im Widerspruch zur Moduldoku: `escalate` mit Zitat beider Stellen). Alle Befehle im Repo-Root. Der Zähler ist die Zahl der Tests des Pakets (rot → grün). Filter sind Teilstrings des Testpfads; mehrere Filter hintereinander gelten als ODER – deshalb sind sie dort, wo Namen in mehreren Modulen vorkommen, mit `modul::tests::` qualifiziert.

| ID | Ziel | Dateien (exakt) | Stufe | Abhängigkeiten | Abnahme |
|----|------|-----------------|-------|----------------|---------|
| SP-C1 | `clamp_speed`, `format_speed`, `next_speed_preset`, `skip_target` | config/src/spoken.rs (nur diese 4 `fn`) | Q2 | – | `cargo test -p config --lib -- clamp_speed format_speed next_speed_preset skip_target` → 7 grün |
| SP-C2 | `SpokenRef::to_key/parse`, `is_valid_spoken_id` | config/src/spoken.rs | Q2 | – | `cargo test -p config --lib -- spoken_ref valid_spoken_ids` → 4 grün |
| SP-C3 | `SpokenPaths::{new, episodes_file, audiobook_library, download_dir}` | config/src/spoken.rs | Q1 | C2 | `cargo test -p config --lib -- spoken_paths episodes_file audiobook_library download_dir` → 4 grün |
| SP-C4 | `load_or_default` (Version prüfen über `serde_json::Value`), `save_json` (Elternordner anlegen, `atomic::write_atomic`) | config/src/spoken.rs | Q2 | – | `cargo test -p config --lib -- load_missing load_corrupt load_tolerates load_newer save_then` → 5 grün. **C1–C4 als ein Lauf**: `cargo test -p config --lib spoken::` → 23 grün |
| SP-R1 | `fnv1a64`, `feed_id`, `episode_id`, `book_id` | reader/src/podcast/ids.rs | Q1 | – | `cargo test -p reader --lib podcast::ids` → 4 |
| SP-R2 | `parse_feed_date`, `parse_itunes_duration`, `civil_from_unix` | reader/src/podcast/date.rs | Q2 | – | `cargo test -p reader --lib podcast::date` → 12 |
| SP-R3 | `plain_text` (Tags, Entities, Zeilenumbrüche, Kürzen; linear!) | reader/src/podcast/text.rs | Q2 | – | `cargo test -p reader --lib podcast::text` → 15 |
| SP-R4 | `normalize_feed_url`, `check_media_url`, `check_image_url`, `host_of` | reader/src/podcast/url_policy.rs | Q2 | – | `cargo test -p reader --lib podcast::url_policy` → 13 |
| SP-R5 | `parse_feed` (RSS + Atom, Limits, Teilergebnis) – **schwerstes Reader-Paket** | reader/src/podcast/feed.rs (Fixtures in `fixtures/`, nicht ändern) | Q2 (PC) → nach 2 Fehlversuchen **Sonnet** | R1, R2, R3, R4 | `cargo test -p reader --lib podcast::feed` → 31 |
| SP-R6 | `parse_opml`, `write_opml` | reader/src/podcast/opml.rs | Q2 | R4 | `cargo test -p reader --lib podcast::opml` → 11 (1 schon grün) |
| SP-R7 | `parse_chapters_json` | reader/src/podcast/chapters.rs | Q2 | R3, R4 | `cargo test -p reader --lib podcast::chapters` → 7 |
| SP-R8 | `merge_episodes`, `subscription_from_feed`, `apply_refresh/_not_modified/_failure`, `due_for_refresh` | reader/src/podcast/merge.rs | Q2 | R1, R4 | `cargo test -p reader --lib podcast::merge` → 16 |
| SP-R9 | `safe_file_stem`, `extension_for`, `episode_file_name`, `is_plain_file_name` | reader/src/podcast/paths.rs | Q2 | R2 (`civil_from_unix`) | `cargo test -p reader --lib podcast::paths` → 11 |
| SP-R10 | Statusübergänge, Resume, Smart-Rewind, `SaveThrottle`, Auto-Delete, `unplayed_count` | reader/src/podcast/state.rs | Q2 | C2 (`progress_key`) | `cargo test -p reader --lib podcast::state` → 20 |
| SP-R11 | `natural_cmp`, `group_books` | reader/src/audiobook/group.rs | Q2 | R1 (`book_id`) | `cargo test -p reader --lib audiobook::group` → 20 |
| SP-R12 | `chapters_of`, `locate`, `global_position`, Kapitel-Navigation, Fortschritt | reader/src/audiobook/chapters.rs | Q2 | – | `cargo test -p reader --lib audiobook::chapters` → 16 |
| SP-R13 | `parse_chpl`, `find_box`, `read_moov`, `read_mp4_chapters` | reader/src/audiobook/mp4.rs | Q2 | – | `cargo test -p reader --lib audiobook::mp4` → 14 |
| SP-R14 | `is_audiobook_file_name`, `collect_audio_files`, `read_file` (lofty), `find_cover`, `scan_roots` | reader/src/audiobook/scan.rs | Q2 | R13 | `cargo test -p reader --lib audiobook::scan` → 9 |
| SP-R15 | `podcast_path`, `parse_podcast_path`, `spoken_ref`, `without_spoken`, `is_in_spoken_root`, `episode_track`, `book_file_track` | reader/src/spoken.rs (nur Teil oberhalb „continue listening“) | Q2 | C2 | `cargo test -p reader --lib -- spoken::tests::book_file_track spoken::tests::episode_track spoken::tests::music_is spoken::tests::parse_podcast_path spoken::tests::podcast_path spoken::tests::spoken_ref spoken::tests::spoken_root spoken::tests::spoken_tracks spoken::tests::without_spoken` → 10 |
| SP-R16 | `build_continue_items`, `continue_listening` | reader/src/spoken.rs (Teil „continue listening“) | Q2 | R15, R12 | `cargo test -p reader --lib -- spoken::tests::shelf spoken::tests::build_items` → 5 |
| SP-P1 | `Stretcher` (WSOLA), `expected_output_frames`, `media_position_micros` | player/src/speed.rs | Q2 (PC) → nach 2 Fehlversuchen **Sonnet** | C1 (`clamp_speed`) | `cargo test -p player --lib speed::` → 16 |
| SP-P2 | Stretcher in die Decoder-Schleife, `Player::set_speed`, Medienzeit-Position, Re-Anker bei Wechsel/Seek | player/src/player.rs | **Sonnet** | P1 | `cargo test -p player`; Handtest (Sprache 0,5×/1,5×/3×, Seek, Pause) |
| SP-P3 | Web: `set_speed` über `playbackRate` + `preservesPitch` (wasm-`Player`) | player/src/player.rs (Abschnitt ab `#[cfg(target_arch = "wasm32")] pub struct Player`) | Q1 | P2 (Signatur) | `cargo check -p kopuz`; wasm-Check nur falls Target installiert |
| SP-P4 | Android: `exo_set_speed` (JNI), `PlaybackParameters`, `podcast:`-Auflösung in `android_exo::resolve_item` | player/src/systemint/android.rs, hooks/src/android_exo.rs, android-src/java/com/temidaradev/kopuz/PlaybackService.kt | **Sonnet** | P2 | CI-Build grün + Gerät |
| SP-H1 | `policy_for`, `kind_of`, `effective_speed`, `crossfade_seconds_for`, `gapless_allowed_for` | hooks/src/spoken_policy.rs | Q2 | C1, R15 | `cargo test -p hooks --lib spoken_policy` → 7 |
| SP-H2 | Controller: `podcast:`-Auflösung (Datei/Stream), Gates (Gapless/Crossfade), Resume + Smart-Rewind, Fortschritt schreiben, Speed setzen | hooks/src/use_player_controller{,/playback,/stream,/gapless}.rs, use_player_task.rs | **Sonnet** | R10, R15, H1, P2 | `cargo check -p kopuz`, `cargo test -p hooks`; Handtest |
| SP-H3 | Statistik-Gate an den Schreibstellen (Liste von Claude per `grep`) | hooks/src/use_player_task.rs, use_player_controller/scrobbling.rs | Q1 (nach H1) | R15, H1 | `cargo test -p hooks`; Test „Podcast zählt nicht“ ergänzt Claude |
| SP-H4 | Store-Hook `use_spoken` (Signale für Abos/Episoden/Fortschritt/Bücher, Laden/Speichern je Profil, Profilwechsel, Aufräumen der Downloads) | hooks/src/use_spoken.rs (neu), kopuz/src/main.rs | **Sonnet** | C4, R8, R10 | `cargo check -p kopuz`; Profilwechsel-Handtest |
| SP-H5 | Hintergrund: Refresh nach Intervall (`due_for_refresh`), Auto-Download neuer Episoden, Auto-Löschen (`should_delete_download`) | hooks/src/spoken_tasks.rs (neu) | **Sonnet** | S3, S2, H4 | `cargo check -p kopuz`; Handtest |
| SP-H6 | Schlafmodus „Ende des Kapitels“ | hooks/src/sleep_timer.rs, components/src/sleep_timer.rs | Sonnet (klein) | R12, H2 | `cargo test -p hooks`; Handtest |
| SP-S1 | `build_client`, `fetch_limited` (Limits, 304, Weiterleitungen, Timeout) | server/src/podcast.rs | Q2 (PC) | R4, R8 (`Validators`) | `cargo test -p server --lib -- podcast::tests::fetch_returns podcast::tests::conditional_request podcast::tests::sends_no podcast::tests::error_statuses podcast::tests::oversized podcast::tests::body_exactly podcast::tests::bad_urls podcast::tests::follows_http podcast::tests::redirect_ podcast::tests::a_silent` → 12 (+2 Helfertests schon grün) |
| SP-S2 | `download_enclosure` (`.part`, Fortschritt, Limit, Aufräumen) | server/src/podcast.rs | Q2 | S1 | `cargo test -p server --lib -- podcast::tests::download_ podcast::tests::failed_download` → 4 |
| SP-S3 | `subscribe`, `refresh_feed`, `fetch_chapters` | server/src/podcast.rs | Q2 | S1, R5, R7, R8 | `cargo test -p server --lib -- podcast::tests::subscribe podcast::tests::refresh podcast::tests::chapters_fetch` → 7 |
| SP-T1 | `scan_directory` lässt Hörbuchwurzeln aus (`is_in_spoken_root`); einziger Aufrufer `kopuz/src/main.rs` (~3690) | reader/src/scanner.rs, kopuz/src/main.rs | Q1 | R15 | `cargo test -p reader --lib scanner`; `cargo check -p kopuz` |
| SP-U1 | Route-Varianten + Seitenleiste + Seite „Podcasts“ (Raster, Hinzufügen, OPML) | kopuz_route/src/lib.rs, pages/src/podcasts.rs (neu), components/src/sidebar.rs, kopuz/src/main.rs | **Sonnet** | H4, S3 | `cargo check -p kopuz`; Testpfad 1 |
| SP-U2 | Seite „Podcast-Detail“ (Episodenliste, Zustände, Download, Menü) | pages/src/podcast_show.rs (neu) | **Sonnet** | U1, S2, R10 | `cargo check -p kopuz`; Testpfad 2–3 |
| SP-U3 | Seiten „Hörbücher“ + „Buch-Detail“ (Kapitelliste, Fortsetzen) | pages/src/audiobooks.rs, audiobook_detail.rs (neu) | **Sonnet** | H4, R14, R12 | `cargo check -p kopuz`; Testpfad 4 |
| SP-U4 | Player-Leiste/Vollbild bei Gesprochenem (Skip, Speed-Chip, Kapitel, Ausblenden) | components/src/bottombar.rs (+ `normal/`, `modern/`), fullscreen.rs, rightbar.rs | **Sonnet** | H2, P2 | `cargo check -p kopuz`; Testpfad 5 |
| SP-U5 | Home-Regal „Weiterhören“ | pages/src/home.rs bzw. pages/src/local/home.rs (Claude nennt die Datei) | Sonnet (klein) | R16, H4 | `cargo check -p kopuz` |
| SP-U6 | Einstellungsabschnitt „Podcasts & Hörbücher“ | components/src/settings_items.rs | Sonnet | C1 | `cargo check -p kopuz` |
| SP-U7 | Texte: ~37 Schlüssel (Liste Abschnitt 6) in `locales/` | locales/*.ftl | Q8 | U1–U6 (Schlüsselnamen) | de/en prüft Claude, Rest Stichprobe |
| SP-X1 | Adversariales Review gegen „ship-it-right“ + Abschnitt 7; `dangerous_inner_html`-Suche; Profil löschen; kaputte Dateien | – | **Sonnet** | alle | Bericht, Fundliste |

### Reihenfolge / Zuordnung

Max. 1 Qwen-Thread je Rechner, je Worker ein eigener Worktree (Basis = Schnittstellen-Commit), Claude merged; die Dateien der Pakete sind disjunkt.

* **PC (Qwen):** C1–C4 → R1 → R2 → R3 → R4 → R6 → R7 → R9 → R8 → R10 → **R5** → S1 → S2 → S3. (R5 zuletzt: braucht R1–R4; PC wegen Kontext/Tempo.)
* **Framework (Qwen):** P1 (eigene Crate, früh) → R11 → R12 → R13 → R14 → H1 (braucht C1/R15 → nach PC-C-Lauf und R15) → R15 → R16.
  Kurze Pakete (R1, R9, C3) können auf dem Framework laufen; R15/R16 setzen C2 voraus.
* **Sonnet parallel (Schnittstellen sind committet, `todo!()` stört die Kompilierung nicht):** U1–U4, U6 gegen die Signaturen entwerfen; P2/H2/H4 erst nach den jeweiligen Qwen-Paketen.
* Q1-Aufträge höchstens 8 Zeilen; Q2 nach Vorlage unten. Fundstellenlisten (H3, T1) bestimmt Claude vorher per `grep`.

Auftragsvorlage (Q2), Beispiel R2:

```
Stufe: Q2. Ziel: Datums-/Dauer-Parser für Feeds implementieren.
Dateien: crates/reader/src/podcast/date.rs (nur die 3 fn mit todo!(); Tests nicht ändern).
Schnittstelle: Signaturen und Regeln stehen in den Doc-Kommentaren der Datei.
Sensor: cargo test -p reader --lib podcast::date  → 12 passed.
Grenzen: keine neuen Crates, keine anderen Dateien, nie unwrap/Panik bei Eingaben (Eingaben sind feindlich).
Abbruch: escalate, wenn ein Test der Doku widerspricht (beide Stellen zitieren) oder nach 2 Läufen ohne Fortschritt.
```

## 10. Manuelle Testpfade (nach Merge der Wellen)

1. Podcasts → „+“ → echte Feed-URL einfügen → Abo erscheint mit Cover/Titel/Episoden; ungültige URL (`ftp://…`, Text) und HTML-Seite zeigen je eine Fehlermeldung; OPML exportieren, importieren (Duplikate werden übersprungen).
2. Episode abspielen, Pause, App schließen, öffnen → setzt (minus Smart-Rewind) fort; „als gespielt markieren“ setzt den Punkt; Auto-Löschen mit Wartezeit 0 entfernt die Datei.
3. Download starten → Fortschritt → Flugmodus → Episode spielt offline; Download-Abbruch hinterlässt keine `.part`-Datei.
4. Hörbuchordner in den Einstellungen hinzufügen: m4b mit Kapiteln, Ordner mit mp3-Teilen, Ordner mit CD1/CD2; Buch-Detail → Fortsetzen; Kapitel vor/zurück; Position nach Neustart.
5. Geschwindigkeit 0,5× / 1,5× / 3×: Tonhöhe bleibt, Position/Restzeit stimmen, Seek und Pause funktionieren, Wechsel mitten in der Wiedergabe knackt nicht (Desktop und Android); Gapless/Crossfade-Übergang Musik ↔ Podcast ohne Überblendung.
6. Statistik: nach einer Stunde Podcast/Hörbuch ändern sich Aktivität, For You, Smart Playlists und Last.fm nicht; Hörbuchordner unter dem Musikordner taucht nicht in der Bibliothek auf.
7. Profil wechseln: eigene Abos/Fortschritte; Profil löschen entfernt `spoken/` und die Downloads.
