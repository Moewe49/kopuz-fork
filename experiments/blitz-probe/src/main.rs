//! Same UI, two renderers: `--features desktop` (WebView2) vs `--features native` (Blitz).
mod app;

fn main() {
    dioxus::launch(app::App);
}
