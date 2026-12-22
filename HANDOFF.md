# HANDOFF - Leiste, Suchleiste, Ausgabegeraet, Radio raus (2026-12-22)

Branch `feat/sidebar-search-output`. Vorbild fuer Aufteilung und Funktionen: neue Windows-App von Kopuz-org/kopuz. Das Original steht inzwischen
unter EUPL 1.2, dieser Fork unter MIT: nur Ideen uebernommen, KEINEN Code kopieren.

- Leiste: Eintraege und Gruppen stehen nur noch in `components/src/sidebar.rs` (`nav_sections`, `nav_tools`), beide Stile lesen von dort. Eigene Reihenfolge gilt je Gruppe.
- Suchleiste: eine einzige `SearchBar` in `kopuz/src/main.rs` ueber den Seiten. Nicht pro Seite einbauen, sonst geht beim Seitenwechsel der Cursor verloren.
- Ausgabegeraet: `player/src/output.rs` (Liste, Auswahl), `Player::set_output_device`, UI `components/src/output_device.rs`. Mitten im Titel bleibt das
  Format des Titels (Windows wandelt um), der naechste Titel oeffnet das Geraet in seinem eigenen Format.
- Android: nur der Systemdialog (`cmdShowOutputSwitcher`).
- Internetradio komplett entfernt; Song-Radio/Autoplay ist etwas anderes und bleibt.
- Offen: Wechsel zwischen zwei echten Geraeten (hier gab es nur eines) und der Android-Dialog auf einem Handy.
- Lokal liefert ein reiner cargo-Build die CSS-Dateien nicht aus; fuer Bilder von Hand einspielen wie in `scripts/measure/breakdown.py`.

# HANDOFF - W1: WebView-Ressourcen + Tray-Menue (2026-12-22)

Branch `perf/webview-resources` (Basis feat/genre-mixes-light e571132a). Gemessen auf dem Framework-Laptop, Release-exe alt/neu GLEICHZEITIG,
2 Runden a 40 s, 800 Titel mit Covern, Bibliothek + Warteschlange offen: `scripts/measure/breakdown.py` (Kopf erklaert alles), Lyrics je 1 Lauf a 15 s.

| ID | Ziel | Dateien | Status | Abnahme |
|----|------|---------|--------|---------|
| T1 | Tray-Menue ging gar nicht (auch "Beenden"): tray-icon und Fenstermenue teilen sich muda, das nur den ERSTEN Event-Handler behaelt -> Klicks kommen als MudaMenuEvent an | kopuz/src/desktop_shell.rs | fertig | t_tray.py: alt reagiert kein Eintrag, neu alle 6 (WM_COMMAND an das Tray-Fenster) |
| W1a | Versteckt/minimiert: nach 10 s Speicherziel low, nach 15 s `IsVisible=false` (WebView2 merkt es nicht selbst, Seite blieb "visible") | kopuz/src/{webview_mem,mem_policy}.rs | fertig | t_advance.py, t_long.py: Titelwechsel weiter alle 10,0 s |
| W1b | Edit-Ack auf versteckter Seite sofort (dort sind Timer auf 1/s gedrosselt) | kopuz/src/main.rs edit_ack_js! | fertig | cargo test -p kopuz edit_ack |
| W1c | Lyrics: keine rAF-Schleife bei Pause, keine evals bei verstecktem Fenster | components/src/lyrics_view.rs, utils/src/ui_visibility.rs | fertig | t_lyrics.py |

| Zustand | WebView-CPU ms/s alt -> neu | privates Working Set MB | reserviert (privat) MB |
|---|---|---|---|
| Leerlauf | 6,4 -> 6,8 | 128 -> 127 | 312 -> 311 |
| Spielt | 16,4 -> 20,7 (Rauschen: 14-19 / 18-24) | 124 -> 123 | 343 -> 346 |
| Pause | 4,7 -> 4,1 | 124 -> 124 | 314 -> 314 |
| Pause, minimiert | 6,6 -> 6,1 | 13 -> 13 | 255 -> 203 (alt schwankt) |
| Spielt, minimiert | 23,4 -> 13,7 (Rauschen: 13-34 / 6-22); Renderer 7,4 -> 2,5, GPU 1,8 -> 0 | 36 -> 25 | 201 -> 203 |
| Wort-Lyrics, Pause | 91 -> 4 | 142 -> 136 | 328 -> 321 |
| Wort-Lyrics, spielt, minimiert | 161 -> 6 | 132 -> 99 | 325 -> 206 |

Je Prozess (Leerlauf, sichtbar; reserviert / privates Working Set MB): Browser 33/24, GPU 194/43, Renderer 59/45, Netzwerk 12/7, Storage 7/3, Crashpad 3/2.
Kein ueberfluessiger Prozess im lokalen Betrieb. Renderer: 1,3 MB JS-Heap, 3200 Knoten; 800er-Listen sind virtualisiert; Layout 1/s nur beim Abspielen.

Verworfen:
- `IsVisible=false` SOFORT beim Verstecken: GPU gibt dann nichts mehr frei (195 statt 95 MB reserviert). Reihenfolge low -> unsichtbar ist wichtig.
- 11 Flag-Varianten (je 1 kurzer Lauf, `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` ERGAENZT die App-Argumente): keine senkt das private Working Set
  erkennbar. in-process-gpu und NetworkServiceInProcess2 sparen nur je 1 Prozess, disable-gpu-compositing senkt nur den reservierten Speicher (315 -> 198).
- TrySuspend (nicht getestet, nur Ueberlegung): haelt JS an, dann fehlt der Edit-Ack und der naechste Titel startet nicht.

Falle: `cargo build` buendelt keine CSS-Dateien (das macht dx) -> ohne `--css` misst man eine unformatierte Seite.

Offen:
- Nicht gemessen: Minter-WebView (youtube.com), Login-WebView, EcoQoS, GPU aus vs. an auf diesem Stand (alte Werte: F1/F2 unten).
- Kleine Listen-Cover werden mit 400x400 geladen (31 Bilder = 5 Mpx); der Groessen-Parameter `s=` wird vom artwork-Protokoll ignoriert.
- Wort-Lyrics sichtbar beim Abspielen: ~175 ms/s; Begrenzen auf 30 Bilder/s waere der naechste Hebel.
- Android: nicht gemessen (kein adb/Geraet am Laptop). Aus dem Code: YtRefresh und PotMinter behalten ihre YouTube-Seite dauerhaft, ohne Abbau im
  Leerlauf (Desktop baut den Minter nach 15 min ab).

---

# HANDOFF - Genre-/Daily-Mixes + kleinere exe + weniger CPU (2026-12-21)

Worktree F:/kopuz-build/merge (detached, NICHT committet, alles gestaged; Branch fehlt noch), Basis
`fix/android-playback-stuck` 63b06723 + Gesamtpatch vom Laptop (sha256 e2455ed3..., Basis cfaa6ea4).
Ziel des Nutzers: Mixes nach Genre + Daily Mix statt falscher "K-Pop"-Titel; App so klein/sparsam wie moeglich (Win + Android).

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| M1 | Genre je Kuenstler: ListenBrainz (Kuenstler+Titel -> MBID -> Tags), iTunes nur ohne Tags; Tag -> Familie | scrobble/src/artist_tags.rs, server/src/genres.rs | Laptop-Swarm | fertig | cargo test -p scrobble -p server; Bake-off 116 Kuenstler: 112 ok, 0 falsches K-Pop |
| M2 | Regal: Daily Mix (50), bis 8 Genre-Mixes (40), "Neu fuer dich" (30), max. 3 Kuenstler-Richtungen; Herkunfts-Stile ("K-pop") nie als Mix-Name aus Audio | server/src/taste_mixes.rs, mixes.rs, pages/src/server/{mix_pipeline,home,mixes_shelf}.rs, locales | Laptop-Swarm | fertig | `cargo run -p server --example mix_probe` (live, erfundener Hoerer): 9 Mixes, kein K-Pop, erste 5 nach ~4 s |
| M3 | Alte mixes.json (RECIPE 0) wird nach dem Update sofort neu gebaut | mixes.rs is_stale, server/tests/real_mixes_file.rs | Claude | fertig | Test gegen echte Datei (KOPUZ_MIXES_FILE) gruen |
| S1 | exe kleiner: fat LTO, opt-level "s" fuer UI/Glue-Crates, ico verkleinert, tracing TRACE raus, jellyfin-sdk raus | Cargo.toml, crates/*/Cargo.toml, kopuz/assets | Laptop-Swarm | fertig | `cargo build --release -p kopuz`: 35.033.600 -> 28.106.240 B (-19,8 %) |
| R1 | Desktop-Laufzeit: SignalWatch statt 250-ms-Polling, Player-Tick 4 s im Leerlauf, Queue-Position statt ganzer Queue speichern, Decoder-Warten 100 ms/1 s, Audio-Ausgabe zu im Leerlauf, max. 4 tokio-Worker | hooks/src/{signal_watch,use_player_task}.rs, kopuz/src/{main,queue_state}.rs, player/src/player.rs | Laptop-Agent | fertig | Messung unten |
| A1 | Android: Engine schlaeft statt 120-ms-Poll (exo_idle), kein 200-ms-Heartbeat, Positions-Tick 1,5 s wenn App verdeckt, YtRefresh ohne Bilder/nur bei Bedarf, Release-Variante (R8) mit GLEICHEM Schluessel + verify_apk.py | hooks/src/{android_exo,exo_idle}.rs, player/src/systemint/android.rs, android-src/*, Justfile, workflows | Laptop-Agent | Rust: `cargo check --target aarch64-linux-android -p kopuz` ok; Kotlin/APK NICHT gebaut (kein SDK am PC) | CI mobile.yml + verify_apk.py; Geraetetest Pixel |
| A2 | Merge mit Ping-Pong-Crossfade: Fade-Ticker 50/20 ms nur ab 5 s + Crossfade vor Songende bzw. waehrend Standby/Rampe, sonst 1 s, aus bei Crossfade 0; Seek setzt Ticker neu | PlaybackService.kt (scheduleFadeTick/armFadeTicker) | Claude | fertig, ungeprueft am Geraet | logcat `crossfade hand-over after N ms`, Uebergang ohne Luecke (scrcpy-WAV wie X1) |
| RV | Review-Funde (Workflow, Sonnet-Pruefer) eingearbeitet: ListenBrainz-Ausfall wird nicht mehr als "keine Tags" gecacht (sonst 21 Tage leer bzw. 180 Tage grobes iTunes-Genre); Kuenstler ohne Tags und ohne iTunes-Budget 1 Tag gemerkt statt bei jedem Neubau neu gefragt; Fade-Ticker 1 s statt 50 ms, wenn kein Fade starten kann (letzter Titel, Repeat-One, Sleep-Timer am Ende, kurzer Song). Widerlegt: rustls-Provider-Panic (nur aws_lc_rs), Hidden-Tick. Offen/plausibel: Android-UI-Treiber im Hintergrund ohne Looper-Wake (Geraetetest Bildschirm aus) | scrobble/src/artist_tags.rs (assemble), server/src/genres.rs (record_listenbrainz, RETRY_TTL), PlaybackService.kt (fadeEligible) | Claude | fertig | cargo test -p scrobble -p server --lib (14 + 271 gruen), real_mixes_file 2/2; Kotlin nur via CI |
| W1 | WebView-Ressourcen senken (Hauptlast: ~193 MB privat, 7 Prozesse; App selbst nur ~12 MB) | crates/kopuz/src/main.rs (webview2_browser_args, Umgebung, Minter), desktop_shell.rs, server/src/ytmusic (Minter-/Decipher-WebViews), kopuz/assets/*.css, android-src (WebView) | Framework (Claude Sonnet) | Windows Teil 1 fertig + in feat/genre-mixes-light gemergt; Review (2 Sonnet + Pruefer): 2 kleine Funde behoben (Fokus nach Wiederherstellen aus dem Tray: MoveFocus nach SetIsVisible(true); Lyrics-Zustand bei Liedwechsel zuruecksetzen). Manuell offen: >15 s im Tray, per Tray-Klick zurueck, Leertaste ohne Klick = Play/Pause. Rest im W1-Abschnitt | scripts/measure: alt/neu gleichzeitig, je 2 Runden; Aufschluesselung je WebView2-Prozess |

Tests (PC, Gesamtstand): 1385 bestanden, 0 fehlgeschlagen, 8 ignoriert (alle Lib/Bin/Integrationstests aller Crates + Doctests).

Messung Windows, Release-exe, alt (Branch-Stand, Datenordner umgeleitet) und neu GLEICHZEITIG, unsichtbarer Desktop,
Lautstaerke 0, offline, 800 Titel Queue; Mittel aus 2 Runden a 29 s (scenario.py, scratch F:/kopuz-build/measure):

| Zustand | App-CPU ms/s alt -> neu | Kontextwechsel/s | Plattenschreiben KB/min | Threads | App privat MB |
|---|---|---|---|---|---|
| Leerlauf | 3,2 -> 0,8 | 168 -> 4 | 0 -> 0 | 47 -> 18 | 14,3 -> 12,2 |
| Spielt | 6,8 -> 2,5 | 388 -> 152 | 4600 -> 1,2 | 48 -> 24 | 16,8 -> 13,8 |
| Pause | 5,1 -> 0,3 | 364 -> 104 | 0 -> 0 | 45 -> 19 | 16,7 -> 13,6 |
| Spielt, minimiert | 4,1 -> 2,2 | 377 -> 146 | 4213 -> 1,1 | 48 -> 19 | 16,9 -> 13,6 |

WebView2-Baum (privat ~193 MB) unveraendert: der RAM-Grossteil ist WebView2, nicht die App.

Offen:
- APK bauen (CI) + am Pixel testen: Crossfade-Uebergaenge, Hintergrund-Wiedergabe ueber mehrere Songs mit Bildschirm aus,
  Update ueber v0.7.139 ohne Datenverlust (verify_apk.py prueft Zertifikat). Das ADB-Geraet "rockchip cm01_se" am PC ist NICHT das Handy.
- Pause: noch ~104 Kontextwechsel/s (Leerlauf 4) -> pruefen, ob die Audio-Ausgabe nach Pause wirklich schliesst.
- Neue Mix-Kacheln nutzen evtl. Tailwind-Klassen, die im eingecheckten tailwind.css fehlen (CI baut es neu; lokal pruefen).
- "Failed to save library" beim ersten Start mit leerem Profil: alt und neu gleich, nicht von diesem Paket.

---

# HANDOFF – Crossfade Ping-Pong + Verbesserungs-Audit (2026-12-19)

Ursache des "kurzen Stops": alter Crossfade zog das ENDE des alten Songs auf einen zweiten Player um und liess den
Hauptplayer zum naechsten Titel springen -> Positionssprung/Doppelung (BitChord misst 9-41 ms) + linearer Fade (-3 dB Loch).
Neu (Commit "ping-pong crossfade"): alter Song laeuft unangetastet weiter; Standby-Player (gleiche Queue, naechster Titel,
stumm, ohne Fokus) startet, sobald sein Audio laeuft -> handOver(): MediaSession.setPlayer, Listener, Audio-Fokus (erst A
abgeben, dann B anfordern), Rust bekommt Transition AUTO; Equal-Power-Rampe in 20-ms-Schritten; alter Player = warmer Standby.
Messung: scrcpy 5.0.1 (winget) nimmt WAV vom Handy auf, Auswertung scratchpad gaps.py (Loecher >=10 ms, Klicks).
`scrcpy -s 67291FDDV003HX --no-video --no-playback --no-window --audio-source=playback --audio-codec=raw --record=x.wav --time-limit=30`
(`--audio-source=playback` nimmt VOR der Medienlautstaerke auf -> funktioniert auch bei Lautstaerke 0, User hoert nichts.)

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| X1 | Ping-Pong-Crossfade | PlaybackService.kt | Claude | fertig, CI 50494560466, am Pixel gemessen | 3 Uebergaenge: hand-over nach 106-110 ms, outgoing ohne Sprung (alt: +61 ms Sprung), incoming bei 30-35 ms; WAV (scrcpy --audio-source=playback, vor Lautstaerke): 0 Aussetzer/digitale Stille; Skip/Pause/Play per Media-Taste waehrend Fade ok |
| X2 | Review-Swarm (Compile, Zustandsautomat, Rust-Vertrag) | – | Sonnet x3 + Verifier | fertig, 6 bestaetigte Funde eingearbeitet (Controller-Seek/Skip, EOT-Timer, Queue-Wechsel, Crossfade 0, Fokus) | – |
| X3 | onPlayer-Race beim Service-Start (Audit) | PlaybackService.kt | Claude | fertig | Code-Review |
| B1 | Batch 1 (Sonnet-Worktrees, Qwen-Server aus): yt-dlp-Timeout, Stream-Cache-Eviction, HTTP-Retry Jellyfin/Subsonic, Subsonic-Sync parallel | server, pages | Sonnet x4 + Review | fertig, gemergt, alle 4 Reviews approve; server 250 / pages 61 Tests gruen, cargo check -p kopuz ok | cargo test -p server --lib / -p pages --lib |
| D1 | Desktop: Edit-Ack auch ohne Frame (Fenster minimiert/Tray/verdeckt fror VDOM ein -> Songende/Auto-Skip/Timeouts standen bis zu Minuten; Log 2026-12-19 15:58-16:02, wjNln9mXuTI bei YT gesperrt) | kopuz/src/main.rs (edit_ack_js!, EDIT_ACK_FILTER, Android nutzt denselben Baustein), mini_player.rs | Claude | fertig | cargo test -p kopuz edit_ack; node-Simulation ohne rAF: ack nach 250 ms; manuell: Fenster beim Songstart in Tray -> naechster Titel startet puenktlich |
| AU | Audit-Vorschlaege (verifiziert): onPlayer-Race beim Service-Start (PlaybackService.kt onPlayer/pending), yt-dlp ohne Timeout (ytdlp_resolve.rs:102), Single-Flight fuer Stream-Resolve (ytmusic/mod.rs:423), Subsonic-Sync seriell + bricht bei 1 Fehler ab (subsonic_sync.rs:596), Jellyfin/Subsonic ohne Retry/Connect-Timeout (jellyfin.rs:258, subsonic.rs:224), Stream-Cache leert alles bei >256 (ytmusic/mod.rs:116), Refill-25-ms-Polling (android_exo.rs:812) | s. links | offen | offen | je Paket eigener Test |

---

# HANDOFF – fix/android-playback-stuck: Android spielt nicht (0:00), UI-Freeze, Crossfade (2026-12-18)

Basis: origin/master 0.7.139 (cfaa6ea4). Geraet: Pixel per USB (`C:/Users/nikla/platform-tools/adb.exe -s 67291FDDV003HX`).
Befunde live: (a) Play auf beim Start wiederhergestellte Queue -> kein `[exo]`-Befehl, ExoPlayer leer; (b) YouTube bot-checkt
VISIONOS ("Sign in to confirm you're not a bot") -> WEB_REMIX-Decipher-Fallback -> ExoPlayer 403 (WebM-Cues am Dateiende);
(c) UI-Freeze: __events in ~5 ms beantwortet, aber 0 Edit-Frames (dioxus-desktop wartet auf Edit-Ack, edits.rs/webview.rs:563);
(d) Crossfade: Handy-config `crossfade_seconds = 0` (Desktop 6) -> am Handy in Einstellungen setzen.
Analyse-Swarm (4 Sonnet + 4 Verifier) bestaetigt (a),(c), Album-Hero-Bug.

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| A1 | resume() ohne ExoPlayer-Session startet Titel an gespeicherter Position | hooks/src/use_player_controller.rs, android_exo.rs | Claude | fertig 759ba879 | Geraet: App neu starten, Mini-Play -> `[exo] fast-start`, Position laeuft |
| A2 | linearOnly-Items: Matroska ohne Cue-Seek + UA | android_exo.rs, PlaybackService.kt | Claude | fertig 759ba879 | Geraet bei Bot-Check: kein 403, Song laeuft |
| A3 | Edit-Ack immer senden (rAF/250 ms, finally) | kopuz/src/main.rs ANDROID_INPUT_FILTER | Claude | fertig 759ba879; live per CDP mit simulierter Exception geprueft | logcat `[kopuz] edit batch failed` statt Freeze |
| A4 | Hero "Start listening" sucht Server-Alben in jellyfin_tracks | kopuz/src/main.rs on_play_album | Claude | fertig 759ba879 | Geraet |
| A5 | Crossfade-Wert pro play neu senden + Log im Service | android_exo.rs, PlaybackService.kt | Claude | fertig 759ba879 | logcat `KopuzPlayback: crossfade N ms` |
| CI | APK bauen (mobile.yml workflow_dispatch) und per adb installieren | – | Claude | laeuft | Run 50338611882 |
| OFFEN | Seek innerhalb linearOnly-Streams (deep range 403) nicht moeglich; welche Edit-Exception den Freeze ausloest (nach A3 im logcat sichtbar); Albumseite zeigt "0 songs" fuer YT-Hero-Album | – | – | offen | – |

Nicht committet (fremder WIP, unveraendert gelassen): crates/server/src/ytmusic/player.rs `tail_unreachable`.

Nachtrag 18:25 (Messung statt Annahme):
- 0:00-Haenger, echte Ursache: Handy laeuft ueber ProtonVPN (tun0, Kopuz appId 10416 im VPN). YouTube bot-checkt
  VISIONOS/ANDROID_VR/TV von dieser IP -> nur WEB_REMIX-Decipher ohne PO-Token. Dieser Stream liefert NUR das erste
  1 MB (PC-Probe: `bytes=0-1048575` 206, `bytes=0-` 403, alles ab 1 MB 403, UA egal). A2 (Cue-Seek aus + UA) hilft
  daher nicht: ExoPlayer fragt `bytes=0-` -> 403 bei pos=0 (logcat `KopuzPlayback: http 403 ... linear=true`).
  -> Kopuz im VPN ausnehmen (Split-Tunneling) oder VPN aus; A2-Code ist Kandidat fuer Rueckbau.
| A6 | Crossfade-"Stopper": Swap wartete auf isPlaying (sofort true) -> ~70 ms kein AudioTrack bei Laenge-Crossfade. Jetzt onAudioPositionAdvancing + 1 s Fallback, gelernter Vorlauf, Abbruch bei fehlendem Next/haengendem Fader | PlaybackService.kt | Claude | fertig, CI gruen; Messung am Geraet offen (braucht spielbare Songs) | logcat `crossfade swap after N ms (audible=true)` |
| A7 | Fehler unterbricht Look-ahead-Refill (vorher 15 s bei 0:00), auch Transition-Refill im selben Batch | android_exo.rs, systemint/android.rs | Claude | 1. Teil am Geraet bestaetigt (25 ms), 2. Teil CI 50347441264 | logcat `refill ... cut short` |
| A8 | Diagnose: 403-Details im logcat; url_probe nimmt Account-Datei | PlaybackService.kt, server/examples/url_probe.rs | Claude | fertig | – |
| A9 | GVS-PO-Token (video-gebunden, vorhandener BotGuard-Minter) an non-Premium-WEB_REMIX-URL, nur bei bedientem letztem Byte | server/src/ytmusic/gvs_pot.rs, player.rs decipher_attempt | Claude | fertig + am Geraet MIT VPN bestaetigt: alle Pots akzeptiert, Song spielt, Seek auf 1:52 ok | logcat `GVS pot accepted (tail served)` |
| A10 | Crossfade am Geraet: Swap bei 126,6/132,1 s ohne Audio-Luecke; kalter Fader braucht ~710 ms -> Startvorlauf 750 ms, Max 1,5 s | PlaybackService.kt | Claude | CI 50353469979 | logcat `crossfade swap after N ms` |
| OFFEN | Nach App-Start: erster Song (fast-start, idx 33, AAC/itag 140?) endete nach ~10 s (441008 Frames), danach STOPPED; Mini-Play tat nichts (resume() bei aktiver Session, aber Exo ENDED/IDLE). Verdacht Head-Cache (256 KB) mit falscher Laenge. Repro: App force-stop, starten, Mini-Play. Ended-Event wartet ebenfalls hinter Refill (wie A7, nur fuer Error geloest). A2-Linear-Code (Cue-Seek aus) ist nach A9 praktisch tot -> Rueckbau pruefen. | – | – | offen | – |

---

# HANDOFF – Stand 2026-12-12 abends (r14 gemergt, r15 vor PR)

r14 (feat/player-features-r14) ist als PR #21 nach master gemergt (CI gruen). Vorher Review-Fixes: Shortcuts in
Eingabefeldern (alle input/select/textarea stoppen keydown, Pruefskript scratchpad kd.py: Muster `input {` ohne
onkeydown-stop), tolerantes Laden kaputter Smart Playlists, Ueberlauf days*DAY_SECS, gecachte Sortierschluessel,
Explicit-Album-Vergleich mit Kuenstler, Clean-Marker nur als ganze Woerter, atomarer Seek gegen Gapless-Ketten
(seek() -> bool, Anzeige nur bei Erfolg). Offen r14: Leertaste auf fokussiertem Button wird von Play/Pause geschluckt.

r15 (feat/podcasts-r15, Worktree C:/Users/nikla/kopuz-r15) enthaelt master + Review-Fixes:
| Paket | Wer | Status |
|---|---|---|
| Merge master -> r15 (player.rs: Speed-Stage + atomarer Seek) | Sonnet | fertig fd89bdfb |
| Review r15 (15 Funde) | Sonnet | fertig |
| Fix A: Downloads nicht im Musik-Scan, Profil-Ordner-Schutz, Download-Abschluss pro Profil, Refresh-Merge | Sonnet | fertig 8fc8d9d7 |
| Fix B: SP-H5 Hintergrund-Task (hooks/src/spoken_tasks.rs), Redirect-Policy oeffentlich->privat, max_redirects, Download-Mindestrate | Sonnet | fertig (Merge nach 8fc8d9d7) |
| Klemme max_episodes_per_feed, OPML-Titel begrenzt | Claude | fertig b9e68d08 |
| Q8-r15 Uebersetzungen | Qwen-PC | fertig: alle 21 Locales (d18d96dc), Paritaet + i18n-Nutzung lokal geprueft |
Pruefskript Uebersetzungen: `python .r15i18n/check.py <loc...>` (Vorlagen .r15i18n/en_new.ftl / de_new.ftl, git-ignoriert).
FW-Server faellt ca. alle 25 min aus (Ping weg) -> FW fuer lange Pakete ungeeignet.

Offene Review-Folgepunkte r15 (niedrig): Webview laedt Feed-Bilder direkt (IP-Leck, kein Limit); DNS-Rebinding
nicht erkannt; Feed-Encoding (Latin-1) ignoriert; Lofty liest Cover im Hoerbuch-Scan mit; Smart-Rewind driftet bei
Neustart; Auto-Download wiederholt abgebrochene Downloads nicht; Download-Ordner wechseln laesst Altdateien;
jam_sync/SMTC-Seek ignorieren seek()-Ergebnis; bekannt: Flush beim Beenden, leerer Hoerbuch-Scan leert Katalog.

Lehre Q8: je 1 Sprache pro Qwen-Auftrag (~4-10 min); mehrere Sprachen pro Auftrag -> 50k Kontext, Kompaktierung, Haenger.
Naechste Schritte: 1. PR #22 (Draft) bei gruener CI auf ready. 2. Manuelle Testpfade r15 (User, Liste im PR).
3. SP-U5 "Weiterhoeren", SP-P4 Android, Folgepunkte oben.

---

# Naechste Schritte fuer Qwen (Stand 2026-12-12, Budget ROT)

Branch feat/podcasts-r15, Worktree C:/Users/nikla/kopuz-r15, HEAD nach Merge 223ca918. Alles gruen:
hooks 141, components 113, pages 48, reader 426, server 212, player 51, config 109; `cargo check -p kopuz` sauber.
Fertig: alle Logik-Pakete (C1-C4, R1-R16, P1, P2, H1-H4, H6, S1-S3), UI U1 Podcasts, U2 Show, U3 Hoerbuecher+Scan,
U4 Spoken-Playerleiste, U6 Einstellungen. Nichts davon wurde in der laufenden App getestet (nur Compiler + Unit-Tests).

Betrieb: PC-llama-server ist AUS (User spielt Valorant + OBS -> VRAM-Konkurrenz, 3 Abstuerze 21:25-21:47). Erst
starten, wenn das Spiel zu ist; dann OHNE `--spec-type draft-mtp` (2 Abstuerze mit MTP beim ersten Request).
FW-Server seit 2026-12-11 19:16 unerreichbar (User muss C:\ai\start-qwen4-fw.bat neu starten).

Reihenfolge fuer Qwen (je ein Thread, Ergebnis per Diff + Abnahmebefehl pruefen, Commit nur mit Pfad):
1. Q8-r15 Uebersetzungen: 74 neue en-Keys seit feat/player-features-r14 in die 19 anderen locales/*.ftl
   (Liste: `git diff feat/player-features-r14..HEAD -- locales/en.ftl | grep -E "^\+[a-z]"`; de.ftl ist fertig und
   Vorlage). Platzhalter ($time, $chapter, $count …) unveraendert lassen. 2 Pakete a ~10 Locales (wie Q8a/Q8b in r14).
   Abnahme: jede Locale hat alle 74 Keys genau einmal, keine leeren Werte, gleiche Platzhalter wie en
   (Pruefskript wie in r14: fehlend/doppelt/leer/Platzhalter).
2. Weitere Qwen-Pakete gibt es erst, wenn Claude sie schneidet (Sensor + Ort fehlen sonst).

Offen fuer Claude/Sonnet (erst bei GRUEN/GELB):
* SP-U5 Home-Regal "Weiterhoeren" (`reader::spoken::continue_listening`, pages/src/local/home.rs bzw. home.rs) – klein.
* SP-H5 Hintergrund: Refresh nach `due_for_refresh`, Auto-Download, Auto-Loeschen (hooks/src/spoken_tasks.rs neu).
* SP-P4 Android (exo speed JNI, podcast:-Aufloesung in android_exo, Kotlin nur in CI) + Android-Statistik-Gate
  (`android_exo.rs:1483 record_skip`).
* SP-X1 adversariales Review gegen ship-it-right (Netzwerk-/Datei-Code, Profil loeschen, kaputte Dateien).
* Folgepunkte: Flush beim Beenden (max. 10 s Fortschritt verloren); Redirect-Limit fest 5 statt
  `FetchLimits::max_redirects`; Aendern der Hoerbuchordner loest keinen Musik-Rescan aus; leerer Hoerbuch-Scan
  leert den Katalog bis zum naechsten Scan; "Play" auf Episode queued nur diese Episode.
* Manuelle Testpfade 1-5 (Podcasts abonnieren/abspielen/herunterladen, Hoerbuecher, Spoken-Playerleiste):
  Checklisten in den Berichten von Sonnet G, H, I (Threads "r15 Sonnet G/H/I").
* r15 erst nach r14 als PR (r14 noch nicht gepusht, wartet auf User).

Verlauf (Details): Sonnet A-I in eigenen Worktrees, je Branch r15/<name>, alle per --no-ff in feat/podcasts-r15
gemergt; Qwen-pc lieferte C1-C4, R1-R4, R6, R7, R9; Claude H3 (e847330e) und den Bidi-Fix in paths.rs (5b3d964d).

# HANDOFF – feat/webview-ram: WebView2-RAM senken + Blitz-Probe (2026-12-12)

Basis: feat/player-features-r14 (3256fd3a). Messskript: `scripts/measure-ram.ps1 -Name kopuz` (RAM je WebView2-Profil).

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| M1 | Minter teilt WebView2-Environment des Hauptfensters (InPrivate statt eigenem Profil), Idle: low nach 60 s, Abbau nach 15 min, Neuaufbau bei Anfrage/Fenster wieder sichtbar, Anfragen warten auf `{"ready":1}` | kopuz/src/pot_minter.rs, mem_policy.rs | Claude | fertig 1af4c525 | `cargo test -p kopuz --bin kopuz mem_policy` (6); Log "[pot-minter] ready" ~3,6 s nach Start |
| M2 | Hauptfenster: MemoryUsageTargetLevel low nach 10 s versteckt/minimiert, normal beim Zeigen | kopuz/src/webview_mem.rs, main.rs (App, custom_event_handler) | Claude | fertig 1af4c525 | Log "[webview-mem] ... low/normal"; Working Set minimiert ~110 MB |
| M3 | Mini-Player nutzt dasselbe Profilverzeichnis (vorher 3. WebView2-Instanz) | kopuz/src/mini_player.rs, main.rs `webview_data_dir()` | Claude | fertig 1af4c525 | measure-ram.ps1 mit offenem Mini-Player: nur Profil "webview" |
| F1 | Flag-Vergleich am echten kopuz (`scripts/compare-webview-flags.ps1`): renderer-process-limit=1 ohne Effekt; --disable-gpu -220 MB, sichtbarer Leerlauf 2,3 % → 6,6 % CPU; --disable-gpu-compositing -130 MB bei ~6 % CPU | scripts/ | Claude | fertig | Tabelle im PR |
| F2 | Einstellung "Hardwarebeschleunigung" (nur Windows, Standard an; aus = --disable-gpu, wirkt nach Neustart), gleiche Args fuer Hauptfenster + Mini-Player, 21 Sprachen | config/src/lib.rs, kopuz/src/main.rs (`webview2_browser_args`), mini_player.rs, pages/src/settings.rs, locales/*.ftl | Claude | fertig | `cargo test -p config` (89), `cargo test -p kopuz --bin kopuz` (38); live: aus → Flag in Kommandozeile, 430 MB statt ~650 MB |
| B1 | Blitz-Probe: gleiche UI in WebView2 / Blitz 0.2 GPU / Blitz 0.3 GPU / Blitz 0.3 CPU | experiments/ (eigene Workspaces) | Claude | fertig 3bbd10b3 | experiments/measure-probes.ps1, Ergebnisse in experiments/README.md |

Messung kopuz (privat, ganzer Prozessbaum): vorher ~980 MB in 2 WebView2-Instanzen (UI 413 + Minter 494); nachher 1 Instanz,
~700 MB sichtbar nach Leerlauf, minimiert 615 MB privat bei nur ~110 MB Working Set; nach 15 min ohne Mint faellt der Minter-Renderer (~190 MB) weg.

Offen / manuell: 15-min-Abbau + Neuaufbau live pruefen (Log "idle, dropping webview" → naechster Titel / Fenster zeigen → "installed" + "ready");
Mini-Player oeffnen und messen; Linux/macOS nur kompiliert-ungeprueft (Windows-Pfade per cfg, sonst altes Verhalten + Idle-Abbau).
Naechste Schritte (optional): `--renderer-process-limit`/`--disable-gpu` A/B per `Config::with_windows_browser_args` messen (gilt dann auch fuer den Minter,
Args muessen identisch sein); Blitz erst mit Dioxus 0.8 stabil + CPU-Renderer erneut pruefen (52x eval() in kopuz, Minter braucht weiter WebView).

---

# HANDOFF – feat/player-features-r14 (Runde 14): Player-Features

Start 2026-12-11. Ziele (User): Shortcuts (Qwen zuerst), Gapless, Smart Playlists, zensierte YT-Versionen (Eminem → Clean statt
Explicit), Podcasts/Hoerbuecher, EQ 10-Band/parametrisch, Ausgabegeraet/Exclusive, Stop-nach-Titel + A-B-Repeat,
Visualizer/Waveform, Schliessen-in-Tray, Mini-Player (Option). Queue-Restore existiert schon (f69b9c53) → entfaellt.
Schnittstellen + Abnahmetests: 10efb6c5. NIE `cargo fmt` crate-weit (master ist nicht rustfmt-sauber → Fremd-Diff); nur
`rustfmt --edition 2024 <neue Datei>`.

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| K1 | Q2: `hooks::shortcuts::action_for` implementieren (Tabelle in Moduldoku) | hooks/src/shortcuts.rs | Qwen-pc | fertig (1. Versuch Guard-STOP: zu breit; enger neu) | cargo test -p hooks --lib shortcuts → 11 gruen |
| K2 | Q2: Shortcuts im Root-onkeydown verdrahten (main.rs ~4052) | kopuz/src/main.rs | Claude | fertig 546b08eb; K3 Eingabefelder stoppen keydown (Qwen-pc) fertig 4893e634 | cargo check -p kopuz; manuell |
| S1 | Q2: `reader::smart_playlist::evaluate` implementieren | reader/src/smart_playlist.rs | Qwen-fw abgebrochen (45 min ohne Edit, FW zu langsam bei ~32k Prompt) → Qwen-pc nach AB1 | cargo test -p reader --lib smart_playlist → 15 gruen |
| S2 | Smart-Playlist-UI: Editor (Regeln, Match, Sortierung, Limit), Liste in Playlists-Seite/Seitenleiste, Detailansicht ueber TrackListView, Abspielen/Shuffle | components/pages (neu: components/src/smart_playlist_editor.rs) | Sonnet (Worktree t3/smart-playlists-ui) | fertig, wartet auf S1 zum Mergen | cargo check -p kopuz; Testpfad |
| G1 | Gapless (Desktop): Player::queue_next + Decoder-Uebergang im selben Ring-Buffer, Sample-genauer Wechsel im Callback, enable_gapless (Encoder-Delay/Padding) | player/src/player.rs | Sonnet (Worktree, G1+G2 zusammen) | gemergt (98141049, cab2128e): nur lokal/offline; Streams noch mit Luecke | cargo test -p player; manuell Live-Album |
| G2 | Gapless: Controller laedt naechsten Titel ~10 s vor Ende vor und uebernimmt "advanced"-Ereignis ohne play() | hooks/src/use_player_task.rs, use_player_controller.rs | s. G1 | gemergt | cargo check -p kopuz; manuell |
| E1 | Analyse+Fix: YT liefert Clean- statt Explicit-Version | server/src/ytmusic/* | Sonnet (Worktree) | gemergt f811a851 (Badge-Parser, Ranking, Spotify-Matcher, E-Badge, Setting) | Repro-Test mit Parser-Fixture |
| EQ0 | 10 ISO-Baender + Migration 5→10 (config) | config/src/lib.rs | Claude | fertig | cargo test -p config --lib eq_band (6) |
| EQ1 | Q1: eq.rs, wasm-Player, Settings-UI auf 10 Baender | player/src/eq.rs, player.rs (85/87/1392/1551), components/src/settings_items.rs | Qwen-pc | fertig (zusammen mit EQ0 committet) | cargo check -p kopuz; cargo test -p player |
| T1 | Schliessen-in-Tray + Mini-Player (Option) | kopuz/src/main.rs (nicht onkeydown), config, settings | Sonnet (Worktree) | gemergt (c4525b67, 731b6d7b); manuell offen; Linux/GNOME ohne AppIndicator: Fenster evtl. unerreichbar | cargo check -p kopuz |
| (Welle 2) | Ausgabegeraet/Exclusive (nach G1), Stop-nach/A-B (nach G2: hooks), Visualizer/Waveform | – | Planung | offen | – |
| SP | Podcasts + Hoerbuecher: Design + Schnittstellen + 285 Abnahmetests committet (279 rot, 6 gruen). Plan: docs/podcasts-audiobooks-plan.md, Pakete s. u. | config, reader, player, server, hooks (neue Module) | Claude (Design) | Schnittstellen fertig; Pakete offen | siehe Plan |

| AB0 | A-B-Repeat Schnittstelle + 6 Tests | hooks/src/ab_repeat.rs | Claude | fertig (uncommitted bis AB1) | cargo test -p hooks --lib ab_repeat |
| AB1 | Q2: A-B implementieren + Context in main.rs:3839 + Tick in use_player_task.rs:~829 + Button fullscreen.rs + en/de | s. links | Qwen-pc | in Arbeit | Tests + cargo check -p kopuz |
| P0 | Podcasts/Hoerbuecher: Design-Doku + Schnittstellen + Abnahmetests (inkl. Wiedergabegeschwindigkeit) | docs/podcasts-audiobooks-plan.md + neue Module | Sonnet (Worktree) | fertig: eigener Branch feat/podcasts-r15 (Worktree C:/Users/nikla/kopuz-r15, efc2fbf9), ~40 Pakete SP-*, Tabelle in docs/podcasts-audiobooks-plan.md §9; r14 bleibt gruen | Bericht |
| – | "Stop nach aktuellem Titel" existiert schon (Sleep-Timer EndOfTrack) | – | – | entfaellt | – |
| S1b | Smart-Playlist-Evaluator (Qwen-pc) + Index-Lookups (Claude) | reader/src/smart_playlist.rs | Qwen-pc | fertig 2878398a; S2 gemergt d6a31610 | 15 Tests |
| SD1 | Dauer-Regel als m:ss | components/src/smart_playlist_model.rs | Qwen-pc | fertig 5a7c2a5a | 5 Tests |
| Q8a | 71 Keys in es/fr/it/pt-BR/ro/ru/uk/pl/tr/gr | locales | Qwen-pc | fertig 779f5257 | Checker OK |
| Q8b | 71 Keys in ar/he/hu/id/ja/ko/zh-CN/tok/tok-SP | locales | Qwen-pc (Q8b2) fertig 9bd9ff72; alle 21 Sprachen vollstaendig | Checker (scratchpad/check_r14_locales.py) |
| r15 | Podcasts: SP-C1..C4 (899c8af9), SP-R1 (0ad03e01), SP-R2 (4ff1781d) fertig (Qwen-pc). SP-R12 auf FW abgebrochen: FW-Server 19:16 nicht erreichbar (APIError) → offen, Worktree C:/Users/nikla/kopuz-r15-fw | feat/podcasts-r15 | Qwen | laufend | docs/podcasts-audiobooks-plan.md §9 |
| OFFEN r14 | Ausgabegeraet/Exclusive-Modus, Visualizer/Waveform, Track.explicit-Feld (statt globaler ID-Menge), Gapless fuer Streams, Adversariales Gesamtreview (Sonnet, X1-Stil) vor PR, manuelle Testpfade (s. Abschlussbericht) | – | Sonnet bei GRUEN | offen | – |
| (Welle 2) | Podcasts/Hoerbuecher (erst Design), Ausgabegeraet/Exclusive (nach G1), Visualizer/Waveform | – | Planung | offen | – |

---

# HANDOFF – feat/playlist-sidebar-actions (Runde 13): Playlist-Kontextmenue + gemischte Playlists

Ziel: Playlists links in der Seitenleiste (und auf der Playlists-Seite, im Playlist-Kopf) per Rechtsklick verwalten
(alles, was eine Playlist kann) und gemischte Playlists (YouTube + SoundCloud) in jedem Modus voll funktionsfaehig.
Vorher: perf/play-latency direkt nach master gemergt (f8469619) – GitHub lieferte HTTP 500 fuer JEDES PR-Anlegen.

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| P0 | Server-API: rename (YT edit_playlist ACTION_SET_PLAYLIST_NAME, Jellyfin POST /Playlists/{id}, Subsonic updatePlaylist name=), delete (Jellyfin DELETE /Items/{id}, Subsonic deletePlaylist) | server/src/ytmusic/{mutations,mod}.rs, jellyfin.rs, subsonic.rs | Claude | fertig | cargo test -p server --lib |
| P1 | Store: entry_meta (Titel portabler Eintraege), remove_playlist, rename_playlist, absorb_overlay_into_local, is_portable_entry | reader/src/models.rs | Claude | fertig | cargo test -p reader --lib playlist_tests |
| P2 | playlist_ops: Eintraege aufloesen (Datei/Meta/SC/YT-Sync/YT-Stub), Server-Tracks + Overlay, rename/delete remote, lokale Kopie | components/src/playlist_ops.rs | Claude | fertig | cargo test -p components --lib playlist_ops |
| P3 | Kontextmenue-Host (Abspielen, Zufall, Als Naechstes, Warteschlange, Umbenennen, Cover, Ordner, Duplizieren, Download, Loeschen) | components/src/playlist_menu.rs, kopuz/src/main.rs | Claude | fertig | cargo test -p components --lib playlist_menu |
| P4 | Anbindung: Seitenleiste (Rechtsklick, Markierung offene Playlist, SC-Symbol), Server-/Lokal-Uebersicht, Detail-Kopf "…" | sidebar_playlists.rs, pages/src/{playlists,server/playlists,local/playlists}.rs, showcase*.rs | Claude | fertig | cargo check -p kopuz |
| P5 | Gemischt-Fixes: YT-Eintraege in lokalen Playlists sichtbar, SC in lokale Playlist statt Overlay, SC-Zeile aus YT-Playlist entfernen, Overlay bei Jellyfin/Subsonic, gemischte Playlists im Server-Modus, Detail per key | add_to_playlist.rs, playlist_modal.rs, playlist_detail.rs | Claude | fertig | Tests oben |
| R1 | Adversariales Review | – | Sonnet | fertig: 3 HIGH + 5 MEDIUM eingearbeitet (54f28154) | – |
| T1 | Geraetetest Android + Desktop (manuell) | – | User | offen | s. Testpfade |

Manuelle Testpfade (Einstellungen → "Playlists in der Seitenleiste" an):
1. YT-Modus: Rechtsklick auf YT-Playlist links → Umbenennen (Name auch auf music.youtube.com), Loeschen (Hinweis "auch im Konto").
2. SoundCloud-Song → "Zur Playlist" → YT-Playlist: ohne YT-Treffer haengt er als SC-Zeile an; Entfernen der SC-Zeile.
3. SoundCloud-Song → neue Playlist im YT-Modus → erscheint links (SC-Symbol) und unter "Gemischte Playlists"; YT-Song dazu.
4. Waehrend Playlist A offen ist, links B anklicken → B's Titel (vorher blieben A's stehen).
5. Lokaler Modus: Rechtsklick in Ordner-Ansicht → "Aus Ordner entfernen"; Duplizieren; Cover aendern (Desktop).

Offen/Hinweise: YT-Server-Playlists bleiben nicht umsortierbar (kein InnerTube-Reorder). Unbekannte YT-Eintraege ohne Meta
zeigen "YouTube · <id>" bis zum Abspielen. Jellyfin-Rename braucht Server >= 10.9 (sonst Fehlermeldung im Dialog).
Weitere Sprachen ausser de/en fallen fuer die neuen Texte auf Englisch zurueck (Q8-Paket fuer Qwen moeglich).

---

# HANDOFF – perf/play-latency (Runde 12): Tap -> Audio mindestens 50% schneller

Ziel: Zeit vom Antippen (Play) bis Audio laeuft >=50% senken. Messung auf Pixel-Ersatz S24 Ultra (SM-S928B, adb -s RFCX10FLLXD),
Master-APK 0.7.134 (CI 48416262348). Messmethode: logcat -v threadtime, Start = InputDispatcher "Inject motion action=0x1",
Ende = AudioPlayerStateMonitor "state:started" der App-PID.

Baseline (0.7.134, YT-Music, Konto angemeldet, nicht Premium):
| Szenario | Baseline | Ziel | Hauptkosten |
|---|---|---|---|
| A Erstes Play nach App-Start (Playlist-Karte Home) | 3,72 s | <=1,86 s | 0,78 Playlist-Fetch, 1,92 WEB_REMIX-Decipher (verworfen, Tier-Memo leer), 0,51 VISIONOS kalt, 0,51 Exo |
| B Playlist-Karte, App warm | 1,32 s | <=0,66 s | 0,87 Playlist-Fetch (Hover-Prefetch greift auf Touch nie), 0,15 Resolve, 0,3 Exo |
| C Song in Liste, URL gecacht | 0,42 s | <=0,21 s | 0,08 Engine-Poll (120ms sleep), ~0,3 ExoPlayer (TLS googlevideo + 1s Puffer) |

## Pakete
| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| W0 | Schnittstelle `server::ytmusic::player::prewarm_resolver(cookies: Option<String>)` (Stub) | server/src/ytmusic/player.rs | Claude | fertig | cargo check -p server |
| W1 | Resolver: VISIONOS zuerst solange Tier nicht als Premium bekannt, Tier im Hintergrund lernen + auf Platte merken; prewarm_resolver fuellen | server/src/ytmusic/player.rs (+ ggf. neues Modul) | Sonnet Worktree | gemergt f4db2a44 (0f5bd9cd; tier_memo.rs, set_tier_cache_path in main.rs) | cargo test -p server --lib (156 gruen) |
| W2 | Touch-Prefetch: Playlist/Album-Karten ohne Hover vorladen (sichtbare Shelves, begrenzt) + ersten Track vorab aufloesen; pointerdown-Trigger | pages/src/server/discover.rs, pages/src/server/home.rs | Sonnet Worktree | gemergt (6f7d3ddf, discover_prefetch.rs) + Fix Warte-Schleife | cargo check -p pages; cargo clippy -p pages |
| W3 | ExoPlayer: Kopf-Cache (SimpleCache, Cache-Key videoId) + Vorladen der Koepfe kommender Items, bufferForPlaybackMs runter | android-src/java/.../PlaybackService.kt, android-src/patch_gradle.py | Sonnet Worktree | gemergt (4ab412fa) + Fix: kein cacheKey ohne deep_range_safe (3997e7a1); Kotlin nur per CI | CI mobile gruen + Geraet |
| W4 | Engine: Notify-Wakeup statt 120ms-Poll; prewarm_resolver beim App-Start aufrufen | hooks/src/android_exo.rs, kopuz/src/main.rs | Claude | fertig 0e2c9518 + Refill-Abbruch bei neuer Queue (Fund: Tap wartete 2 s hinter alter Fensterfuellung) | cargo test -p hooks --lib (64), cargo check -p kopuz |
| W5 | Desktop RangeStreamSource: geteilter Client, kein 0-0-Probe (Content-Range des 1. Chunks), Kopf-Chunk behalten | utils/src/range_source.rs | Sonnet Worktree | gemergt (c80bf0a0), 4->2 Roundtrips vor 1. Audio | cargo test -p utils (59) |
| R1 | Adversariales Review des Gesamt-Diffs | – | Sonnet | fertig: 0 CRITICAL, 2 HIGH + 4 MEDIUM eingearbeitet f9e41d9b | – |
| F1 | Grosse Playlist (287 Tracks): Tap wartete auf ganzen Crawl (2,3 s) -> erste Seite sofort in Cache (partial), Rest per add_to_queue | pages/src/server/discover{,_prefetch}.rs | Claude | fertig, abgeloest durch F2 | Geraet |
| F2 | Erst-Seiten-Prefetch, 6 Karten/Regal | pages/src/server/discover{,_prefetch}.rs | Claude | fertig, CI 48592377694 gruen | Geraet |
| M1 | Messung nach Integration (Szenarien A/B/C), Skript scratchpad/measure.sh | – | Claude | fertig (s. Tabelle) | logcat |

Messung APK f9e41d9b (CI 48586438232), gleiche Methode (Profil war inzwischen "M" statt "D", Konto nicht Premium):
| Szenario | Baseline | Nachher | Aenderung |
|---|---|---|---|
| A Kalt, erste Karte 20 s nach Start | 3,72 s | 1,00 s | -73 % |
| B Karte warm (4 Proben) | 1,32 s | 0,14-0,19 s | -86 % |
| C Song in Liste, hintereinander (4 Proben) | 0,36-2,34 s | 0,12-0,17 s | -67 % bis -95 % |
| B' Karten ausserhalb der ersten 3 (vor F2) | 1,32 s | 1,4-1,9 s -> Fix F2 | – |
| B'' nach F2 (APK 48592377694): Karten 4-7 im Regal | 1,32 s | 0,13 / 0,69 / 1,34 s | uneinheitlich, nie schlechter als Baseline |

F2: Prefetch holt nur noch die ERSTE Seite (1 Request statt Voll-Crawl), dafuer 6 Karten/Regal (erste 3 mit Stream-Prewarm);
Tap auf Erst-Seite spielt sofort, Rest wird im Hintergrund gecrawlt und angehaengt (append_rest_when_complete).

Naechste Schritte:
1. User: Desktop-Kurztest (W5 RangeStreamSource + VISIONOS-first ungemessen auf Desktop) und Alltagstest Android.
2. Offen fuer weitere Runde: kalter Start 1,0 s ist jetzt v.a. PlaybackService/ExoPlayer-Kaltstart (~0,7 s) -> Service beim
   App-Start vorwaermen; Karten ohne Prewarm brauchen Resolve+Exo; adb-Taps geben pointerdown keinen Vorsprung (echter Finger ~100 ms).
3. PR perf/play-latency -> master, danach Release.

Nebenbefund: Jellyfin/Subsonic haben auf Android keinen Resolver in android_exo::resolve_item (spielen nie) – ausserhalb dieses Ziels.

---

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

Runde 11 (Branch refactor/drive-log-cleanup, auf PR #14): Auswertung Autofahrt 2026-12-08 (logcat vom Pixel,
App-Build ~858924aa, Prozess 23325, Fahrt 12:43-13:36). R10-T1 BESTANDEN: 53 min Song-Radio bei Bildschirm aus,
18 Songwechsel ohne Haenger, 5x KEYCODE_MEDIA_NEXT vom Auto -> Audio wechselte jeweils in <0,7s.
Funde: (1) 14x Decipher-Versuch im Hintergrund, 9x 5s-Probe + 2x 25s-Timeout, danach erst VISIONOS -> Engine-Thread
blockiert, Medientaste kam bei der Engine bis 15s spaet an (13:20:55 -> 13:21:09). Ursache: Tier-Memo (5 min) laeuft
ab und kann ohne Solver nie neu gelernt werden. (2) Fensterfuellung 20 Tracks seriell = 11s, Skip 6s verzoegert.
(3) Queue-Ende: ~3s Stille bis Autoradio (R10-T2 bestaetigt). (4) 14:25 App pausiert+eingefroren -> lmkd killt den
WebView-Renderer -> Chromium beendet die ganze App ("wasn't handled by all associated webviews").
(5) Nebenbei: YtRefresh laedt alle 12 min Google-Seiten ("not signed in"), PotMinter alle ~5 min youtube.com im
Hintergrund (Renderer-Speicher); Relay 192.168.0.220 unterwegs nicht erreichbar (harmlos).

## Offene Pakete

| ID | Ziel | Dateien | Wer | Status | Abnahme |
|----|------|---------|-----|--------|---------|
| R11-S1 | Decipher im Hintergrund ueberspringen (Fund 1) | decipher/mod.rs, player.rs, systemint, MainActivity.kt, main.rs | Claude | fertig 09d4cfd5 | cargo test -p server --lib (137 gruen), cargo check -p kopuz |
| R11-S2/S3 | Fenster parallel aufloesen (buffered 4) + Autoradio-Fortsetzung beim letzten Track anhaengen (Fund 2+3) | hooks/android_exo.rs | Sonnet (Worktree) | gemergt 503cb545 + Review-Fixes a110b31d (6 Funde: Anfragerate pro Slot, Append vor UI-Edit uebernehmen, play() vergisst alte Radio, Warm-up nach Speichern, kein Doppel-Fetch, kein Append im Stall); hooks 64 Tests, CI gruen, GERAETETEST BESTANDEN | cargo test -p hooks --lib + CI mobile + Geraet |
| R11-S4 | Renderer-Tod ueberleben: onRenderProcessGone in allen WebViews (Fund 4) | PotMinter/YtRefresh/YtLogin.kt, Patch fuer wry RustWebViewClient, Justfile | Sonnet (Worktree) | gemergt c05a8992 (Kotlin ungetestet, Toasts nur englisch) | Patch-Skript idempotent, CI mobile, Geraet: chrome://crash |
| R11-Q1 | queue_list_view: 6x row_drop_index-Block -> Closure | components/src/queue_list_view.rs:270,741,756,794,811,830,871 | Qwen PC | fertig d67bf3ce (~5 min) | cargo check -p components |
| R11-Q2 | settings: 4x ReplayGain-Update -> fn update_replay_gain | pages/src/settings.rs:169,1322-1370 | Qwen FW | fertig 1d3ec3e3 (~5 min) | cargo check -p pages |
| R11-R1 | use_player_controller.rs (3089 Z.) aufteilen; play_track_local_engine (Z.709-2116, 1400 Z.) in benannte Teile + Signal-Buendel statt 20x `let mut x = self.x` | hooks/src/use_player_controller.rs | Sonnet (Worktree) | fertig 639d3c7c+73c30563: 3131 -> 1725 Z. + use_player_controller/{playback 380, stream 652, scrobbling 232}; laengste Fn 1409 -> 54 Z.; `let mut ctrl = *self` statt 20 Signal-Kopien; Review: Desktop aequivalent, 1 wasm-Abweichung -> 702a9507 | cargo test -p hooks --lib 64 gruen, cargo check -p kopuz; Desktop-Lauf durch User offen |
| R11-Q3 | components: 15 Clippy-Funde (8x unwrap nach is_some in header.rs, 3x clamp, 2x Copy-clone, from_ref) | components/src/{header,download_overlay,lyrics_view,rightbar,playlist_detail,queue_list_view,playlist_share}.rs | Qwen PC | fertig b351431a (~4 min) | clippy -p components ohne die Funde |
| R11-Q4 | pages/utils/reader: 16 Clippy-Funde (Copy-clone, let-else->?, map_while, sort_by_key, collapsible_if, strip_prefix) | siehe Auftrag im Thread | Qwen FW abgebrochen (15 min ohne Edit, Kontext voll) -> clippy --fix + Qwen PC Q4a 33d95f09; Q4b utils/reader c9d236f4 (Qwen PC) | clippy + cargo test -p utils -p reader |
| R11-T1 | Geraetetest APK a110b31d (Pixel, Bildschirm aus, battery unplug): Fenster in 4er-Wellen ~10s, Hintergrund-Resolve 0,15s direkt VISIONOS (vorher 5-25s), Medientaste -> Engine <1,1s, letzter Track #61 -> "radio ahead: appended 117 tracks" nach 5,6s, App vorn -> Adopt{61} ohne Abbruch | – | Claude | BESTANDEN; Renderer-Kill nicht testbar ohne root | logcat |
| R11-T2 | Realtest Auto (User) mit neuem APK | – | User | offen | – |

- R10-T2 -> R11-S3.

Naechste Schritte (Runde 11 Rest):
1. Desktop-Kurztest nach R1-Umbau: BESTANDEN (User, Debug-Build 2dc13150). Offen: Auto-Realtest mit APK a110b31d+, dann #14 + #15 mergen und 0.7.133 releasen.
2. wasm32-Build war schon vor R11 kaputt (getrandom 0.2 ohne Feature "js") - nicht von R1, aber wasm-Pfad ist ungeprueft.
3. RendererRecovery-Toasts sind englisch hartkodiert -> i18n-Keys (Claude, dann Qwen fuer Locales mit vorgegebenem Text).
4. Restliche Clippy-Funde = Designfragen: too_many_arguments (pages home.rs:1068/1527, download_manager.rs:608, player.rs:825),
   type_complexity player.rs:144-165, identical blocks pages/local/home.rs:771, .clippy.toml verweist auf dioxus_signals::Write.
5. Fund 5 der Fahrt (YtRefresh alle 12 min / PotMinter ~5 min Seitenladen im Hintergrund) nicht angefasst - Speicherdruck auf den Renderer.
6. android_exo.rs ist jetzt ~1900 Z. - naechster Kandidat zum Aufteilen (refill/radio/events), erst nach Auto-Test.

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

## Account-Profile / Konto-Umschalter (Branch feat/account-switcher)

Plan + Paketliste: `docs/account-profiles-plan.md`. Schnittstelle (committet): `crates/config/src/profiles.rs`
(`ProfileStore`, `ProfileData`, `migrate_legacy`, `switch_to`, `save_active`). Abnahme: `cargo test -p config` (56 ok) +
`cargo check -p kopuz`. Die App bootet jetzt ueber Profile (P3/P4): Alt-Installation -> `profiles/default/`, nichts geloescht.
Status (2026-12-08):
| Paket | Inhalt | Wer | Status |
|---|---|---|---|
| P0-P4, P6 | Modell/Migration, account_menu, i18n, Boot, Split-Library, Switcher-Komponente | Sonnet/Qwen | fertig |
| P11 | `mix_pipeline.rs`: `set_mixes_path`, `reset_mix_state` | Qwen FW | fertig (e2b7e3b4) |
| P5 | `crates/kopuz/src/profile_switch.rs`: `ProfileSwitchCtx`, `ProfileSwitcherHost`; `components::profile_options` | Sonnet | fertig (c9c88948), Plan "Stand P5" |
| P7 | `ProfileSwitcherHost` in Titlebar (children-Slot), schwebend bei System-Titelbar, Android-Header | Qwen PC | fertig (c39820ac) |
| P8 | Konto hinzufuegen Desktop: `AddAccountPopup`, `start_yt_login_fresh`, `reader::profile_add` | Sonnet | fertig (30ccb707), echter Google-Login ungetestet |
| P9 | Android Add-Account + Cookie-Jar je Profil | Sonnet | fertig und gemergt (e791a192); Rust per dx-Build geprueft, Kotlin nur von CI kompiliert, Geraetetest offen |
| P10 | YT-Hintergrunddienste je Profil (pot_minter restart, Cookie-Refresh, `yt_auto_refresh_started`) | Sonnet | fertig (acd45b32); pot_minter-Restart unnoetig (Minter anonym); Android-Rust-Pfad kompiliert (dx-Build 643/643), nicht ausgefuehrt |
| P12 | Profil-Bereich in Einstellungen (umbenennen/loeschen) | Sonnet | fertig (544933a9), P12b (Settings-Login je Profil, yt_server_id-Sync) fertig |
| P13 | Review + Handtest mit Test-Config | Sonnet (Review), Nutzer (Handtest) | Review fertig: 6 Funde; 1,2,3,6 behoben (115aaff4); 5 (unix 0600) behoben; 4 (Legacy-Kopien beim Loeschen von default mitloeschen, Nutzerentscheidung a) behoben; Handtest offen |
Abnahme gesamt: `cargo test -p reader -p config -p components -p kopuz` (zuletzt 353 gruen, inkl. -p pages) + `cargo check -p kopuz`.
Nie gegen die echte Config starten (migriert echte Daten); Windows hat keinen Config-Dir-Override -> zweiter Windows-Benutzer
oder WSL mit XDG_CONFIG_HOME/XDG_CACHE_HOME auf Kopie.
Naechste Schritte fuer Qwen: keine eigenstaendigen.

## P12 – Einstellungen „Profile“ (fertig)
- `pages::settings_profiles::ProfileSettings` (Abschnitt oben in Settings, Anker `settings-profiles`); Kontext `ProfileManagement` wird von `kopuz::profile_settings::provide_profile_management` aus `ProfileSwitchCtx` bereitgestellt (ohne Kontext = Web-Build: kein Abschnitt; Legacy-Modus: Hinweistext).
- Logik + Tests: `reader::profile_manage::{rename_profile, remove_profile}` (Loeschen entfernt Profilverzeichnis, danach `isolated_profile::delete_profile` je YT-Server; aktives/letztes Profil verweigert).
- „Manage profiles“ im Switcher setzt `request_scroll_to_profiles()`.
- Nicht umgesetzt: „YouTube-Konto verknuepfen“ fuer lokale Profile (Plan Abschnitt 5) – kein Paket-Auftrag in P12.

### Lokaler Android-Build (Windows)
NDK r27b (27.1.12297006, wie CI) liegt in `%USERPROFILE%\Android\sdk\ndk`. Rust-Teil pruefen mit `dx build --package kopuz --platform android --target aarch64-linux-android`
(dx bringt OpenSSL selbst mit). Env: `ANDROID_NDK_HOME`/`NDK_HOME` = NDK-Pfad, `ANDROID_HOME=%USERPROFILE%\Android\sdk`, `CMAKE_GENERATOR=Ninja`
und `ninja.exe` aus VS BuildTools (`...\CMake\Ninja`) im PATH (sonst nimmt opusic-sys den VS-Generator). Der Gradle-Schritt scheitert, solange
SDK-Plattform 34 + Build-Tools 34 + Lizenzen fehlen; fuer die Rust-Pruefung egal. `cargo check --target aarch64-linux-android` allein geht nicht (OpenSSL).

## Runde 12 (Branch fix/android-stream-throttle): Song stockt alle paar Sekunden (Android)
Ursache gemessen 2026-12-09: googlevideo drosselt Anfragen OHNE Range-Header auf ~Bitrate (VISIONOS-URL: 32 kB/s
ohne, 9,9 MB/s mit `Range: bytes=0-`); ExoPlayer laesst den Header bei Position 0 weg -> Puffer lief staendig leer
(Pixel: 7x BUFFERING in 50 s). Fix: ResolvingDataSource setzt `bytes=0-` fuer *.googlevideo.com (PlaybackService.kt).
Zweiter Fund: play() -> cmdClear -> leere Playlist meldet ENDED, kommt nach dem Fast-Start an -> Engine hielt es fuer
Ende der 1-Track-Queue -> Autoradio ersetzte den gewaehlten Song nach ~3 s. Fix: ENDED nur bei mediaItemCount > 0.
Geraetetest (APK test/account-switcher-stream-fix = feat/account-switcher + beide Fixes): durchgehend PLAYING, kein
BUFFERING; Einzelsong per Suche -> kein "(ended)" nach clear, laeuft weiter (42 s, MediaSession-Titel korrekt).
403 auf dem Decipher-Fallback-Stream (20:56, waehrend VISIONOS bot-gecheckt war): anonyme Decipher-URL am PC
ohne Range 200, `bytes=0-` 206 -> Range-Header nicht die Ursache; vermutlich Sitzungsbindung (ExoPlayer ohne Cookies),
signed-in nicht nachgestellt. Dabei behoben: require-Shim fuer deno/node (ejs 0.9 lib.lib) -> Live-Test wieder gruen.
Offen: Absturz 17:35 "FORTIFY:
pthread_mutex_lock called on a destroyed mutex" beim Schliessen ununtersucht. Anzeige bei echtem Autoradio-Start ungeprueft.
Gemergt als PR #16, Release 0.7.134 (2026-12-09). Lyrics-Sync Android (ExoPlayer-Position) im selben PR, Geraet geprueft.

---

# HANDOFF – Podcasts + Hoerbuecher (Runde 14, Welle 2, Zweig t3/podcasts-audiobooks-design-interfaces)

Design: `docs/podcasts-audiobooks-plan.md` (Architektur, Datenmodell, UI-Skizze, Risiken, Reihenfolge, Auftragsvorlage, Testpfade).
Schnittstellen + Abnahmetests (Rumpfe `todo!()`): config/src/{spoken,podcast,audiobook}.rs, reader/src/podcast/*, reader/src/audiobook/*,
reader/src/spoken.rs, player/src/speed.rs, server/src/podcast.rs, hooks/src/spoken_policy.rs. Abnahmebefehle je Paket: Plan Abschnitt 9.
Qwen-Pakete aendern nie die Tests; widerspricht ein Test der Moduldoku -> `escalate` mit beiden Zitaten.

| ID | Ziel | Wer | Status |
|----|------|-----|--------|
| SP-C1..C4 | config/spoken.rs: Speed-Helfer, SpokenRef, SpokenPaths, Store-I/O (23 Tests, 20 rot) | Qwen-pc (ein Lauf) | offen |
| SP-R1..R4 | ids, date, text, url_policy (44 Tests) | Qwen-pc | offen |
| SP-R5 | parse_feed RSS+Atom (31) | Qwen-pc, nach 2 Fehlversuchen Sonnet | fertig (Sonnet A, 7956808d + 34cbdd1e), gemergt c95d75bd, 31 Tests |
| SP-R6..R10 | opml, chapters-json, merge, paths, state (65) | Qwen-pc | fertig: R6 75a1dfdf, R7 62eecf16, R9 5e616098+5b3d964d (Qwen-pc); R8 80795411, R10 fc766006 (Sonnet A); gemergt c95d75bd |
| SP-R11..R14 | audiobook group, chapters, mp4, scan (59) | Sonnet B | fertig: R12 944adf52, R13 bdf71b90, R11 570dc0f8, R14 00d0a7dc; gemergt 00d7dd00, 59 Tests gruen. Worktree kopuz-r15-fw ungenutzt -> kann weg |
| SP-R15/R16 | spoken.rs: Track-Bau, Gate, Weiterhoeren-Regal (15) | Qwen-fw | offen (nach C2) |
| SP-P1 | player/speed.rs WSOLA-Stretcher (16) | Qwen-pc, nach 2 Fehlversuchen Sonnet | fertig (Sonnet, a2054055), gemergt cef149fd; Handtest Klangqualitaet offen |
| SP-S1..S3 | server/podcast.rs fetch, download, subscribe/refresh (25, 2 gruen) | Sonnet D | fertig: S1 022f0d96, S2 9de48d3e, S3 55b355ed; gemergt 8eac9627, server 212 gruen. Folgepunkt: Redirect-Limit fest 5 pro Client, `FetchLimits::max_redirects` (3 fuer Kapitel) wird nicht pro Request angewandt |
| SP-H1 | hooks/spoken_policy.rs (7) | Qwen-fw | offen (nach C1, R15) |
| SP-H3, SP-T1 | Statistik-Gate, Scan-Ausschluss (Q1, exakte Fundstellen vorher per grep) | Qwen | offen |
| SP-P4, H2, H4, H5, H6, U1-U6, X1 | Player-Integration, Android, Controller, Store-Hook, Hintergrund, UI, Review | Sonnet | offen (SP-P2 fertig: Sonnet 73482e73, gemergt cef149fd, player 51 Tests; Handtest 0,5x/1,5x/3x, Seek, Pause offen) |
| SP-P3, SP-U7 | Web-Speed (Q1), Texte (Q8) | Qwen | offen |

Naechste Schritte fuer Qwen (Reihenfolge): PC: C1-C4, R1, R2, R3, R4, R6, R7, R9, R8, R10, R5, S1, S2, S3, P1. Framework: R11, R12, R13, R14, dann R15, R16, H1.
