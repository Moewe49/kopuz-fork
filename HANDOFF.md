# HANDOFF – fix/home-rows-offline-line

Status as of 2026-12-02 (Lauf 4). Budget at start: GRUEN.
Build: put cmake from the VS Build Tools on PATH for the session:
`C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`

## Goals (user report)
1. Home "New Releases" shows only the user's own (years-old) likes; should show genuinely new releases the user likes / might like.
2. Home "Recently Added" shows random albums, not recently added ones.
3. False "No internet — switched to offline mode" banner; "Keep server mode" brings everything back → connectivity check misfires.
4. Stray line: Android – vertical line on the left edge; Windows – line at the bottom edge, disappears after resizing the window.

## Packages
| ID | Goal | Files | Acceptance | Status | Worker |
|----|------|-------|------------|--------|--------|
| H1 | New Releases + Recently Added rows (goals 1+2) | crates/pages/src/server/home.rs (+ helper module), server/ytmusic as needed | `cargo check --workspace --all-targets`, `cargo test -p pages -p server` green | done (merged wf/h1-home-rows-fix); open: YT 'recently added' = first-seen album, not latest like | Sonnet impl+fix, Sonnet/Haiku review |
| H2 | Connectivity check without false offline (goal 3) | crates/kopuz/src/main.rs (monitor ~L2711) | `cargo check`, `cargo test -p kopuz connectivity` (9) | done (merged wf/h2-offline-fix) | Sonnet impl+fix, Sonnet/Haiku review |
| H3 | Stray line (goal 4) | layout CSS / main.rs root markup | `cargo check`; Android: collapsed drawer kept 1px border-r -> visibility:hidden; Windows: html overflow-y auto + #main height (hypothesis) | done, needs device check | Sonnet impl+fix, Sonnet/Haiku review |
| H4 | Merge + acceptance | – | `cargo check --workspace --all-targets` green; tests pages/reader/server/components/kopuz/config/hooks all green | done: PR #5 merged (by user before checks finished -> locale-parity fix cherry-picked to master e1111391); tag v0.7.127; GitHub Actions outage swallowed the pushes, release run dispatched manually + delayed tag run; release v0.7.127 Latest with all 5 assets: https://github.com/Moewe49/kopuz-fork/releases/tag/v0.7.127 | me |

## Notes
- `gh release list` (GraphQL) showed 3 phantom drafts "v0.7.127" with the same createdAt as the real release; REST API lists no drafts -> likely outage cache artefact. Recheck; delete only if they appear in REST with own ids.

## Device checks still needed
- YT: New Releases row fills after background fetch (cache `new_releases.json`, 12h TTL, 90min backoff on empty); Explore subtitle parsing unverified.
- Jellyfin/Subsonic: Recently Added via DateCreated / getAlbumList2 newest.
- Offline banner no longer appears falsely; after real airplane mode it switches and comes back.
- Android left line gone; Windows bottom line at 125/150% DPI.

## Next steps for Qwen
(only filled in on abort)
