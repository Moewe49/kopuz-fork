#!/usr/bin/env python3
"""Add `onRenderProcessGone` to wry's generated RustWebViewClient.kt.

Why: every WebView in the app process shares ONE renderer. When Android kills it
(lmkd, WebView update, crash) Chromium kills the whole APP unless every
WebViewClient's `onRenderProcessGone` returns true — and that takes the Media3
playback foreground service down with it. wry's generated client doesn't override
the callback, and its Kotlin is generated into the dx project at build time, so we
inject the override after `dx build` (same idea as patch_gradle_deps() in crates/kopuz/build.rs / patch_signing.py).

The injected override returns true (process stays alive) and hands over to
com.temidaradev.kopuz.RendererRecovery (android-src/java/.../RendererRecovery.kt),
which decides between "keep playing" and "restart the app".

Usage: patch_webview_client.py <dir-or-file>
  <dir-or-file>: the generated RustWebViewClient.kt, or a directory searched
  recursively for it. Idempotent; exits non-zero (loudly) if the file or the
  anchor is missing, e.g. after a wry upgrade changed the template.
"""
import os
import sys

MARKER = "// Added by patch_webview_client.py"
# The generated class has exactly one `companion object {` (the System.loadLibrary init);
# the override goes right before it, inside the class body.
ANCHOR = "    companion object {"
FILE_NAME = "RustWebViewClient.kt"

OVERRIDE = f"""\
    {MARKER} — keep the app process (and playback) alive when the shared WebView
    // renderer dies; RendererRecovery decides whether/when to restart the UI.
    @android.annotation.TargetApi(26)
    override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {{
        com.temidaradev.kopuz.RendererRecovery.onMainRendererGone(detail.didCrash())
        return true
    }}

"""


def find_file(target: str):
    if os.path.isfile(target):
        return target
    for root, _dirs, files in os.walk(target):
        if FILE_NAME in files:
            return os.path.join(root, FILE_NAME)
    return None


def patch_source(src: str):
    """Return (new_source, changed). Raises ValueError if the template is unexpected."""
    if MARKER in src:
        return src, False
    if "onRenderProcessGone" in src:
        raise ValueError(
            "template already overrides onRenderProcessGone (wry upgraded?) - review it "
            "and make sure it returns true, then adjust this script"
        )
    if "import android.webkit.*" not in src:
        raise ValueError("expected `import android.webkit.*` (RenderProcessGoneDetail) not found")
    if src.count(ANCHOR) != 1:
        raise ValueError(f"anchor {ANCHOR!r} found {src.count(ANCHOR)} times, expected exactly 1")
    return src.replace(ANCHOR, OVERRIDE + ANCHOR, 1), True


def patch(target: str) -> bool:
    path = find_file(target)
    if path is None:
        print(f"  ERROR: {FILE_NAME} not found under {target}", file=sys.stderr)
        return False
    with open(path, encoding="utf-8", newline="") as f:
        src = f.read()
    # Keep the file's own line endings for the injected block.
    crlf = "\r\n" in src
    work = src.replace("\r\n", "\n")
    try:
        new, changed = patch_source(work)
    except ValueError as e:
        print(f"  ERROR: {path}: {e}", file=sys.stderr)
        return False
    if not changed:
        print(f"  already patched: {path}")
        return True
    if crlf:
        new = new.replace("\n", "\r\n")
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(new)
    print(f"  injected onRenderProcessGone: {path}")
    return True


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print("Usage: patch_webview_client.py <RustWebViewClient.kt | dir containing it>")
        sys.exit(1)
    if not patch(sys.argv[1]):
        sys.exit(1)
