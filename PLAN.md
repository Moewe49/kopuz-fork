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
