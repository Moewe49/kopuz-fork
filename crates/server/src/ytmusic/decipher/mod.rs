//! Native YouTube signature / `n` deciphering.
//!
//! YouTube's web clients (WEB_REMIX, the only client that exposes Premium
//! 256–270 kbps audio to a logged-in account) return stream formats wrapped
//! in a `signatureCipher`: the playable `url` is missing its `sig` query
//! param, and the `n` throttle param has to be transformed. Both transforms
//! are arbitrary obfuscated JS living inside YouTube's player `base.js`
//! (~2.5 MB, rotated every few hours). The robust way to apply them is to
//! *run YouTube's own JS* rather than re-implement it (which breaks on every
//! rotation). This module does exactly that, turning a `signatureCipher`
//! format into a playable URL — the thing that lets us serve Premium streams
//! without shelling out to yt-dlp. See issue #349.
//!
//! ## Engine seam
//!
//! Actual JS execution is abstracted behind [`JsEngine`]. The end goal is to
//! run it inside Dioxus' own resident WebView JavaScriptCore — zero extra
//! dependencies, since the engine is already loaded to render the UI. That
//! binding lives in the UI layer (it needs `dioxus::document::eval`) and is
//! injected here via [`set_engine`]. Until one is registered we fall back to
//! a system JS runtime ([`SubprocessEngine`]: deno / node / bun / qjs), so
//! the path works headlessly, in tests, and on first run before the WebView
//! engine is wired. If no runtime is available either, deciphering fails and
//! the caller falls through to its existing chain — strictly additive.
//!
//! ## Solver scripts
//!
//! `solver/lib.min.js` + `solver/core.min.js` are vendored verbatim from
//! yt-dlp's `yt_dlp_ejs` package (Unlicense / public domain). They bundle a
//! JS parser (meriyah + astring, ISC / MIT) and the `jsc()` challenge
//! orchestrator. We do not modify them — refresh from upstream when
//! YouTube's player format changes. See `solver/NOTICE` for attribution.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

const LIB: &str = include_str!("solver/lib.min.js");
const CORE: &str = include_str!("solver/core.min.js");
const WEB_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A backend that can execute a self-contained JS program and return what it
/// printed to stdout. The program (built by [`solve`]) loads the vendored
/// solver, runs `jsc(...)`, and prints exactly one line: the JSON-encoded
/// `responses` array.
pub trait JsEngine: Send + Sync {
    fn run<'a>(&'a self, program: String) -> BoxFuture<'a, Result<String, String>>;

    /// Run the solver over `requests` against `base_js` and return the parsed
    /// `responses` array. The default builds a self-contained program (solver +
    /// the whole multi-MB `base.js`) and hands it to [`JsEngine::run`] — right
    /// for a one-shot subprocess. A resident engine overrides this to keep the
    /// parsed player around instead of re-parsing it for every track.
    fn solve<'a>(
        &'a self,
        base_js: &'a str,
        requests: &'a [Value],
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let program = build_program(base_js, requests)?;
            let stdout = self.run(program).await?;
            parse_solver_output(&stdout)
        })
    }

    /// Whether a solve can be answered right now. A subprocess engine always
    /// can; the WebView engine cannot while the app is in the background.
    fn ready(&self) -> bool {
        true
    }
}

static ENGINE: OnceLock<Box<dyn JsEngine>> = OnceLock::new();

/// Reports whether the app UI (and with it the WebView solver loop) is awake.
/// Installed by the platform layer; without one the UI counts as awake.
static UI_AWAKE_PROBE: OnceLock<fn() -> bool> = OnceLock::new();

/// Install the UI-awake probe (Android: activity started vs. stopped). Lets the
/// WebView engine fail at once in the background instead of timing out.
pub fn set_ui_awake_probe(probe: fn() -> bool) {
    let _ = UI_AWAKE_PROBE.set(probe);
}

fn ui_awake() -> bool {
    UI_AWAKE_PROBE.get().is_none_or(|probe| probe())
}

/// Whether the registered engine can decipher right now. Callers on a hot
/// path (stream resolve) skip the whole decipher attempt — watch-page fetch,
/// WEB_REMIX request, solve — when this is false.
pub fn solver_ready() -> bool {
    engine().ready()
}

/// Register the JS engine to use for deciphering. Intended for the UI layer
/// to install a WebView-backed engine at startup. No-op (returns `Err`) if an
/// engine was already resolved — register before the first track resolves.
pub fn set_engine(engine: Box<dyn JsEngine>) -> Result<(), Box<dyn JsEngine>> {
    ENGINE.set(engine)
}

fn engine() -> &'static dyn JsEngine {
    ENGINE.get_or_init(|| Box::new(SubprocessEngine)).as_ref()
}

/// Build the playable URL for one `adaptiveFormats[]` entry. Handles both
/// `signatureCipher` formats (solve `sig` + `n`) and plain `url` formats that
/// still carry an `n` throttle param (solve `n` only). Returns the format's
/// `url` untouched when there's nothing to solve.
pub async fn deciphered_url(base_js: &str, format: &Value) -> Result<String, String> {
    let (mut url, sig, sp) = extract_cipher(format)?;
    let n = query_param(&url, "n");

    let mut requests = Vec::new();
    if let Some(n) = &n {
        requests.push(json!({ "type": "n", "challenges": [n] }));
    }
    if let Some(s) = &sig {
        requests.push(json!({ "type": "sig", "challenges": [s] }));
    }
    if requests.is_empty() {
        return Ok(url); // plain url, no n — nothing to do
    }

    let responses = solve(base_js, &requests).await?;

    if let (Some(old), Some(new)) = (&n, n.as_ref().and_then(|n| lookup(&responses, n))) {
        url = replace_query_value(&url, "n", old, &new);
    }
    if let Some(s) = &sig {
        let solved = lookup(&responses, s).ok_or("signature solve produced no result")?;
        url.push_str(&format!("&{sp}={}", pct_encode(&solved)));
    }
    Ok(url)
}

/// Run the solver over `requests` against `base_js`, returning the parsed
/// `responses` array.
async fn solve(base_js: &str, requests: &[Value]) -> Result<Value, String> {
    engine().solve(base_js, requests).await
}

/// `core.min.js` with its `globalThis.location` write guarded (see below).
fn guarded_core() -> String {
    // yt_dlp_ejs sets `globalThis.location = new URL(".../watch?v=yt-dlp-wins")`
    // as environment setup — some player-JS nsig functions read
    // `location.hostname` (e.g. the TV client's), and without it the solver
    // throws "Cannot read properties of undefined (reading 'hostname')". But in
    // a real WebView globalThis === window, so writing location NAVIGATES the
    // page out. Guard the write so it only fires when there's no location yet:
    // the subprocess (deno/node, location undefined) gets the stub URL, while
    // the WebView (and a Web Worker, which has its own read-only location)
    // keeps its real `location` untouched — fixing the deciphers for all engines.
    CORE.replace(
        "globalThis.location =",
        "if(!globalThis.location)globalThis.location =",
    )
}

/// JS that loads the solver after `lib` is defined and leaves a callable
/// `jsc(data)` behind. ejs >= 0.9 pulls meriyah/astring in through `require`
/// and exports the solver as `jsc.default`; the wrapper hands it a `require`
/// scoped to this function (a global one could confuse other scripts on the
/// page) and unwraps the export. Older bundles, where `jsc` is already the
/// function, pass through unchanged.
///
/// ejs 0.9's `lib` nests its exports one level down (`lib.lib.meriyah`). In a
/// classic script (WebView, Web Worker) the `Object.assign` below happens to
/// overwrite the global `lib` with that inner object, which is the only reason
/// `lib[n]` worked there. deno and node run the program as a module, where the
/// top-level `var lib` is module-scoped and the assign never touches it: the
/// shim returned `undefined` and every subprocess decipher failed with
/// "Cannot read properties of undefined (reading 'parse')". Unwrap explicitly.
fn solver_js() -> String {
    format!(
        "{LIB}\nObject.assign(globalThis, lib);\n\
         var jsc=(function(require){{\n{}\nreturn jsc;}})(function(n){{var l=(lib&&lib.lib)||lib;return l[n];}});\n\
         if(jsc&&typeof jsc.default===\"function\")jsc=jsc.default;\n",
        guarded_core()
    )
}

/// One self-contained program for a one-shot JS runtime: loads the solver,
/// runs `jsc(...)` over the whole player and prints the `responses` array.
fn build_program(base_js: &str, requests: &[Value]) -> Result<String, String> {
    let data = json!({ "type": "player", "player": base_js, "requests": requests });
    let data_json = serde_json::to_string(&data).map_err(|e| format!("encode solver data: {e}"))?;
    let solver = solver_js();
    // `print` (JSC/qjs) or `console.log` (node/deno/bun) — whichever exists.
    Ok(format!(
        "{solver}\n\
         (function(){{var __p=(typeof print==='function')?print:function(s){{console.log(s);}};\
         var o=jsc({data_json});__p(JSON.stringify(o.responses));}})();"
    ))
}

/// Parse what a solver program printed: the last line that is a JSON array.
fn parse_solver_output(stdout: &str) -> Result<Value, String> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('['))
        .unwrap_or_else(|| stdout.trim());
    serde_json::from_str(line).map_err(|e| {
        let head: String = stdout.chars().take(160).collect();
        format!("solver output parse ({e}); got: {head}")
    })
}

/// Pull a solved value out of the `responses` array by its input key. Each
/// response is `{type:"result", data:{ "<input>": "<output>" }}`.
fn lookup(responses: &Value, key: &str) -> Option<String> {
    responses.as_array()?.iter().find_map(|r| {
        r.pointer("/data")?
            .as_object()?
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    })
}

/// Split a format into `(url, signature, sig_param_name)`. `signature` is
/// `Some` only for `signatureCipher` formats.
fn extract_cipher(format: &Value) -> Result<(String, Option<String>, String), String> {
    if let Some(sc) = format.get("signatureCipher").and_then(|v| v.as_str()) {
        let (mut s, mut url, mut sp) = (String::new(), String::new(), String::from("sig"));
        for kv in sc.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                let v = pct_decode(v);
                match k {
                    "s" => s = v,
                    "url" => url = v,
                    "sp" => sp = v,
                    _ => {}
                }
            }
        }
        if url.is_empty() {
            return Err("signatureCipher missing url".into());
        }
        Ok((url, Some(s), sp))
    } else if let Some(u) = format.get("url").and_then(|v| v.as_str()) {
        Ok((u.to_string(), None, "sig".into()))
    } else {
        Err("format has neither signatureCipher nor url".into())
    }
}

fn query_param(url: &str, key: &str) -> Option<String> {
    url.split(['?', '&']).find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| pct_decode(v))
    })
}

/// Replace the first `key=old` occurrence with `key=new` (values raw/undecoded
/// in the URL). `n` and the solved `n` are URL-safe base64, so no re-encoding.
fn replace_query_value(url: &str, key: &str, old: &str, new: &str) -> String {
    url.replacen(&format!("{key}={old}"), &format!("{key}={new}"), 1)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            // Decode the two hex digits from the BYTES: slicing `s` here could
            // land inside a multi-byte char ("%aé") and panic on remote input.
            b'%' if i + 2 < b.len() => match (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push((hi << 4) | lo);
                    i += 3;
                }
                _ => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---- base.js (player JS) fetch + signatureTimestamp cache --------------

/// Cached `(base_js, signature_timestamp)` with a refresh TTL. `base.js` rotates
/// every few hours and its `signatureTimestamp` must match, so we re-fetch the
/// pair periodically instead of pinning it for the whole process — otherwise a
/// rotation would break decipher until restart.
static PLAYER_JS: Mutex<Option<(Instant, Arc<(String, u64)>)>> = Mutex::new(None);
const PLAYER_JS_TTL: Duration = Duration::from_secs(60 * 60);
/// How long a *failed* fetch is remembered. Without this every resolve retried
/// the whole (multi-MB) fetch — on Android, where the decipher path fails for
/// other reasons, that burned a watch-page download per track.
const PLAYER_JS_FAIL_TTL: Duration = Duration::from_secs(60);
static PLAYER_JS_FAIL: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// YouTube's EU cookie interstitial replaces the watch page with a consent
/// wall (and then there is no `jsUrl` in it). Same value yt-dlp sets.
const CONSENT_COOKIE: &str = "SOCS=CAI; CONSENT=YES+cb";

/// Fetch YouTube's player `base.js` and its embedded `signatureTimestamp`,
/// cached for [`PLAYER_JS_TTL`]. Seeded from any `video_id`'s watch page.
pub async fn player_js(video_id: &str) -> Result<Arc<(String, u64)>, String> {
    if let Ok(g) = PLAYER_JS.lock()
        && let Some((at, data)) = g.as_ref()
        && at.elapsed() < PLAYER_JS_TTL
    {
        return Ok(data.clone());
    }
    if let Ok(g) = PLAYER_JS_FAIL.lock()
        && let Some((at, err)) = g.as_ref()
        && at.elapsed() < PLAYER_JS_FAIL_TTL
    {
        return Err(err.clone());
    }
    match fetch_player_js(video_id).await {
        Ok(data) => {
            let data = Arc::new(data);
            if let Ok(mut g) = PLAYER_JS.lock() {
                *g = Some((Instant::now(), data.clone()));
            }
            if let Ok(mut g) = PLAYER_JS_FAIL.lock() {
                *g = None;
            }
            Ok(data)
        }
        Err(e) => {
            if let Ok(mut g) = PLAYER_JS_FAIL.lock() {
                *g = Some((Instant::now(), e.clone()));
            }
            Err(e)
        }
    }
}

/// Locate the current player `base.js`. Two sources, cheapest first:
///
/// 1. `/iframe_api` — a ~1 KB script that names the live player build
///    (`/s/player/<hash>/…`). No cookies, no consent wall, no geo variance.
/// 2. The watch page — ~1.5 MB and, behind YouTube's EU cookie interstitial,
///    served *without* a `jsUrl` at all (the historical "no jsUrl in watch
///    page" failure that killed the whole decipher path on mobile networks).
///    Sent with a consent cookie so the interstitial is skipped.
async fn player_js_url(video_id: &str) -> Result<String, String> {
    let http = super::innertube::http_client();
    if let Ok(resp) = http
        .get("https://www.youtube.com/iframe_api")
        .header("User-Agent", WEB_UA)
        .send()
        .await
        && let Ok(body) = resp.text().await
        && let Some(url) = player_url_from_iframe_api(&body)
    {
        return Ok(url);
    }

    let watch = http
        .get(format!(
            "https://www.youtube.com/watch?v={video_id}&bpctr=9999999999"
        ))
        .header("User-Agent", WEB_UA)
        .header("Cookie", CONSENT_COOKIE)
        .send()
        .await
        .map_err(|e| format!("watch page fetch: {e}"))?
        .text()
        .await
        .map_err(|e| format!("watch page body: {e}"))?;
    let raw = str_between(&watch, "\"jsUrl\":\"", "\"")
        .ok_or("no jsUrl in watch page")?
        .replace("\\/", "/");
    Ok(if raw.starts_with("http") {
        raw
    } else {
        format!("https://www.youtube.com{raw}")
    })
}

/// Pull the live player build out of `/iframe_api`, which is a one-line
/// `var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/<hash>\/…'`, and
/// point it at that build's `base.js`.
fn player_url_from_iframe_api(body: &str) -> Option<String> {
    let unescaped = body.replace("\\/", "/");
    let hash = str_between(&unescaped, "/s/player/", "/")?;
    let ok = !hash.is_empty()
        && hash.len() <= 32
        && hash
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| format!("https://www.youtube.com/s/player/{hash}/player_ias.vflset/en_US/base.js"))
}

async fn fetch_player_js(video_id: &str) -> Result<(String, u64), String> {
    let http = super::innertube::http_client();
    let js_url = player_js_url(video_id).await?;
    let base_js = http
        .get(&js_url)
        .header("User-Agent", WEB_UA)
        .send()
        .await
        .map_err(|e| format!("base.js fetch: {e}"))?
        .text()
        .await
        .map_err(|e| format!("base.js body: {e}"))?;
    let sts = base_js
        .split("signatureTimestamp:")
        .nth(1)
        .and_then(|s| {
            s.split(|c: char| !c.is_ascii_digit())
                .find(|x| !x.is_empty())
        })
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or("no signatureTimestamp in base.js")?;
    Ok((base_js, sts))
}

fn str_between<'a>(haystack: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = haystack.find(start)? + start.len();
    let rest = &haystack[i..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

// ---- default engine: shell out to a system JS runtime ------------------

#[derive(Clone, Copy)]
struct Runtime {
    bin: &'static str,
    args: &'static [&'static str],
}

fn detect_runtime() -> Option<Runtime> {
    static RT: OnceLock<Option<Runtime>> = OnceLock::new();
    *RT.get_or_init(|| {
        const CANDIDATES: &[Runtime] = &[
            Runtime {
                bin: "deno",
                args: &["run", "--quiet", "--no-prompt"],
            },
            Runtime {
                bin: "node",
                args: &[],
            },
            Runtime {
                bin: "bun",
                args: &["run"],
            },
            Runtime {
                bin: "qjs",
                args: &[],
            },
        ];
        CANDIDATES.iter().copied().find(|c| {
            std::process::Command::new(c.bin)
                .arg("--version")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        })
    })
}

/// Runs the solver in a one-shot system JS runtime subprocess. The fallback
/// when no WebView engine is registered. Carries the same correctness as the
/// WebView path (it's the same V8/JSC-class engine running the same script);
/// it just pays a process spawn instead of reusing the resident isolate.
pub struct SubprocessEngine;

impl JsEngine for SubprocessEngine {
    fn run<'a>(&'a self, program: String) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let rt = detect_runtime().ok_or(
                "no JS runtime (deno/node/bun/qjs) found for native decipher; \
                 install one or register a WebView engine",
            )?;
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "kopuz-yt-solve-{}-{}.js",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            // O_EXCL: never write through a pre-existing (possibly symlinked) path.
            {
                use tokio::io::AsyncWriteExt;
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .await
                    .map_err(|e| format!("create solver temp: {e}"))?;
                f.write_all(program.as_bytes())
                    .await
                    .map_err(|e| format!("write solver temp: {e}"))?;
            }
            // SECURITY: the program embeds YouTube-supplied player JS, so treat
            // it as untrusted code. Restrictions applied here:
            //  - deno: sandboxed by default (no net/env/fs/run permissions are
            //    granted; `--no-prompt` makes any attempt fail instead of ask).
            //  - node/bun/qjs: no portable permission flags exist across the
            //    versions we may find on PATH (node's `--permission` is
            //    version-dependent), so we don't pass any rather than risk
            //    breaking the solver. Instead the child gets a scrubbed
            //    environment (no tokens, proxy credentials, or cookies from the
            //    parent) and no stdin. This does NOT block network or file
            //    access by node/bun; the WebView engine is the preferred path.
            let mut cmd = tokio::process::Command::new(rt.bin);
            cmd.args(rt.args)
                .arg(&path)
                .env_clear()
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            // Only what a JS runtime needs to start (locate itself, temp/cache
            // dirs); everything else is withheld.
            for key in [
                "PATH",
                "SystemRoot",
                "windir",
                "TEMP",
                "TMP",
                "TMPDIR",
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "XDG_CACHE_HOME",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "DENO_DIR",
                "BUN_INSTALL",
                "LANG",
                "LC_ALL",
            ] {
                if let Some(v) = std::env::var_os(key) {
                    cmd.env(key, v);
                }
            }
            let child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(format!("spawn {}: {e}", rt.bin));
                }
            };
            // Bound it — a hung runtime must not stall deciphering. On timeout the
            // dropped future kills the child (kill_on_drop).
            let out =
                tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
                    .await;
            let _ = tokio::fs::remove_file(&path).await;
            let out = match out {
                Ok(Ok(o)) => o,
                Ok(Err(e)) => return Err(format!("{}: {e}", rt.bin)),
                Err(_) => return Err(format!("{} solver timed out (30s)", rt.bin)),
            };
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                let head: String = err.chars().take(200).collect();
                return Err(format!("{} exit {}: {head}", rt.bin, out.status));
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        })
    }
}

// ---- WebView engine bridge ---------------------------------------------

/// A unit of work for the UI-layer solver loop: a JS `program` to run in the
/// resident WebView, plus a one-shot `reply` for whatever it prints.
pub struct SolveRequest {
    pub program: String,
    pub reply: oneshot::Sender<Result<String, String>>,
}

/// [`JsEngine`] that forwards each program to a solver loop running in the UI
/// layer, which executes it via `dioxus::document::eval` inside the WebView's
/// own JavaScriptCore — the zero-external-dependency path (issue #349). Built
/// by [`webview_channel`]; the UI registers it via [`set_engine`] and drains
/// the returned receiver.
///
/// ## Why it is resident, and why it runs in a Web Worker
///
/// The WebView's JavaScript runs on the same thread that renders the UI and
/// dispatches taps (on Android it is the app's main thread). The old bridge
/// sent the *whole* program for every track — solver plus the ~2.5 MB player
/// `base.js` — so each resolve made the UI thread parse multiple megabytes and
/// walk the player AST (meriyah + astring) before it could draw again. A
/// look-ahead window fill resolves up to 20 tracks: that was the app freezing
/// or reacting sluggishly for seconds at a time.
///
/// Now the solver is loaded once into a dedicated Web Worker (its own JS
/// thread, so even the one-time player parse never blocks the UI), the player
/// is sent once per build, and the extracted `sig`/`n` functions are cached
/// there. A per-track solve is then a tiny message and a couple of function
/// calls. If the WebView refuses workers, the same code runs on the page
/// itself — still parsing the player only once per build.
pub struct ChannelEngine {
    tx: mpsc::UnboundedSender<SolveRequest>,
    /// Whether the page has the solver bootstrap (lost on a WebView reload;
    /// the page then answers `need: "boot"` and we resend it).
    booted: AtomicBool,
    /// Key of the player build the resident solver holds, if any.
    loaded_key: Mutex<Option<String>>,
    /// When a solve last timed out with no answer since (see [`ASLEEP_RETRY`]).
    asleep_since: Mutex<Option<Instant>>,
}

/// How long a solve may wait for the UI loop before it is given up on.
const SOLVE_TIMEOUT: Duration = Duration::from_secs(25);
/// After a timeout the UI loop is presumed asleep (app backgrounded, screen
/// off): solves fail at once instead of each stalling the caller, and only one
/// short probe per [`ASLEEP_RETRY`] checks whether it is back.
const ASLEEP_RETRY: Duration = Duration::from_secs(60);
const ASLEEP_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

impl JsEngine for ChannelEngine {
    /// Not ready while the UI sleeps, nor inside the back-off window after a
    /// solve went unanswered (see [`ASLEEP_RETRY`]).
    fn ready(&self) -> bool {
        let backing_off = self
            .asleep_since
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|at| at.elapsed() < ASLEEP_RETRY);
        ui_awake() && !backing_off
    }

    fn run<'a>(&'a self, program: String) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            // The solver loop is a task on the Dioxus executor, which Android
            // suspends while the activity is stopped. The old unbounded wait
            // then hung the caller — the single-threaded exo engine — until the
            // app came back: no refill, no event handling, so ExoPlayer played
            // out what it had and sat on its last item with no Next button.
            if !ui_awake() {
                return Err("webview solver asleep (app in background)".to_string());
            }
            let timeout = match self.asleep_since.lock().ok().and_then(|g| *g) {
                Some(at) if at.elapsed() < ASLEEP_RETRY => {
                    return Err("webview solver asleep (app in background)".to_string());
                }
                Some(_) => ASLEEP_PROBE_TIMEOUT,
                None => SOLVE_TIMEOUT,
            };
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(SolveRequest { program, reply })
                .map_err(|_| "webview solver loop is gone".to_string())?;
            match tokio::time::timeout(timeout, rx).await {
                Ok(r) => {
                    if let Ok(mut g) = self.asleep_since.lock() {
                        *g = None;
                    }
                    r.map_err(|_| "webview solver dropped the reply".to_string())?
                }
                Err(_) => {
                    if let Ok(mut g) = self.asleep_since.lock() {
                        *g = Some(Instant::now());
                    }
                    Err(format!(
                        "webview solver did not answer in {}s (app in background?)",
                        timeout.as_secs()
                    ))
                }
            }
        })
    }

    fn solve<'a>(
        &'a self,
        base_js: &'a str,
        requests: &'a [Value],
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let key = player_key(base_js);
            // Normally one round trip. A reloaded page asks for the bootstrap,
            // a restarted worker for the player — each costs one more.
            for _ in 0..3 {
                let boot = !self.booted.load(Ordering::Acquire);
                let send_player = self
                    .loaded_key
                    .lock()
                    .map(|k| k.as_deref() != Some(key.as_str()))
                    .unwrap_or(true);
                let script = resident_script(boot, &key, send_player.then_some(base_js), requests)?;
                let out = self.run(script).await?;
                let reply: Value = serde_json::from_str(out.trim()).map_err(|e| {
                    let head: String = out.chars().take(160).collect();
                    format!("webview solver reply ({e}); got: {head}")
                })?;
                match reply.get("need").and_then(Value::as_str) {
                    Some("boot") => {
                        self.booted.store(false, Ordering::Release);
                        if let Ok(mut k) = self.loaded_key.lock() {
                            *k = None;
                        }
                        continue;
                    }
                    Some(_) => {
                        if let Ok(mut k) = self.loaded_key.lock() {
                            *k = None;
                        }
                        continue;
                    }
                    None => {}
                }
                self.booted.store(true, Ordering::Release);
                if let Some(err) = reply.get("err") {
                    // The solver has seen this build (it caches a build it
                    // cannot handle), so don't ship the megabytes again. A
                    // worker restarted since answers `need` and gets it then.
                    if send_player && let Ok(mut k) = self.loaded_key.lock() {
                        *k = Some(key.clone());
                    }
                    return Err(format!("webview solver: {}", err.as_str().unwrap_or("?")));
                }
                if let Ok(mut k) = self.loaded_key.lock() {
                    *k = Some(key.clone());
                }
                return reply
                    .get("responses")
                    .cloned()
                    .ok_or_else(|| "webview solver returned no responses".to_string());
            }
            Err("webview solver kept asking for setup".to_string())
        })
    }
}

/// Identifies one player build. Hashing the whole file costs a millisecond or
/// two and runs on the caller's (resolver) thread, never the UI's.
fn player_key(base_js: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base_js.hash(&mut h);
    format!("{:016x}-{}", h.finish(), base_js.len())
}

/// Runs inside the worker (or the page, as a fallback): keeps the extracted
/// `sig`/`n` functions of the current player build and answers solve messages
/// with the same `responses` shape `jsc()` produces.
const RESIDENT_HANDLER: &str = r#"
var __kzState = { key: null, fns: null, failKey: null, failErr: null };
function __kzHandle(m) {
  try {
    if (__kzState.key !== m.key) {
      // A build the solver cannot handle fails the same way every time:
      // remember it instead of re-parsing megabytes for every track.
      if (__kzState.failKey === m.key) return { err: __kzState.failErr };
      if (m.player == null) return { need: "player" };
      __kzState.key = null; __kzState.fns = null;
      try {
        var o = jsc({ type: "player", player: m.player, requests: [], output_preprocessed: true });
        var r = { n: null, sig: null };
        Function("_result", o.preprocessed_player)(r);
      } catch (e) {
        __kzState.failKey = m.key;
        __kzState.failErr = "player " + m.key + ": " + String((e && e.stack) || e);
        return { err: __kzState.failErr };
      }
      __kzState.key = m.key; __kzState.fns = r;
    }
    var f = __kzState.fns;
    return { responses: m.requests.map(function (q) {
      var fn = f[q.type];
      if (!fn) return { type: "error", error: "Failed to extract " + q.type + " function" };
      try {
        var d = {};
        q.challenges.forEach(function (c) { d[c] = fn(c); });
        return { type: "result", data: d };
      } catch (e) { return { type: "error", error: String((e && e.stack) || e) }; }
    }) };
  } catch (e) { return { err: String((e && e.stack) || e) }; }
}
if (typeof WorkerGlobalScope !== "undefined" && self instanceof WorkerGlobalScope) {
  self.onmessage = function (ev) {
    var res = __kzHandle(ev.data);
    res.id = ev.data.id;
    self.postMessage(res);
  };
}
"#;

/// A worker's own `location` is its blob: URL (no hostname). Give it the same
/// stub URL the subprocess engines get, which is what the solver is written
/// against. An own property shadows the read-only WorkerGlobalScope getter.
const WORKER_PRELUDE: &str = r#"
if (typeof WorkerGlobalScope !== "undefined" && self instanceof WorkerGlobalScope) {
  try {
    Object.defineProperty(self, "location", {
      value: new URL("https://www.youtube.com/watch?v=yt-dlp-wins"),
      writable: true, configurable: true
    });
  } catch (e) {}
}
"#;

/// Installs `window.__kzSolver(msg, cb)` on the page: a Web Worker running the
/// solver, with an on-page fallback. `__SRC__` is replaced by the worker source
/// as a JSON string literal.
const RESIDENT_BOOT: &str = r#"
(function (src) {
  if (window.__kzSolver) return;
  var pending = {}, seq = 0, worker = null, broken = false, inline = null;
  function useInline() {
    if (!inline) { (0, eval)(src); inline = window.__kzHandle; }
    return inline;
  }
  function settle(id, res) {
    var p = pending[id];
    if (!p) return;
    delete pending[id];
    clearTimeout(p.timer);
    p.cb(res);
  }
  function spawn() {
    try {
      var w = new Worker(URL.createObjectURL(new Blob([src], { type: "text/javascript" })));
      var answered = false;
      w.onmessage = function (ev) { answered = true; settle(ev.data.id, ev.data); };
      w.onerror = function (e) {
        if (e && e.preventDefault) e.preventDefault();
        if (worker === w) worker = null;
        // Never answered at all: workers don't work here, stay on the page.
        if (!answered) broken = true;
        for (var id in pending) settle(id, { need: "player" });
      };
      return w;
    } catch (e) { broken = true; return null; }
  }
  window.__kzSolver = function (msg, cb) {
    if (!worker && !broken) worker = spawn();
    if (!worker) { cb(useInline()(msg)); return; }
    var id = ++seq;
    msg.id = id;
    var w = worker;
    pending[id] = {
      cb: cb,
      timer: setTimeout(function () {
        // A solver that never returns: drop the worker, a fresh one is
        // spawned for the next request.
        if (worker === w) { worker = null; w.terminate(); }
        settle(id, { err: "worker solve timed out" });
      }, 15000)
    };
    w.postMessage(msg);
  };
})(__SRC__);
"#;

fn resident_boot() -> &'static str {
    static BOOT: OnceLock<String> = OnceLock::new();
    BOOT.get_or_init(|| {
        let src = format!("{WORKER_PRELUDE}\n{}\n{RESIDENT_HANDLER}", solver_js());
        let src_json = serde_json::to_string(&src).unwrap_or_else(|_| "\"\"".into());
        RESIDENT_BOOT.replace("__SRC__", &src_json)
    })
}

/// The script one solve evaluates on the page. It answers through
/// `dioxus.send` with a JSON object: `{responses}`, `{need}` or `{err}`.
fn resident_script(
    boot: bool,
    key: &str,
    player: Option<&str>,
    requests: &[Value],
) -> Result<String, String> {
    let msg = json!({ "key": key, "player": player, "requests": requests });
    let msg_json = serde_json::to_string(&msg).map_err(|e| format!("encode solver msg: {e}"))?;
    let setup = if boot {
        resident_boot()
    } else {
        "dioxus.send('{\"need\":\"boot\"}');return;"
    };
    Ok(format!(
        "(function(){{if(!window.__kzSolver){{{setup}}}\
         window.__kzSolver({msg_json},function(r){{dioxus.send(JSON.stringify(r));}});}})();"
    ))
}

/// Create a WebView-backed engine plus the receiver its solver loop drains.
/// The UI calls this once at startup, `set_engine`s the returned engine, and
/// spawns a Dioxus task that runs each `SolveRequest.program` via
/// `document::eval` and answers on `reply`.
pub fn webview_channel() -> (Box<dyn JsEngine>, mpsc::UnboundedReceiver<SolveRequest>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Box::new(ChannelEngine {
            tx,
            booted: AtomicBool::new(false),
            loaded_key: Mutex::new(None),
            asleep_since: Mutex::new(None),
        }),
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iframe_api_yields_the_base_js_url() {
        // Verbatim shape of the real /iframe_api response (escaped slashes).
        let body = r#"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/bed7a914\/www-widgetapi.vflset\/www-widgetapi.js';try{}catch(e){}"#;
        assert_eq!(
            player_url_from_iframe_api(body).as_deref(),
            Some("https://www.youtube.com/s/player/bed7a914/player_ias.vflset/en_US/base.js"),
        );
    }

    #[test]
    fn iframe_api_rejects_a_body_without_a_player_build() {
        assert!(player_url_from_iframe_api("").is_none());
        assert!(player_url_from_iframe_api("<html>consent wall</html>").is_none());
        // A path segment that isn't a plausible build hash must not be trusted
        // into a URL we then fetch.
        assert!(player_url_from_iframe_api(r#"/s/player/..%2f..%2fetc/"#).is_none());
    }

    #[test]
    fn pct_roundtrip() {
        assert_eq!(pct_decode("a%3Db%2Fc"), "a=b/c");
        assert_eq!(pct_decode("hello%20world"), "hello world");
        // Malformed escapes next to multi-byte chars must not panic.
        assert_eq!(pct_decode("%a\u{e9}x"), "%a\u{e9}x");
        assert_eq!(pct_decode("%zz%4"), "%zz%4");
        assert_eq!(pct_encode("a=b/c+d"), "a%3Db%2Fc%2Bd");
        // url-safe chars pass through untouched
        assert_eq!(pct_encode("Ab9-_.~"), "Ab9-_.~");
    }

    #[test]
    fn extract_signature_cipher() {
        let f = json!({
            "signatureCipher": "s=SCRAMBLED&sp=sig&url=https%3A%2F%2Fr1.googlevideo.com%2Fvideoplayback%3Fn%3DTOKEN"
        });
        let (url, sig, sp) = extract_cipher(&f).unwrap();
        assert_eq!(sig.as_deref(), Some("SCRAMBLED"));
        assert_eq!(sp, "sig");
        assert_eq!(url, "https://r1.googlevideo.com/videoplayback?n=TOKEN");
        assert_eq!(query_param(&url, "n").as_deref(), Some("TOKEN"));
    }

    #[test]
    fn extract_plain_url() {
        let f = json!({ "url": "https://r1.googlevideo.com/videoplayback?n=TOKEN" });
        let (url, sig, _) = extract_cipher(&f).unwrap();
        assert!(sig.is_none());
        assert_eq!(query_param(&url, "n").as_deref(), Some("TOKEN"));
    }

    #[test]
    fn replace_n_and_lookup() {
        let url = "https://r1.googlevideo.com/videoplayback?n=OLD&mime=audio";
        assert_eq!(
            replace_query_value(url, "n", "OLD", "NEW"),
            "https://r1.googlevideo.com/videoplayback?n=NEW&mime=audio"
        );
        let responses = json!([
            { "type": "result", "data": { "OLD": "NEW" } },
            { "type": "result", "data": { "SCRAMBLED": "UNSCRAMBLED" } }
        ]);
        assert_eq!(lookup(&responses, "OLD").as_deref(), Some("NEW"));
        assert_eq!(
            lookup(&responses, "SCRAMBLED").as_deref(),
            Some("UNSCRAMBLED")
        );
        assert_eq!(lookup(&responses, "MISSING"), None);
    }

    #[test]
    fn str_between_basic() {
        assert_eq!(
            str_between(r#"x"jsUrl":"/s/player/abc/base.js"y"#, "\"jsUrl\":\"", "\""),
            Some("/s/player/abc/base.js")
        );
    }

    /// End-to-end against live YouTube via the SubprocessEngine: fetch base.js,
    /// do an anonymous WEB_REMIX /player (signatureCipher formats), decipher
    /// the best one, and confirm the URL streams (HTTP 206). Anonymous tops
    /// out at ~128 kbps (itag 251); the Premium path is identical but cookied.
    #[tokio::test]
    #[ignore = "hits live YouTube + needs a system JS runtime; run manually"]
    async fn live_anon_decipher_streams() {
        use super::super::{clients::WEB_REMIX, innertube};
        let vid = "dQw4w9WgXcQ";
        let player = player_js(vid).await.expect("base.js");
        let extras = innertube::PlayerExtras {
            signature_timestamp: Some(player.1),
            ..Default::default()
        };
        let json = innertube::player(WEB_REMIX, vid, None, extras)
            .await
            .expect("player");
        let fmt = json
            .pointer("/streamingData/adaptiveFormats")
            .and_then(|v| v.as_array())
            .expect("formats")
            .iter()
            .filter(|f| f["mimeType"].as_str().unwrap_or("").starts_with("audio/"))
            .max_by_key(|f| f["bitrate"].as_u64().unwrap_or(0))
            .expect("audio format");
        assert!(
            fmt.get("signatureCipher").is_some(),
            "WEB_REMIX should return signed formats"
        );
        let url = deciphered_url(&player.0, fmt).await.expect("decipher");
        let resp = reqwest::Client::new()
            .get(&url)
            .header("Range", "bytes=0-1023")
            .send()
            .await
            .expect("range GET");
        assert_eq!(resp.status().as_u16(), 206, "deciphered URL must stream");
    }
}
