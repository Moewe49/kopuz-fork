# PLAN – feat/for-you-und-kontextmenue

Start: 2026-12-01 18:07. Checks: `cargo check --workspace`, `cargo clippy -p <crate>`, `cargo test -p reader -p config -p components`
(cmake comes from the VS Build Tools on PATH: `...\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`).

## Findings (exploration)
- **Playlist context menu bug, cause A:** YT Music playlists (Discover / Home / Search → `Route::DiscoverPlaylist`) and mixes
  (`Route::MixDetail`) render through `components/src/track_list_page.rs` (`TrackListRow`). It has **no** context menu:
  no `oncontextmenu` and no `DotsMenu`.
- **Cause B (Android, every list):** in `track_row.rs`, long-press (600 ms) calls `on_long_press` and switches on selection
  mode. Selection mode hides the `DotsMenu`, so long-press never opens a menu. On Windows the right-button `onmousedown` also
  starts the long-press timer.
- Menu actions are built inline in `track_row.rs` with hardcoded indices. "Start radio" exists only for `ytmusic:`
  tracks. "Go to album/artist" is not in the menu. The queue (`queue_list_view.rs`) has no menu at all.
- Listening data: `AppConfig.play_history` (plays + last_played per track key), `listen_counts`, `recently_played(_server)`,
  `plays.jsonl` (timestamped events, `config::plays`), `favorites.json`. Skips/ratings are **not** stored.
  Genre is stored only per album (`Album.genre`).

## Packages
| # | Package | Files (exclusive) | Who |
|---|---------|-------------------|-----|
| A | Shared context menu `TrackContextMenu` + `TrackMenuSpec` (actions: play next, add to queue, add to playlist incl. new playlist, song radio, go to album, go to artist, remove from playlist, plus existing ones such as download/share/metadata/delete/select). Refactor `track_row.rs` onto it. Long-press opens the menu (selection via a "Select" action); right-click no longer starts the long-press timer. | `components/src/track_menu.rs` (new), `track_row.rs`, `dots_menu.rs`, `track_list_view.rs`, `normal|modern/showcase.rs`, `showcase.rs`, `lib.rs` (components) | Sonnet |
| B | Local song radio: pure function `reader::song_radio::build` + unit tests | `reader/src/song_radio.rs` (new), `reader/src/lib.rs` | Qwen-pc |
| C | For You ranking: pure module `reader::for_you` (sections: heavy rotation, rediscover, more from <artist> ×N, your genres ×N, favorites mix) + unit tests | `reader/src/for_you.rs` (new) (`lib.rs` mod line is added by the orchestrator) | Sonnet |
| D | i18n keys (en/de translated, all other locales get English text) | `locales/*.ftl` | Qwen-fw |
| E | Wire the menu into the remaining views: `track_list_page.rs` (playlists/mixes), `queue_list_view.rs`, search, artist pages | depends on A | Sonnet/Qwen after A |
| F | For You home: integrate sections into `pages/src/local/home.rs` + `server/home.rs`, update `HOME_SECTION_KEYS` + migration of saved section lists, move generic sections down | `pages/src/{local,server}/home.rs`, `pages/src/home.rs`, `config/src/lib.rs` | Sonnet after C |
| G | Review of the whole diff + fixes | – | Sonnet |

Order: A ‖ B ‖ C ‖ D in parallel → E (after A+B), F (after C+D) → checks → G → commits per package.

### i18n keys (fixed, for D)
home_section_for_you_heavy_rotation = "On heavy rotation" / "Gerade oft gehört"
home_section_for_you_rediscover = "Rediscover" / "Wiederentdecken"
home_section_for_you_more_from = "More from { $artist }" / "Mehr von { $artist }"
home_section_for_you_genre = "Your { $genre } picks" / "Dein { $genre }-Mix"
home_section_for_you_favorites = "From your favorites" / "Aus deinen Favoriten"
menu_go_to_album = "Go to album" / "Zum Album"
menu_go_to_artist = "Go to artist" / "Zum Künstler"
menu_song_radio = "Start song radio" / "Song-Radio starten"
menu_select = "Select" / "Auswählen"
menu_new_playlist = "New playlist…" / "Neue Playlist…"
for_you_empty = "Listen to a few songs and your personal picks will show up here." / "Hör ein paar Songs – dann erscheinen hier deine persönlichen Empfehlungen."

---

# Lauf 2 (Start 2026-12-01 19:13)

## Findings (Haiku exploration + audits, Sonnet Android analysis)
- Queue: `PlayerController` (hooks/use_player_controller.rs) has queue + shuffle_order + current_queue_index + history, but no remove function. Android mirror: `android_exo::reorder_upcoming`. `insert_queue_tracks` (queue_list_view.rs) does not shift current/history in the non-shuffle branch (bug).
- YT ownership: no owner field is parsed. Candidate signal: `musicEditablePlaylistDetailHeaderRenderer` in the `VL<id>` browse response (only present for editable playlists). Removal goes by videoId (first occurrence).
- Dead entries: server/artist.rs "Delete" (handler only closes the menu), discover.rs SongListShelf "Add to playlist" (only closes the menu).
- Skips: not recorded. Backwards-compatible approach: a separate skip line that old readers drop (missing required PlayEvent fields). `compute`/for_you must filter it.
- Android stops after ~6 songs: refill runs on its own engine thread with a 20-item window. Most likely the stream resolve fails in the background (PoToken/decipher WebView frozen) → `refill_window` aborts at the first failure and only retries on transitions. Not unambiguous without logcat → analysis only, no blind fix.

## Packages Lauf 2
| # | Package | Files (exclusive) | Who |
|---|---------|-------------------|-----|
| R1 | Remove from queue (controller + pure helper + tests + Android sync), menu entry, fix the insert_queue_tracks index bug | hooks/src/use_player_controller.rs, components/src/queue_list_view.rs, components/src/track_menu.rs | Sonnet |
| R2 | Record skips (desktop + Android), skip lines in plays.jsonl, compute filters, For You devalues skipped songs/artists, tests; migration edge-case tests | config/src/plays.rs, config/src/lib.rs (tests only), hooks/src/use_player_task.rs, hooks/src/android_exo.rs, reader/src/for_you.rs, pages/src/for_you_view.rs, pages/src/listening_stats.rs | Sonnet |
| R3 | YT ownership (editable flag) + remove in own YT playlists; dead entries (server artist Delete, SongListShelf Add to playlist); playlist_detail move up/down with missing tracks (occurrence mapping as a pure fn + tests); track_list_page remove by identity; server home artist normalisation | server/src/ytmusic/*, pages/src/server/discover.rs, pages/src/server/artist.rs, components/src/showcase.rs + normal/modern showcase.rs, components/src/playlist_detail.rs, components/src/track_list_page.rs, pages/src/server/home.rs | Sonnet |
| Q1 | i18n key `menu_remove_from_queue` (+ `playlist_remove_failed`) with fixed text in 21 locales | locales/*.ftl | Qwen-pc |
| Q2 | Key menu state by index instead of path (pattern from track_list_view.rs) | components/src/search_genre_detail.rs, pages/src/server/search.rs | Qwen-fw |
| Q3 | SoundCloud rows keyed by track path instead of `{idx}` | components/src/soundcloud_search.rs | Qwen-pc |
| RV | Review of the Lauf 2 diff + fixes | – | Sonnet |

i18n (fixed): `menu_remove_from_queue` = "Remove from queue" / de "Aus Warteschlange entfernen"; `playlist_remove_failed` = "Couldn't remove from playlist" / de "Konnte nicht aus der Playlist entfernt werden". All other locales get the English text.
