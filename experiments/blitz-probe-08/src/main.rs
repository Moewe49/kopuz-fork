//! Dioxus 0.8 alpha / Blitz 0.3: `--features gpu` (Vello on wgpu) or `--features cpu` (Vello CPU + softbuffer).
#[path = "../../blitz-probe/src/app.rs"]
mod app;

fn main() {
    dioxus_native::launch(app::App);
}
