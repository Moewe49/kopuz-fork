# HANDOFF – fix/ui-round4 (PR #9), Runde 5: Lyrics-Ausweichwege

Ziel: Songs ohne Lyrics ("nicht gefunden") bekommen Ausweichwege: mehr Quellen, YT-Music-Querverweis,
manuelle Suche/Einfuegen/LRC-Import mit Override pro Song. Schnittstelle: `crates/utils/src/lyrics/manual.rs`
(L0, committet). Build: cmake ueber ~/.cargo/config.toml. Abnahme pro Crate (`cargo test -p <crate>`).
Runde 4 (PR #9) erledigt: Home-Shelf-Filter, Android-Settings, Kontextmenue, Multi-Artist, Lyrics-Cleaning.
Runde 6 (PR #10, Release 0.7.129 veroeffentlicht): Playlists zuerst (Home-Sections v2), recently_added und YT-Shelf
"Forgotten favorites" entfernt, YT-Feed im For-You-Slot, For-You-Songs starten Song-Radio, Fokusring der App-Wurzel
(weisse/orange Linie) ausgeblendet.
Runde 7 (PR #11, Release 0.7.130 veroeffentlicht): weisse Linie unten war der 1px-Nicht-Client-Streifen von tao bei
maximiertem randlosem Fenster + Auto-Hide-Taskleiste -> in windows_titlebar.rs schwarz gemalt (live verifiziert 255->0).
Playlists-Sektion entfernt, YT-Shelf "From your library" ganz oben. Offen: Android-Linie, Home-Reihenfolge manuell pruefen.
Runde 8 (PR #12, Release 0.7.131 veroeffentlicht): Discord-Activity. Befund aus Discord-Log
(%APPDATA%\discord\logs\renderer_js.log, "RPCServer:IPC"): nach Discord-Autostart mit Windows verbindet sich KEIN Client
(auch CurseForge nicht), nach Discord-Neustart sofort -> Discord-seitig. Kopuz: Handshake mit 2s-Timeout im Worker +
CancelSynchronousIo (alter Code konnte UI einfrieren, Discord ignoriert zu schnelle Handshakes), Antwort geprueft,
Fehlergrund einmalig ins Log inkl. Pipe-Diagnose, Doppel-Connect durch drop_if_stale behoben, Crossfade-Glitch (alter
Song 7s bei 0:00) und Pause-Flackern beim Laden behoben. Pause-Darstellung bleibt (User-Wahl nach Live-Tests: Discord
zeigt bei "Hoert" immer Timer; eingefroren geht nur 0:51/0:51). Abnahme: `cargo test -p discord-presence`
(+ `-- --ignored` live). Offen: nach naechstem Windows-Start Kopuz-Log auf "[discord] cannot connect:" pruefen.
Runde 9 (PR #13, Branch fix/android-bg-advance): Android – naechster Song startete bei Bildschirm aus erst nach
Aufwecken. Ursache: Media3 ExoPlayerImpl.updateWakeAndWifiLock gibt Wake+WiFi-Lock bei STATE_ENDED/IDLE frei
(per dumpsys power verifiziert), Rust-Engine macht genau dann Netzarbeit (Autoradio, Fenster-Recovery, Reresolve nach
Fehler, Resolve nach cmdClear); FGS haelt die CPU nicht wach. Fix: PlaybackService.kt "kopuz:handover"-Lock (60s max)
ab ENDED/Fehler/Clear bis isPlaying oder Pause. Geraetetest Pixel (Android 17, USB, battery unplug simuliert):
Uebergaenge innerhalb gefuellter Playlist + Medientasten bei Bildschirm aus OK. Kein lokales NDK -> APK nur ueber CI
`mobile.yml` (Artefakt kopuz-android-apk, gleicher Debug-Key, `adb install -r`). adb: C:\Users\nikla\platform-tools.
Nebenbefund: Suchfeld uebernimmt Text erst bei IME-Commit (Gboard-Aktionstaste), nicht beim Tippen.
Hauptursache (auch in 0.7.131 reproduziert): Engine-Runtime (current_thread) lief nur in block_on pro Befehl +
thread::sleep -> ihre Verbindungen im globalen reqwest-Pool froren ein, jede youtubei-Anfrage danach 30s Timeout
("error sending request", Sockets ESTABLISHED + leere Queues; reqwest#2501). Fix 121aafe9: ein block_on fuer die
ganze Engine-Schleife. Zweite Ursache: UI-Queue-Aenderungen (add/play next/Song-Radio-Blend/Drag) kamen nie in der
Engine-Queue an -> UI zeigt anderen Song/Dauer als gespielt, Leiste ueber Ende. Fix 852f8b9a + 1c924d40:
exo_sync::plan_sync (Adopt/TrimFrom/Restart, 14 Unit-Tests) + sync_queue, Kommandos mit Generation,
peek_exo_ui/apply_live_ui (UI folgt Skip auch waehrend Fensterfuellung), Leisten auf 100% begrenzt (Qwen).
Zwei adversariale Review-Workflows (8 + 11 bestaetigte Funde) eingearbeitet. Abnahme: `cargo test -p hooks --lib`
(50 gruen) + CI mobile gruen + Geraetetest 1c924d40 BESTANDEN (Pixel, Android 17): Fenster fuellt sich in ~25s
(vorher 30s-Haenger), Weiter aktiv; "Play Next" + Skip -> UI "Break My Heart" = MediaSession-Metadaten, UI folgte
4s vor der beschaeftigten Engine (apply_live_ui); Bildschirm aus + `deviceidle force-idle` (deep IDLE): Songwechsel
ohne Aufwecken, naechster Song in Doze aufgeloest. Geraet zurueckgesetzt (battery reset, deviceidle unforce).
Runde 10 (PR #14, Branch perf/android-ui-freeze): Android-Freezes. Ursache gemessen per CDP-Longtasks im Dioxus-
WebView (Target https://dioxus.index.html): 0.7.132 blockierte den UI-JS-Thread 13,7s von 35,8s (21 Bloecke bis 735ms)
= je ein sig/n-Decipher, der den ganzen 2,5-MB-base.js per document::eval im UI-Thread parste - und am aktuellen
Player (4478f82b) scheiterte (ejs veraltet). Fix: residenter Solver im Web Worker (Player 1x pro Build, sig/n-Fkt.
gecacht, Fehl-Build gecacht), ejs 0.9.0 (require-Shim), Android-Treiber setzt Signale nur bei Aenderung, kein Prewarm
auf Android, VISIONOS-Erfolg erlaubt Decipher-Skip (vorher jeder Track doppelt aufgeloest), Solver-Wartezeit begrenzt
(25s, danach "asleep" + 5s-Probe/min) - der unbegrenzte Wait konnte die Exo-Engine im Hintergrund blockieren ->
Fenster leer, kein Weiter-Button (User-Befund im Auto). Nachher: 1 Longtask 66ms in 36s, 1 Resolve pro Track,
Skips per Medientaste bei Bildschirm aus OK. Laptop ohne Toolchain: Tools portabel in C:\Users\nikla\tools, APK via CI.

## Offene Pakete

- R10-T1 Realtest im Auto (User): Song-Radio >20 min, Bildschirm aus -> Weiter-Button bleibt, keine Haenger.
- R10-T2 (optional): letzter Track einer Queue hat nie "Weiter" (Fortsetzung kommt erst bei Ended) - Autoradio-
  Fortsetzung schon beim Start des letzten Tracks anhaengen statt am Ende ersetzen.

- R9-T2 Realtest im Auto (User): Akku, Mobilfunk, Bildschirm aus, gesuchter Song -> 2. Song startet allein.
- R9-T3 (optional, Claude): Suchfeld reagiert erst auf IME-Commit; ggf. oninput/compositionend pruefen.

(sonst keine) – Rest: manueller Test der Lyrics-UI (Picker, Paste, LRC, Reset), Live-Lauf von search_candidates/NetEase,
andere Sprachen der lyrics_picker_*-Keys sind noch englisch (Uebersetzung = kein Qwen-Paket).

## Erledigt
| ID | Inhalt | Commit |
|----|--------|--------|
| L4 | lyrics_picker-Keys in 19 Locales (Qwen worker-pc, ~5 min, 16 Calls) | (siehe git log) |
| L1-L3 | Lyrics-Fallbacks NetEase/Kugou/lyrics.ovh, YT-Querverweis, Picker-UI + Overrides (Sonnet x3 + Verify) | ff5f40d4 |
| L0 | Schnittstelle manual.rs + Plan | 46108c87 |
| P20 | hooks: Suche contains_ci ohne Allokation fuer ASCII (13 Stellen, 5 Testfaelle) | 2bcbc275 |
| P18+P19 | kopuz: Queue-Snapshot nur bei echter Aenderung + Anker-IDs per HashSet (5 Tests) | f91a8e26 |
| P11 | pages: redundante Klone entfernt, 0 redundant_clone-Warnungen (27 Dateien) | 406d592e |
| P12+P13 | components: redundante Klone + 5-Linten-Vereinfachungen (32 Dateien) | 2de53383 |
| P23 | track_list_view: Track-Liste per Arc geteilt statt 8 Klone pro Render | 2d5e3a0f |
| P24 | config baut wieder einzeln (serde derive ueber Workspace) + player clippy | a7bcfe88, ddf07e2c |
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
| D7 | P24 FW: Eskalation nach 2 Versuchen (config baut einzeln nicht) -> neu spezifiziert -> 5 min gruen | direkt | 11 + 5 min | – | Eskalationsweg funktioniert |
| D8 | P23 + Scout5 PC im par-Modus (2 Slots) | direkt | abgebrochen | – | Denk-Schleifen (4x ~5 min ohne Aktion), dann beide "Context size exceeded" (Slots teilen 64k) |
| D9 | Scout5 PC, 1 Slot + --reasoning-budget 6144 | direkt | 3:15 min | – | 6 Funde; Guard-Kontextwarnung bei 46k griff |
| Review | Claude-Workflow, 3 Blickwinkel + Verifikation, ganzer Diff | – | 1,5 min | – | 0 bestaetigte Defekte, 4 widerlegte Randfaelle |

## Setup seit Lauf 6
- Supervisor startet `C:i\scripts\watchdog.ps1` (Monitor) statt fester Wartezeiten; OpenCode-Plugin
  `~/.config/opencode/plugins/guard.ts` erkennt Loops/Stillstand/vollen Kontext und gibt Workern das Tool `escalate`.
- Agenten ohne Denkphase getestet und verworfen (mehr Tool-Runden, langsamer): ~/.config/opencode/agents.experiments/README.txt.

## Setup-Erkenntnisse Lauf 7
- PC-Server laeuft mit `--reasoning-budget 6144` (Denk-Schleifen) und `--cache-ram 16384`. FW: neue start-qwen4-fw.bat liegt im
  Sync-Ordner (sessions/qwen4-framework-setup), auf dem Laptop uebernehmen und Server neu starten.
- Modus `par` (2 Slots) taugt nicht fuer Agent-Sessions (gemeinsamer 64k-Pool). Kontextwechsel kostet dank cache-ram ohnehin fast nichts.
- guard.ts erkennt jetzt auch Denk-Schleifen (2 Schritte am Output-Limit -> Abbruch + Meldung).

## Naechste Schritte fuer Qwen
Aus Scout5 (alle exakt verortet, als Pakete ausformulieren):
a. crates/components/src/queue_list_view.rs:489 `lib.albums.iter().find` pro sichtbarer Zeile -> HashMap-Memo (mittel).
b. crates/components/src/queue_list_view.rs:557 `queue_duration` pro Render -> use_memo (niedrig).
c. crates/components/src/queue_list_view.rs:739/754/792/809/828/869 6x gleicher Drop-Index-Block -> Helper (niedrig).
d. crates/pages/src/settings.rs:1317/1332/1346/1360 4x gleiches ReplayGain-Update -> Helper (niedrig).
e. crates/components/src/settings_items.rs:762 graph_path per format!/join pro Render -> String direkt bauen (niedrig).
Weitere:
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
