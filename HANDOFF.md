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
| H1 | New Releases + Recently Added rows (goals 1+2) | crates/pages/src/server/home.rs (+ helper module), server/ytmusic as needed | `cargo check --workspace --all-targets`, `cargo test -p pages -p server` green | in progress (workflow) | Sonnet/Opus agent |
| H2 | Connectivity check without false offline (goal 3) | crates/kopuz/src/main.rs (monitor ~L2711) | `cargo check`, unit test for the decision logic | in progress (workflow) | agent |
| H3 | Stray line (goal 4) | layout CSS / main.rs root markup | `cargo check`; root cause explained | in progress (workflow) | agent |
| H4 | Review + merge + release | – | CI green | open | me |

## Next steps for Qwen
(only filled in on abort)
