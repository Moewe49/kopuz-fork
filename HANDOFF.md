# HANDOFF – feat/for-you-und-kontextmenue

Status as of 2026-12-01 (Lauf 3: review + release). Budget at start: GRUEN.
Build: put cmake from the VS Build Tools on PATH for the session:
`C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`

## Packages Lauf 3
| ID | Goal | Files | Acceptance | Status | Worker |
|----|------|-------|------------|--------|--------|
| V1 | Review of the diff a25ec601..HEAD (3 dimensions) + adversarial counter-check | – (read-only) | Findings list with verdict | done: 3 confirmed (1 HIGH, 2 MEDIUM), 3 refuted | Sonnet |
| V2 | Fix confirmed findings | hooks/use_player_controller.rs, hooks/android_exo.rs, hooks/use_player_task.rs, config/plays.rs | `cargo check --workspace --all-targets`, `cargo test -p reader -p config -p components -p hooks` green | done (commit "fix: review findings …") | me |
| V3 | Release 0.7.126: bump version (Cargo.toml workspace.package + Cargo.lock), commit `chore: release 0.7.126` | Cargo.toml, Cargo.lock | `cargo check` green, version = 0.7.126 | done | me |
| V4 | Push the branch + PR against master → CI `build.yml` + `mobile.yml` (incl. Android build) as the test | – | all PR checks green | done: PR #4, 6/6 checks green incl. Android APK | me |
| V5 | Merge PR, tag v0.7.126 + push → release.yml builds the assets (draft → publish); then set the release notes via `gh release edit` | – | Release v0.7.126 "Latest" with assets (Windows zip, Linux tar.gz, AppImage, APK, install-linux.sh) | done: https://github.com/Moewe49/kopuz-fork/releases/tag/v0.7.126 | me |

## Known open points (not part of Lauf 3)
- Android: race when removing an UPCOMING track from the queue (ExoPlayer may still play the pre-loaded old item until the window has been resolved again).
- Android stops after ~6 songs: needs logcat first (`adb logcat | grep "\[exo\]"`).

## Next steps for Qwen
(only filled in on abort)
