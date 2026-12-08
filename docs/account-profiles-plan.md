# Account-Profile (Konto-Umschalter) – Plan

Branch `feat/account-switcher`. Stand: Schnittstellen committet (`crates/config/src/profiles.rs`), Verhalten unveraendert.

**Ziel:** Rundes Profilbild oben rechts (Avatar des aktiven YouTube-Kontos) -> Menue mit Profilliste, Wechsel,
„Konto hinzufuegen“ (einmaliger YT-Browser-Login legt ein neues Profil an). Die Schwester sieht *ihre* YT-Empfehlungen
und Playlists und veraendert die des Besitzers nicht. Desktop und Android.

**Zielgruppe (ship-it-right):** Besitzer + Schwester am selben PC, ggf. Handy. Profile sind **keine Sicherheitsgrenze**
(kein PIN; Cookies liegen wie bisher im Klartext im Config-Verzeichnis). Nichts geht ausser an YouTube/Google selbst
(`account_menu` mit den Cookies des jeweiligen Profils, Avatar-GET vom Google-CDN).

---

## 1. Entscheidungen in Kurzform

| Thema | Entscheidung | Warum |
|---|---|---|
| Wo lebt der Wechsel? | `AppConfig` bleibt die **Laufzeit-Form**. Pro-Profil-Felder werden beim Laden *ueberlagert* und beim Speichern *abgespalten* (`profile_data()` / `with_profile_data()` / `without_profile_data()`). | Rund 60 Lese-/Schreibstellen (siehe Anhang A) bleiben **unveraendert**. Ein Feld-Umzug nach `Profile.*` haette alle angefasst und jede Menge Merge-Risiko erzeugt. |
| Speicherort | Eigene Dateien je Profil: `<config>/profiles/<id>/{account,listening,favorites,playlists,server_library,queue_state}.json`, `plays.jsonl`, `mixes.json`; Index `<config>/profiles.json`. | Wechsel = ein Bundle tauschen. Schreibt nicht mehr bei jedem Abspielen die ganze `config.json` (Perf-Bonus). Profil loeschen = Verzeichnis loeschen. Geheimnisse (Cookies) liegen getrennt von den geteilten Einstellungen. |
| Migration | `ProfileStore::migrate_legacy`: kopiert (nie verschiebt) in Profil `default`; Index wird **zuletzt** geschrieben; `config.json` -> einmalig `config.json.pre-profiles.bak`. | Verlustfrei, idempotent, abbruchsicher, Downgrade moeglich (Originale bleiben). Getestet (siehe 8). |
| Profil-ID | `default` fuer das migrierte Profil, sonst UUID; nur `[A-Za-z0-9_-]{1,64}` (wird Verzeichnisname). | Idempotenz/Tests; kein Path-Traversal ueber `profiles.json`. |
| Queue | pro Profil (`queue_state.json`). | Sonst sieht die Schwester, was der Besitzer zuletzt hoerte. |
| Wiedergabe beim Wechsel | stoppen (`ctrl.reset_for_backend_switch()` existiert), Queue des alten Profils vorher sichern, die des neuen pausiert wiederherstellen. | Sauberster Zustand; kein Audio aus dem falschen Konto. |
| Avatar | `account/account_menu` (youtubei, WEB_REMIX + Cookies) -> Name + Avatar-URL; Bild lokal ins Profilverzeichnis cachen; UI rendert nur die lokale Datei (Data-URI). Fallback: Initialen-Kreis (`Profile::initials`). | Offline-faehig, kein Hotlinking pro Render. |

### Zusaetzliche Felder pro Profil (ueber die Vorgabe hinaus – bitte kurz bestaetigen)

Beim Durchgehen der Leser/Schreiber stellte sich heraus, dass diese Felder *ohne* Profilbindung die Trennung aushebeln:

- `yt_auto_refresh`: liest YT-Cookies aus **dem einen** angemeldeten Desktop-Browser -> wuerde die Session der Schwester mit der des Besitzers ueberschreiben.
- `yt_oauth_refresh_token`: *ist* das Konto. (`yt_oauth_client_id/secret` bleiben geteilt = eigene Google-App des Besitzers.)
- `relay_url` + `relay_token`: Mixes liegen unter dem festen Relay-Key `mixes`; zwei Profile mit demselben Token wuerden sich gegenseitig ueberschreiben. Profil-IDs sind je Geraet verschieden, ein Namespace nach Profil-ID geht daher nicht – das Token ist der geraeteuebergreifende Schluessel. (Bestehende Relay-Konfig wandert ins Profil `default`.)
- `active_source`, `source_explicitly_set`: Ein Profil ohne YT-Konto muss auf „Lokal“ starten.
- `server`, `servers` (inkl. `yt_saved_cookies`, `yt_browser`, `yt_manual`): Konten samt Cookies; auch Jellyfin/Subsonic-Server sind personengebunden.

**Geteilt bleiben** (wie vorgegeben): Theme/Volume/EQ/Layout/Sprache/…, Musikordner, `offline_tracks`/Downloads, Radio,
`ytdlp_*`, `lastfm_api_key/secret` (App-Registrierung; `cover_fetcher` braucht sie profilunabhaengig), `lyrics_*`,
`device_id`, `search_source`, lokale Bibliothek (`library.json` ohne Server-Teil), `style_vectors.bin`/Audio-Analyse (inhaltsbasiert).

---

## 2. Datenmodell (committet)

`crates/config/src/profiles.rs`, re-exportiert aus `config`:

```rust
Profile { id, name, avatar_url, avatar_file, yt_server_id, soundcloud: Option<SoundCloudLink>, created_at }
SoundCloudLink { user_id, username, access_token, #[flatten] extra }   // reserviert, unbekannte Felder ueberleben Round-Trips
ProfileData { accounts: ProfileAccounts, listening: ProfileListening }  // account.json + listening.json
ProfilePaths { dir, account, listening, favorites, playlists, server_library, queue_state, plays_log, mixes }
ProfileStore { open, is_initialised, migrate_legacy, list, get, active, active_id, paths, active_paths,
               create, rename, set_avatar, set_yt_server_id, set_soundcloud, remove,
               load_data, save_data, load_active_config, save_active, switch_to }
ProfileError { Io, UnknownProfile, InvalidId, EmptyName, LastProfile, ActiveProfile, IndexTooNew, InvalidIndex }
AppConfig::{ profile_data, with_profile_data, without_profile_data }
```

- `soundcloud` ist `Option<SoundCloudLink>` mit `#[serde(default)]` + `flatten extra`: Das spaetere SoundCloud-Linking fuegt Felder hinzu, ohne Migration und ohne dass eine aeltere App sie beim Zurueckschreiben verliert.
- `profiles.json.version` (aktuell 1); eine neuere Datei wird von einer aelteren App **abgelehnt, nicht ueberschrieben** (`IndexTooNew`).
- Nicht in `config`: der **Server-Teil von `library.json`** (`jellyfin_tracks/albums/genres`, `album_added`, `last_yt_sync_at`, `last_yt_playlists_sync_at`, `server_artist_images`). `Library` liegt in `reader` (haengt von `config` ab) -> Paket P4. Wichtig, weil dort der YT-Bibliotheks-Mirror steckt: ohne Aufteilung sieht die Schwester Likes/Titel des Besitzers.

### Migration (Ablauf `migrate_legacy`)

1. Existiert `profiles.json` mit >=1 Profil -> `AlreadyMigrated`, **nichts** anfassen.
2. Sonst: Verzeichnis `profiles/default/`, `config.json` -> `config.json.pre-profiles.bak` (einmalig).
3. Pro-Profil-Felder des geladenen Alt-`AppConfig` -> `account.json` / `listening.json`.
4. `favorites.json`, `playlists.json`, `queue_state.json`, `plays.jsonl`, `mixes.json` **kopieren** (tmp + rename), Originale bleiben.
5. `profiles.json` zuletzt (atomar) = Commit-Punkt. Abbruch davor -> naechster Start wiederholt 2–4 (ueberschreibend).
6. Danach schreibt der normale Speicherpfad `config.json` ohne die Profil-Felder. `yt_server_id` = aktiver YT-Server, sonst erster gespeicherter.
7. Server-IDs bleiben unveraendert -> der isolierte Browser-Login (`isolated_profile::profile_dir(server_id)`) und alle Cookies des Besitzers funktionieren weiter.
8. Frische Installation: gleicher Pfad mit `AppConfig::default()`.

Aufraeumen der Alt-Dateien (Wurzel-`favorites.json` etc.) erst in einem **spaeteren Release** (P16), nicht jetzt.

---

## 3. Wechsel-Semantik

Ablauf `switch_profile(target)` (neues Modul `crates/kopuz/src/profile_switch.rs`, P5):

1. Guard: laeuft schon ein Wechsel -> ignorieren. `switching=true`, **`initial_load_done=false`**: alle Speicher-Effekte (`main.rs:2710-2774` Playlists/Library/Favoriten, Config-Writer, Queue-Saver) kehren damit sofort zurueck – das verhindert, dass Daten des alten Profils in die Dateien des neuen laufen.
2. Wiedergabe pausieren; ausstehende Config (`pending_config_snapshot`, Debounce `main.rs:~2440`) und Queue **jetzt synchron** in die *alten* Pfade schreiben; Playlists, Favoriten, Server-Bibliothek ebenso.
3. `ctrl.reset_for_backend_switch()` (stoppt Engine, leert Queue/History/Metadaten, bumpt `play_generation`, bricht Radio-Task ab).
4. `profile_store.switch_to(&config_snapshot, target)` -> speichert ausgehende Konto-/Hoerdaten, laedt eingehende, schreibt `profiles.json`. Fehler -> nichts angewendet, Toast `profile_switch_failed`, alter Zustand bleibt.
5. Eingehende Dateien laden (parallel, `spawn_blocking`): `favorites`, `playlists`, `server_library`, `queue_state` aus `profile_store.paths(target)`.
6. Anwenden: `config.set(new_cfg)`; `favorites_store`, `playlist_store` setzen; Server-Teil der `library` ersetzen (Lokal-Teil bleibt); `config::plays::set_log_path(paths.plays_log)`; Mixes-Pfad setzen (P11); `Queue` pausiert wiederherstellen.
7. **Zuruecksetzen:** `selected_album_id/playlist_id/artist_name/channel_id/mix_id`, `discover_*`, `search_query`, `current_route = Home`; globaler `MIX_STATE` (`mix_pipeline.rs`); `last_server_playlist_key` **auf den Schluessel des neuen Servers setzen** – sonst loescht der bestehende Identitaets-Watcher (`main.rs:2336-2371`: leert `jellyfin_playlists`, `jellyfin_tracks/albums`) die frisch geladenen Daten. (Der Watcher bleibt fuer den Server-Wechsel *innerhalb* eines Profils in den Einstellungen.)
8. Inhalts-Wurzel mit `key: "{profile_epoch}"` neu mounten -> alle seitenlokalen Signale/Resources (For-You, Home-Shelves, Discover-Caches) starten leer.
9. YT-gebundene Hintergrunddienste neu auf das neue Konto ausrichten (P10): `pot_minter_android::start` ist durch `STARTED` idempotent und wuerde die *alten* Cookies behalten -> `restart(cookies)`; Cookie-Refresh-Schleifen (`main.rs:~1006-1130, 2540-2640`) pruefen `config.server` bei jedem Lauf, bekommen aber beim Wechsel einen sofortigen Lauf statt 10-/45-min-Wartezeit; `yt_auto_refresh`/OAuth gelten jetzt je Profil.
10. Avatar/Name des neuen Profils im Hintergrund auffrischen (wenn aelter als 7 Tage oder fehlend). `initial_load_done=true`, `switching=false`.

Nicht zurueckgesetzt (geteilt): Lyrics-Cache/-Overrides, Cover-Cache, Offline-Tracks, `ACCOUNT_PREMIUM` (nach `user_id` geschluesselt), `VISITOR_DATA` (anonym, `player.rs:193`).

Web (`wasm32`): kein Umschalter, ein implizites `default`-Profil, Speicherung wie bisher (`web_storage`).

---

## 4. Avatar und Name abrufen

- Endpoint: `POST /youtubei/v1/account/account_menu` ueber das vorhandene `innertube::post(WEB_REMIX, "account/account_menu", json!({}), Some(cookies))` (`innertube.rs:223`; Cookies -> SAPISIDHASH wird dort bereits gesetzt).
- Antwort (aus dem YT-Web-Client bekannt, **hier noch nicht gegen eine echte Session verifiziert** – P1 testet zuerst Live, dann Fixture): `actions[0].openPopupAction.popup.multiPageMenuRenderer.header.activeAccountHeaderRenderer` -> `accountName.runs[0].text`, `accountPhoto.thumbnails[-1].url`, `channelHandle.runs[0].text`.
- Parser mit Fixture-Test in `crates/server/src/ytmusic/fixtures/` (wie `lyrics_web.json`); Pointer-Zugriff tolerant, Fehler -> `None` (dann Initialen).
- Avatar-Download: nur `https`, Host-Allowlist (`*.googleusercontent.com`, `*.ggpht.com`), max. 512 KB, max. 10 s, nur JPEG/PNG/WebP; Groesse auf `…=s96-c` normalisieren; Ablage `profiles/<id>/avatar.<ext>` (`Profile::avatar_file` = reiner Dateiname, `set_avatar` validiert). Kein Abruf fuer anonyme Server oder leere Cookies.
- Anzeige: Datei -> Data-URI (~5 KB) per `use_resource`; funktioniert identisch auf Desktop und Android (kein neues Custom-Protocol noetig).
- Name: Ist der Profilname noch `Default`, uebernimmt die UI den YT-Kontonamen (einmalig, `rename`). Eigene Umbenennung wird nie ueberschrieben.

---

## 5. UI-Spezifikation

**Komponente** `components::profile_switcher::ProfileSwitcher { compact: bool }` (P6). Liest `Signal<ProfileStore>` aus dem Context (in `App` bereitgestellt, P3), wird auf `wasm32` nicht gerendert.

**Button:** kreisrund, 28 px Desktop / 40 px Android (Touch), Avatarbild oder Initialen-Kreis (Farbe deterministisch aus `id`-Hash, Kontrast >= 4.5:1); `aria-label = profile_switcher_label`, `aria-haspopup="menu"`, `aria-expanded`; Fokusring sichtbar.

**Menue** (Desktop: verankert unter dem Button, rechtsbuendig, ~260 px, Android: Bottom-Sheet ueber die ganze Breite, Safe-Area beachten):
- Kopf `profile_menu_title`.
- Je Profil eine Zeile: Avatar 32 px · Name · Untertitel (YT-Handle bzw. `profile_local_only`) · Haken beim aktiven (`role="menuitemradio"`, `aria-checked`). Klick = wechseln; waehrend des Wechsels Spinner, Rest deaktiviert.
- Trenner · `profile_add_account` (Plus-Icon) · `profile_manage` -> `Route::Settings`, Abschnitt „Profile“.
- Schliessen: Escape, Klick ausserhalb, nach Auswahl. Pfeil-/Enter-Bedienung, Fokus zurueck auf den Button.

**Platzierung:**
- Desktop, `TitlebarMode::Custom`: rechts im Titelbalken vor den Fensterknoepfen (`titlebar.rs`, der `div` mit `onmousedown: stop_propagation`, ~Z. 37).
- Desktop, `TitlebarMode::System` (kein eigener Balken): schwebend `absolute top-2 right-4 z-50` in der Inhalts-Zeile (`main.rs:~3716`, `content_row_class`); `compact=true`. *(Gestaltungsfrage, im Praxistest pruefen – siehe Offene Punkte.)*
- Android: im mobilen Kopfbalken (`main.rs:~3796-3822`) rechts; ersetzt den Platzhalter `pr-10` des zentrierten Titels. Hamburger links bleibt.

**Einstellungen -> Abschnitt „Profile“** (P12, `pages/src/settings.rs` neben `ServerSettings` ~Z. 735): Liste mit Umbenennen, Loeschen (Bestaetigung, Text unten), „Neues lokales Profil“, pro Profil Status YT/Last.fm, „YouTube-Konto verknuepfen“ fuer lokale Profile (ruft den bestehenden Server-Hinzufuegen-Dialog; nach Speichern `set_yt_server_id`).

---

## 6. „Konto hinzufuegen“ je Plattform

Gemeinsam: **erst anmelden, dann Profil anlegen** – bricht der Nutzer ab, entsteht nichts. Ergebnis der Anmeldung = Cookie-Header -> `validate()` (`settings.rs`, bestehend) -> `derive_user_id` (Duplikat-Check gegen vorhandene Profile: gleiches Konto -> nur dorthin wechseln) -> `account_menu` (Name/Avatar) -> `ProfileStore::create(name, ProfileData{servers:[SavedServer yt_manual…], server:Some(MusicServer…)})` -> `switch_to`. Die Cookies landen sofort im **neuen** Profil, nie im aktiven.

- **Desktop (alle OS):** Dialog „Konto hinzufuegen“ = der vorhandene YT-Dialog (`settings_popups.rs`, „Sign in with Google“, ~Z. 365-420, plus Paste/OAuth als Fallback) im Profil-Modus (nur YouTube Music, Speichern legt Profil statt Server an). Der In-App-Login (`yt_webview_login.rs:132-135`) nutzt bisher ein **persistentes** WebView-Profil `cache/yt-login` – ein zweiter Login wuerde automatisch als Besitzer eingeloggt. Daher: Parameter „frisches Verzeichnis“, Verzeichnis vorher und nachher loeschen. Der CDP-Browser-Login (Linux/macOS) ist je Server-ID getrennt (`isolated_profile::profile_dir(id)`); die ID wird vor dem Login erzeugt.
- **Android:** `player::systemint::start_yt_login()` -> `android.rs:673 launch_login` -> `YtLogin.kt` (`showDialog`, ~Z. 46-113). Problem: `CookieManager` ist **prozessweit**; `YtLogin` wuerde das vorhandene Google-Login wiederverwenden, und der Hintergrund-`YtRefresh`/`PotMinter` rotiert immer das Konto im Cookie-Jar -> Rueckschreiben fremder Cookies ins aktive Profil. Loesung: (a) `YtLogin.start(context, fresh=true)` loescht vorher den Jar (`removeAllCookies`) und stellt nach der Erfassung den Jar des aktiven Profils wieder her; (b) neues `YtSession.applyJar(cookies)` setzt bei **jedem Wechsel und beim Start** den Jar auf die gespeicherten Cookies des aktiven Profils, bevor `YtRefresh`/`PotMinter` starten. **Risiko:** nur host-only `name=value`-Cookies auf `music.youtube.com`; Geraetetest noetig, ob Google die wiederhergestellte Session akzeptiert/rotiert (Fallback: Re-Login beim ersten Wechsel, Hinweis im Menue).
- **Lokales Profil ohne Konto:** `create(name, ProfileData::default())` – ueber Einstellungen (P12), nicht ueber das Menue.

---

## 7. Randfaelle

- **Profil ohne YT (lokal):** `server=None`, `active_source=Local`, Server-/YT-Bereiche verschwinden ueber die bestehende `config.server`-Logik; Avatar = Initialen; Untertitel `profile_local_only`.
- **Anonymer YT-Server:** Profil mit `yt_server_id`, aber kein `account_menu`-Aufruf (Cookies leer) -> Initialen.
- **Profil loeschen:** nicht das aktive, nicht das letzte (`ProfileError`); Bestaetigungsdialog; danach fuer jeden YT-`SavedServer` des Profils `isolated_profile::delete_profile(id)`; Verzeichnis inkl. Avatar wird von `remove` geloescht. Downloads/`offline_tracks` bleiben (geteilt).
- **Session verloren in einem Profil:** unveraendertes Verhalten (Re-Auth-Hinweis), aber nur fuer dieses Profil; kein automatisches Wechseln.
- **Relay:** je Profil (siehe 1). Geraete haben eigene Profillisten; gleiches Token = gleicher Zustand. Profillisten-Sync zwischen Geraeten ist **ausserhalb** des Umfangs.
- **Zwei Instanzen/Absturz beim Wechsel:** `profiles.json` wird atomar geschrieben; ein Abbruch nach `switch_to` aber vor Anwenden fuehrt beim naechsten Start in das neue Profil (Daten beider Profile intakt).
- **Beschaedigte Profildatei:** wird wie `config.json` als `.bak` gesichert und durch Defaults ersetzt, Meldung im Log.
- **Hand-editierte `profiles.json`:** ungueltige/doppelte IDs -> `InvalidIndex`; unbekanntes `active` -> erstes Profil.
- **Downgrade:** alte App liest `config.json` ohne Profil-Felder (leere Hoerdaten/Konto) – die Daten liegen unveraendert in `profiles/default/`; Wiederherstellung per `config.json.pre-profiles.bak`.
- **Schreibhaeufigkeit:** `save_active` schreibt `listening.json` bei jedem Config-Save mit; Optimierung „nur bei Aenderung“ ist P10-Zusatz, nicht noetig fuer Korrektheit.

---

## 8. Tests (in `cargo test -p config`, 56 gruen)

Migration verlustfrei (Felder, `yt_server_id`, Overlay-Round-Trip), idempotent (Fremd-`legacy` ueberschreibt nichts, Index byte-gleich), Sidecars kopiert + Originale bleiben + Backup einmalig, Abbruch-Wiederaufnahme, Wechsel tauscht Konto/Hoerdaten und behaelt Shared (Theme, API-Keys), `save_active` trennt `config.json`/Profil (Geheimnisse nicht in `config.json`), `remove` lehnt aktives/letztes ab, Namen (trim/truncate/leer), Path-Traversal (IDs, Avatar-Dateiname), `IndexTooNew`, `active`-Fallback, `SoundCloudLink`-Zukunftsfelder, Initialen.

---

## 9. Arbeitspakete

Abnahme-Kurzform: `cargo test -p <crate>` + `cargo check -p kopuz`. Worker: **Sonnet** = neue Logik/Design, **Qwen** = mechanisch nach Vorbild (exakte Stellen angegeben), **Haiku** = Suchen/Review. Qwen-Pakete duerfen nicht von unfertigen Sonnet-Paketen abhaengen (Abhaengigkeiten unten beachten).

| ID | Ziel | Dateien (exakt) | Abh. | Abnahme | Worker |
|---|---|---|---|---|---|
| **P0** | Schnittstellen + Migration + Tests | `crates/config/src/profiles.rs`, `crates/config/src/lib.rs` | – | `cargo test -p config` (56 ok), `cargo check -p kopuz` | **fertig** |
| **P1** | `account_menu` abrufen/parsen + Avatar-Download/-Cache (Allowlist, Limits) | neu `crates/server/src/ytmusic/account.rs`, `mod.rs` (+`pub mod`), Fixture `ytmusic/fixtures/account_menu.json` (erst Live-Abruf mit echter Session, dann anonymisieren) | P0 | `cargo test -p server account` | Sonnet |
| **P2** | i18n-Schluessel (Text siehe Anhang B), en + de; andere Locales fallen auf Englisch zurueck (`crates/i18n/src/lib.rs:21-33`) | `locales/en.ftl`, `locales/de.ftl` (am Dateiende anfuegen) | – | `cargo check -p i18n`; Schluessel in en == de | **Qwen** |
| **P3** | Boot/Persistenz auf Profile umstellen: `ProfileStore::open` + `migrate_legacy` + `load_active_config`; Pfad-Memos aus aktivem Profil; `persist_config_snapshot` -> `save_active`; `plays::set_log_path` aus Profil; `Signal<ProfileStore>` als Context | `crates/kopuz/src/main.rs` (Z. 1988-1991, 2029-2034, 2948-3058, `persist_config_snapshot` ~Z. 985-1000, Config-Writer ~Z. 2430-2450) | P0 | `cargo check -p kopuz`; Start mit Alt-Config zeigt unveraenderte Daten, `profiles/default/` entsteht | **fertig** (Logik + Tests in `crates/reader/src/profile_boot.rs`, Verdrahtung `main.rs`) |
| **P4** | Server-Teil der Bibliothek abspalten: `reader::ServerLibrary`, `Library::split_server/with_server`, lokales `library.json` ohne Server-Teil, einmalige Uebernahme aus altem `library.json` ins Profil, Tests | `crates/reader/src/models.rs` (`Library` ~Z. 117-168), `main.rs` Library-Save-Effekt (~Z. 2732-2752) | P0 | `cargo test -p reader` | **fertig** (`crates/reader/src/server_library.rs`) |
| **P5** | `switch_profile`-Ablauf (Abschnitt 3) inkl. Reset-Liste, Fehlerpfad, Toast | neu `crates/kopuz/src/profile_switch.rs`, `main.rs` (mod + Watcher-Schluessel Z. 2336-2371 neu setzen, `key:`-Remount der Inhaltszeile ~Z. 3716) | P3, P4 | `cargo check -p kopuz`; Handtest: A->B->A, Daten bleiben getrennt | **fertig** (siehe „Stand P5“; Handtest steht aus) |
| **P6** | `ProfileSwitcher`-Komponente + Menue + Avatar-Rendering (Data-URI, Initialen-Fallback), Tastatur/ARIA | neu `crates/components/src/profile_switcher.rs`, `components/src/lib.rs` | P0 (P2 fuer Texte) | `cargo check -p components`; visuelle Pruefung Desktop+Android-Breite | Sonnet |
| **P7** | Fertige Komponente an 3 Stellen einbauen: Titelbalken, schwebend im System-Titelbalken-Modus, Android-Kopfbalken | `crates/components/src/titlebar.rs` (~Z. 37, vor Minimieren-Button), `crates/kopuz/src/main.rs` (~Z. 3716 Inhaltszeile; ~Z. 3796-3822 Android-Header, `div.flex-1 … pr-10` ersetzen) | P6 | `cargo check -p kopuz` (+ Screenshot) | **Qwen** |
| **P8** | Konto hinzufuegen (Desktop): Profil-Modus des YT-Dialogs, frisches WebView-Verzeichnis, Duplikat-Check, `create` + `switch_to` | `crates/components/src/settings_popups.rs` (~Z. 285-440), `crates/kopuz/src/yt_webview_login.rs` (Z. 132-135), `crates/player/src/systemint/mod.rs` (Z. 71 `start_yt_login(fresh)`), `crates/pages/src/settings.rs` (`persist_yt_session` Z. 95 wiederverwenden) | P1, P3, P5, P6 | Handtest Windows: zweites Google-Konto, kein Auto-Login als Besitzer | Sonnet |
| **P9** | Konto hinzufuegen + Cookie-Jar je Profil (Android) | `android-src/java/com/temidaradev/kopuz/YtLogin.kt` (`start`, `showDialog`), neu `YtSession.kt` (`applyJar`), `crates/player/src/systemint/android.rs` (Z. 673 `launch_login`), Aufruf bei Wechsel/Start in `profile_switch.rs`/`main.rs` | P8 | CI `mobile.yml` APK, Geraetetest (Pixel): zwei Konten, Wechsel, Home zeigt je eigene Empfehlungen | Sonnet |
| **P10** | YT-Hintergrunddienste profilfaehig: `pot_minter_android::restart(cookies)`, sofortiger Refresh-Lauf nach Wechsel, Avatar-Refresh bei Aktivierung, `listening.json` nur bei Aenderung schreiben | `crates/kopuz/src/pot_minter_android.rs` (`start` Z. 23), `main.rs` (Z. ~1006-1130 Refresh-Funktionen, ~2000-2027 Minter-Effekte, ~2540-2640 Schleifen) | P5 | `cargo check -p kopuz`; Log zeigt Refresh fuer neues Profil | **fertig** (siehe „Stand P10“; Handtest + Android-Build stehen aus) |
| **P11** | Mixes-Datei je Profil: `set_mixes_path` nach dem Muster `config::plays::set_log_path` (`plays.rs:69-86`), `mixes_path()` darauf umstellen, `MIX_STATE` bei Wechsel zuruecksetzen | `crates/pages/src/server/mix_pipeline.rs` (Z. 49-65 `mixes_dir/mixes_path`; **nur** `mixes_path`, `style_vectors.bin` bleibt in `mixes_dir()`), Aufruf in `profile_switch.rs`/`main.rs` Z. 1989 | P3 | `cargo test -p pages mix` | **Qwen** |
| **P12** | Einstellungen „Profile“: Liste, Umbenennen, Loeschen (+ `isolated_profile::delete_profile` je YT-Server), neues lokales Profil, Konto verknuepfen | `crates/pages/src/settings.rs` (~Z. 735), ggf. neu `crates/pages/src/settings_profiles.rs` | P5, P6, P2 | `cargo check -p pages`; Handtest | Sonnet |
| **P13** | Zusammenfassende Review (adversarial, ship-it-right Abschnitt 3: Fremder liest Dateien; Grep nach Cookies/Pfaden in Logs/`profiles.json`; Idempotenz, Zweitlauf, Deinstallation) | gesamter Diff | P8-P12 | Bericht | Haiku (klein) / Sonnet (Sicherheit) |
| **P14** | Mechanisch: nach jedem Paket `cargo fmt` (nur geaenderte Dateien!), `cargo clippy -p <crate>`, `cargo test -p <crate>` ausfuehren und Ausgabe melden | – | je Paket | gruen | Qwen |
| **P15** | SoundCloud-Konto je Profil (spaeter): `Profile.soundcloud` fuellen, Link-UI, `soundcloud/native.rs` Token je Profil | `crates/server/src/soundcloud/`, `profiles.rs` nur befuellen (kein Schema-Umbau) | P5 | – | Sonnet (spaeter) |
| **P16** | Alt-Dateien im Config-Wurzelverzeichnis (`favorites.json`, `playlists.json`, `queue_state.json`, `plays.jsonl`, `mixes.json`, Server-Teil von `library.json`) nach >= 2 Releases entfernen | `profiles.rs` (`legacy_sidecars`), `main.rs` | P3 | – | Qwen (spaeter) |

Reihenfolge: P2 · P1 · P4 · P3 parallel moeglich (verschiedene Crates; `main.rs` nur durch P3 -> P5 -> P7/P10 nacheinander) -> P5 -> P6 -> P7 -> P8 -> P9 -> P10/P11 -> P12 -> P13.
Parallel-Regel: Qwen-Pakete im selben Checkout nach Crate trennen; `cargo fmt`/`--fix` nie parallel zu anderen Paketen.

---

## 10. Offene Punkte / Risiken

1. **`account_menu`-Antwortform** und **Android-Cookie-Jar-Restore** sind ungeprueft (brauchen eine echte Session bzw. ein Geraet). Beides ist in P1/P9 als erster Schritt eingeplant; Fallback ist Initialen bzw. Re-Login.
2. **Schweben im System-Titelbalken-Modus** (Desktop) kann Seiteninhalt ueberdecken – im Praxistest pruefen; Alternative: Eintrag im Sidebar-Fuss.
3. Die erweiterte Pro-Profil-Liste (Abschnitt 1: `yt_auto_refresh`, OAuth-Refresh-Token, Relay, `active_source`) geht ueber die Vorgabe hinaus – fachlich noetig, bitte bestaetigen.
4. `listening.json` wird bei jedem Config-Save mitgeschrieben (wie bisher `config.json`); bei sehr grosser `play_history` P10-Optimierung vorziehen.
5. Kein PIN/Sperre: Jedes Profil kann von jedem gewaehlt werden (gewollt: „wie ueberall“); Cookies im Klartext wie bisher.

---

## Stand P3/P4 (fuer P5 und folgende)

- `reader::profile_boot` (nur nicht-wasm): `open_store` (Migration + Uebernahme des Server-Teils von `library.json` ins Profil `default`, nie loeschen), `data_paths`, `load_config`/`persist_config`, `load_library`/`save_library`. `main.rs` ruft nur diese auf.
- Context: `Signal<config::ProfileStore>` per `use_context_provider` in `App`; Pfad-Memos (`data_paths`, `playlist_path`, `favorites_path`, `queue_state_path`) lesen das Signal und aktualisieren sich bei Wechsel selbst. `config::plays::set_log_path` wird bei jedem Render aus `data_paths` gesetzt.
- **Legacy-Modus:** ist `profile_store.read().is_initialised() == false` (kaputte/zu neue `profiles.json`, Migration fehlgeschlagen), gilt das alte Layout (`server_library = None`, alles in `config.json`/`library.json`). Der Platzhalter-Store liegt dann unter `<config>/.profiles-unavailable/` – P5/P6 muessen Wechsel/Anlegen in diesem Zustand verweigern.
- `Library::save` schreibt nur noch den lokalen Teil (`save_complete` = altes Einzeldatei-Layout, `save_split` = lokal + Profil). Die direkten Aufrufe in `components` (Cover, Loeschen) bleiben dadurch korrekt.
- Android: `config/profiles` und `config/config.json*` sind vom Cloud-Backup ausgenommen (Cookies); Favoriten/Playlists der Profile werden dort dadurch nicht mehr gesichert.

## Stand P5 (fuer P7 und folgende)

- **Persistenz-Logik** (getestet, `cargo test -p reader`): `reader::profile_boot::{load_incoming, commit_switch, Outgoing, IncomingData, data_paths_for}`. `commit_switch` schreibt zuerst alles des alten Profils, aktiviert das Ziel zuletzt (`switch_to`) – bei jedem Fehler bleibt der Store unveraendert. Dazu `account_refresh_due` / `apply_account_info` (Name nur ersetzen, solange er `Default` heisst; alter Avatar nur loeschen, wenn er `avatar-*` heisst). `DataPaths` hat jetzt `mixes`.
- **UI-Ablauf**: `crates/kopuz/src/profile_switch.rs`, `ProfileSwitchCtx` (Copy, per Context aus `App`): `begin_switch(id)` (Hintergrund-Task, Fehler -> Toast `profile_switch_failed`), `switch_profile(id).await`, `create_local_profile(name)`, `refresh_active_account()` (einmal pro Start + nach jedem Wechsel; nur wenn Name/Avatar fehlen oder > 7 Tage alt).
- **Schreiber pausieren beim Wechsel**: Config- und Queue-Writer in `main.rs` ueberspringen ihren Lauf, solange `initial_load_done == false`; der Queue-Writer liest den Pfad erst beim Schreiben (vorher war er beim Mount festgenagelt – haette nach einem Wechsel in die alte Queue-Datei geschrieben).
- **Watcher-Schluessel**: `server_identity_key` (main.rs) wird vom Watcher *und* vom Wechsel benutzt.
- **Mixes**: `mix_pipeline::set_mixes_path` / `reset_mix_state` (Boot + Wechsel).
- **P7**: nur `profile_switch::ProfileSwitcherHost { compact: bool }` einsetzen (benoetigt den Context aus `App`; rendert nichts im Legacy-Modus). Danach `#![allow(dead_code)]` oben in `profile_switch.rs` entfernen.
- ~~Offen (P10)~~ erledigt, siehe „Stand P10“.

## Stand P8 (Konto hinzufuegen, Desktop)

- **Ablauf:** Menue „Konto hinzufuegen“ -> `ProfileSwitchCtx.add_account_open` -> `AddAccountHost` (einmal in `App`, neben `ToastHost`) zeigt `components::settings_popups::AddAccountPopup` (Google-Button + Cookie-Paste-Fallback, nicht Android). Anmelden startet `player::systemint::start_yt_login_fresh()`; `yt_webview_login` nutzt dafuer ein **neues** Verzeichnis `<cache>/yt-login-fresh-<uuid>` (vorher `sweep_fresh_login_dirs`, nachher nach Schliessen des WebViews geloescht). Settings-Login (`start_yt_login()`) unveraendert (`cache/yt-login`).
- Danach `ProfileSwitchCtx::begin_add_account(cookies)`: `sanitize_header` -> `validate_cookies` -> `derive_user_id` -> Duplikat-Check (`reader::profile_add::find_duplicate_account`, vergleicht gespeicherte Cookies/`user_id` aller Profile + Live-Cookies des aktiven) -> bei Treffer Toast `profile_already_added` + `switch_profile` -> sonst `ProfileStore::create("Default", yt_account_data)` (Cookies nur in den neuen Profildateien) -> `fetch_account` + `apply_account_info` (Name/Avatar) -> `switch_profile`. Abbruch/Fenster zu/Timeout -> Toast `profile_signin_cancelled`, nichts angelegt. Fehler -> `profile_add_failed`.
- `cancel_yt_login()` schliesst ein noch offenes Anmeldefenster, wenn der Dialog verworfen wird (auch beim Schliessen nach Erfolg: dann No-op).
- Android (P9): siehe „Stand P9“.
- Neue i18n-Schluessel: `profile_add_hint`, `profile_add_signin`, `profile_add_waiting`, `profile_add_paste`, `profile_add_paste_button` (en + de).

## Stand P10 (YT-Hintergrunddienste je Profil)

- **Epoche + Besitzer** (`config::services`, getestet): globale `current_epoch()`/`bump_epoch()`/`epoch_is_current(e)` (von `ProfileSwitchCtx::apply` als Erstes hochgezaehlt, auch aus `spawn_forever`-Tasks lesbar) und `ServiceOwner` = (Epoche, Server-Id) unter dem ein Dienst gestartet wurde. `YtServices::for_config(&AppConfig)` entscheidet, welche Dienste ein Profil braucht (Profil ohne YT-Server -> keiner); `jar_matches_profile_account` verhindert, dass ein fremdes Konto (Browser, Android-Jar) die Cookies des Profils ersetzt (nur wenn beide `yt-`-Ids bekannt und verschieden).
- **Schleifen** (`main.rs`): `yt_auto_refresh_started` & Co. sind jetzt `Signal<Option<ServiceOwner>>` (auto-refresh, OAuth, Browser-CDP, Android-`YtRefresh`; Keepalive-Identitaet traegt den Besitzer mit). Wechsel => neuer Besitzer => Effekt startet sofort eine neue Schleife (erster Durchlauf sofort), die alte beendet sich beim naechsten Aufwachen. Alle `run_*`-Funktionen pruefen nach dem `.await` `owner_holds`/`may_adopt_jar`, bevor sie in `config` schreiben.
- **Minter:** desktop (wry) und Android (`PotMinter.kt`) laden bewusst *anonym* (`cookies` ist dort ungenutzt), haengen also an keinem Konto -> kein `restart` noetig; er startet nur, wenn ein YT-Server aktiv ist, und bleibt sonst untaetig.
- **`spawn_forever`-Schreiber mit Epochen-Pruefung:** `mix_pipeline::run` (Relay-Antwort, Build, Publish; `RUNNING` wird beim Wechsel freigegeben und nur von der eigenen Epoche zurueckgesetzt), Radio-Nachladen `blend_into_upcoming` in `discover.rs`, `search_results.rs`, `track_menu.rs`.
- **Bewusst nicht angefasst:** Download-Worker/Playlist-Download (globale Queue, kein Profilzustand), Jam-Schleife (eigener Zustand), Audio-Analyse-Schleife (liest `config` je Durchlauf, schreibt in gemeinsamen Vektor-Store).
- **Offen:** Android-Gesamtbau ungeprueft; Cookie-Jar je Profil auf Android (P9), solange gilt der Konto-Abgleich als Schutz (fremdes Jar wird ignoriert, Re-Login noetig).

## Stand P9 (Android, Cookie-Jar je Profil)

- **Anmeldung startet immer ausgeloggt:** `start_yt_login`/`_in`/`_fresh` rufen auf Android `YtLogin.start(context, fresh=true)`. Der prozessweite `CookieManager`-Jar wird per `removeAllCookies` (+ `WebStorage.deleteAllData`) geleert, bevor Google laedt; bricht der Nutzer ab, stellt `YtSession.restoreAndRefresh` den vorherigen Jar wieder her. Erfasste Cookies gehen wie bisher nur an den Aufrufer (neues Profil bzw. aktives Profil in den Einstellungen).
- **Kein Durchsickern des Jars:** `YtLogin.active` sperrt `YtRefresh` (Reload + Report), solange der Dialog offen ist. Der `YtRefresh`-Loop in `main.rs` uebernimmt einen Jar eines anderen Kontos weiterhin nie (`may_adopt_jar`); stattdessen ruft er je Loop einmal `player::systemint::restore_yt_jar(config::services::restorable_jar(token))` -> `YtSession.restoreAndRefresh`: Jar leeren, die eigenen Cookies des Profils setzen (`.youtube.com`, Secure, Max-Age 400 d), `YtRefresh` neu laden. Ohne brauchbare Cookies (leer/`oauth:`/ohne 3PSID+3PAPISID) wird der Jar nur geleert. Ein zum Konto passender Jar bleibt unberuehrt (Einzelprofil-Nutzer merken nichts).
- **Risiko / Geraetetest:** wiederhergestellt werden nur die `music.youtube.com`-Cookies (kein `.google.com`-Login); ob Google die Sitzung weiter rotiert, ist offen (Fallback: Re-Login ueber „Konto hinzufuegen“/Einstellungen). Cookie-Einfuegen bleibt auf Android aus.

---

## Anhang A – Leser/Schreiber der Pro-Profil-Felder (bleiben unveraendert, da Overlay)

- `listen_counts`: `components/track_menu.rs:376`, `hooks/use_player_task.rs:110,113,1004,1082`, `kopuz/main.rs:2095-2099`, `pages/local/activity.rs:40`, `pages/local/home.rs:319`, `pages/server/activity.rs:37-57`, `pages/server/home.rs:580`, `pages/server/mix_pipeline.rs:126`, `reader/rediscover.rs:9`
- `play_history`: `hooks/use_player_task.rs:122`, `pages/for_you_view.rs:86`, `pages/local/home.rs:85,105,181`, `pages/server/home.rs:246,258,383,626`, `reader/for_you.rs:88`
- `recently_played(_server)`: `pages/local/home.rs:86,259,296`, `pages/server/home.rs:247,514,556`, `pages/server/mix_pipeline.rs:202`, `reader/for_you.rs:90`, `reader/rediscover.rs:21`
- `lastfm_session_key`, `musicbrainz_token`: `hooks/use_player_controller/scrobbling.rs:30,57`, `pages/settings.rs:1028-1052`
- `yt_oauth_refresh_token`: `components/settings_popups.rs:640`, `kopuz/main.rs:1059,2577,2592`, `server/ytmusic/verify_session_keepalive.rs:20`
- `relay_url/relay_token`: `components/jam.rs:123-141`, `components/settings_items.rs:1403-1495`, `pages/server/mix_pipeline.rs:182-183`
- `server`/`servers`: `pages/settings.rs` (Z. 95, 278, 515 `handle_switch_server`, 735 `ServerSettings`), `kopuz/main.rs` (Minter-/Refresh-Effekte, Identitaets-Watcher), `pages/server/*`
- Direkte Dateizugriffe: `main.rs:1988-1991, 2029-2034` (Pfade), `main.rs:2710-2774` (Speicher-Effekte), `main.rs:2948-3058` (Laden), `mix_pipeline.rs:49-65`, `config/plays.rs:69-86`
- Dateien, die **geteilt** bleiben und nur `config.json`-Felder lesen: `window_state.rs:46`, `main.rs:1378-1383` (`titlebar_mode`, Fenstergroesse) – unveraendert.

## Anhang B – i18n-Schluessel (P2; en / de)

```
profile_switcher_label = Switch account | Konto wechseln
profile_menu_title = Profiles | Profile
profile_add_account = Add account | Konto hinzufügen
profile_manage = Manage profiles | Profile verwalten
profile_local_only = Local only (no YouTube account) | Nur lokal (kein YouTube-Konto)
profile_switching = Switching profile… | Profil wird gewechselt…
profile_switch_failed = Could not switch profile: { $error } | Profilwechsel fehlgeschlagen: { $error }
profile_add_failed = Could not add the account: { $error } | Konto konnte nicht hinzugefügt werden: { $error }
profile_already_added = This account is already a profile. | Dieses Konto ist bereits ein Profil.
profile_signin_cancelled = Sign-in cancelled | Anmeldung abgebrochen
profile_default_name = Default | Standard
profile_rename = Rename | Umbenennen
profile_name_label = Profile name | Profilname
profile_new_local = New local profile | Neues lokales Profil
profile_link_youtube = Link YouTube account | YouTube-Konto verknüpfen
profile_delete = Delete profile | Profil löschen
profile_delete_confirm = Delete "{ $name }" with its favourites, playlists and listening history? This cannot be undone. | Profil „{ $name }“ mit Favoriten, Playlists und Hörverlauf löschen? Das lässt sich nicht rückgängig machen.
profile_delete_active = Switch to another profile before deleting this one. | Wechsle zu einem anderen Profil, bevor du dieses löschst.
profile_settings_title = Profiles | Profile
profile_signed_in_as = Signed in as { $name } | Angemeldet als { $name }
```
(`profile_default_name` ist reine Anzeige: Die UI ersetzt den gespeicherten Namen `Default` durch die lokalisierte Variante.)

## Stand P12b (YouTube-Konto in einem lokalen Profil verknuepfen)

- **Login-Verzeichnis je Profil:** Der Settings-Login (Google-Button in `ServerServiceFields`) nutzt `reader::profile_add::persistent_login_dir_name(active_id)`: Profil `default` -> `yt-login` (Altbestand bleibt angemeldet), sonst `yt-login-p-<id>` (bewusst nicht `yt-login-<id>`, sonst koennte eine id `fresh-…` vom `yt-login-fresh-*`-Sweep geloescht werden). Weg: `player::systemint::start_yt_login_in(Some(name))` -> `take_yt_login_dir()` -> `yt_webview_login::open_if_wanted` (Name wird erneut mit `is_persistent_login_dir_name` geprueft, sonst `yt-login`).
- **Profil loeschen:** `settings_profiles` ruft nach erfolgreichem `remove_profile` `reader::profile_add::remove_profile_login_dir` in einem Hintergrund-Thread (Retry, WebView2 haelt Dateien kurz).
- **Verknuepfung:** `profile_boot::sync_yt_server_id` setzt/loescht `Profile.yt_server_id` passend zum YT-Server der Laufzeit-Config; `refresh_active_account` ruft es zuerst auf, `main.rs` loest es (und den Name/Avatar-Abruf) bei jeder Aenderung der YT-Anmeldung des aktiven Profils aus.
- Kein eigener „YouTube-Konto verknuepfen“-Knopf: der bestehende „Server hinzufuegen -> YouTube Music“-Dialog der Einstellungen ist der Weg.
