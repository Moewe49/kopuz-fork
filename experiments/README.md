# Renderer RAM probes

The same small RSX UI (sidebar, 300-row track list, player bar) built against
different Dioxus renderers, to compare memory and CPU on this machine.

| Variant | Build |
|---|---|
| WebView2 (Dioxus 0.7 desktop, what kopuz ships) | `cd blitz-probe; $env:CARGO_TARGET_DIR="target-desktop"; cargo build --release --features desktop` |
| Blitz 0.2 / Dioxus 0.7 native (Vello GPU) | `cd blitz-probe; $env:CARGO_TARGET_DIR="target-native"; cargo build --release --features native` |
| Blitz 0.3 beta / Dioxus 0.8 alpha, Vello GPU | `cd blitz-probe-08; $env:CARGO_TARGET_DIR="target-gpu"; cargo build --release --features gpu` |
| Blitz 0.3 beta / Dioxus 0.8 alpha, Vello CPU | `cd blitz-probe-08; $env:CARGO_TARGET_DIR="target-cpu"; cargo build --release --features cpu` |

Copy the binaries to `blitz-probe/probe-webview.exe`, `blitz-probe-08/probe08-gpu.exe` and
`blitz-probe-08/probe08-cpu.exe`, then run `measure-probes.ps1` (idle + `PROBE_ANIM=1`,
a continuously animated progress bar). `WGPU_BACKEND=dx12` selects the wgpu backend.

Results 2026-12-12 (Windows 11, RTX 3070 Ti + AMD iGPU), private bytes of the whole process tree:

| Variant | Idle RAM | Idle CPU | CPU with 60 fps animation |
|---|---|---|---|
| WebView2 | 177 MB (8 processes) | 0.3 % | 40 % of one core |
| Blitz 0.2 Vello GPU (default / dx12 / vulkan) | 517 / 411 / 489 MB | – | – |
| Blitz 0.3 Vello GPU, dx12 | 160 MB | 0 % | 49 % |
| Blitz 0.3 Vello GPU, default backend | 301 MB | 0 % | – |
| **Blitz 0.3 Vello CPU** | **22 MB** | 0 % | 87 % |
