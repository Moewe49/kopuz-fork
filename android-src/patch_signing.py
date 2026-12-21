#!/usr/bin/env python3
"""Pin the signing key and configure the shipped (release) variant.

Signing
-------
dx scaffolds the Android app with the default debug signing, which resolves to a
per-machine `~/.android/debug.keystore` that a fresh CI runner regenerates every
build, so each release APK had a DIFFERENT signature and could never update in
place (the in-app updater + any sideload failed with
INSTALL_FAILED_UPDATE_INCOMPATIBLE). Merely dropping a keystore at
`$HOME/.android/debug.keystore` did NOT take (AGP's debug-keystore location isn't
`$HOME/.android` on the CI runner), so we override the debug signingConfig
explicitly to a keystore committed in the repo and copied next to build.gradle.

The `release` build type signs with that SAME config. Every APK released since the
keystore was committed carries this certificate, so a release-variant APK installs
over a debug-variant one as an ordinary update and keeps the app data. Never point
it at another key: Android would refuse the update and users would have to
uninstall (and lose their data). verify_apk.py enforces this after the build.

Release variant
---------------
The debug variant is `debuggable`, which makes ART compile without optimisations,
turns R8 off, and packages the native libraries at the fastest (worst) deflate
level. The release variant fixes all three; here we add what the dx template lacks:
resource shrinking, only the languages the app itself ships, and no build-time-only
Kotlin metadata. R8 keep rules come from crates/kopuz/build.rs + wry.

Appending a second `android { ... }` block is safe: Gradle merges repeated extension
blocks (mirrors patch_gradle_deps() in crates/kopuz/build.rs).
"""
import os
import sys

MARKER = "// Added by patch_signing.py"
# Copied next to build.gradle by the Justfile; file() resolves it against the module dir.
KEYSTORE = "kopuz-debug.keystore"

# locales/*.ftl as Android resource qualifiers. Libraries (AppCompat, Material,
# Media3) bring ~85 languages; only these can ever match the app's own UI.
# (iw/in are the qualifiers Android uses for Hebrew/Indonesian.)
LANGUAGES = [
    "ar", "de", "el", "en", "es", "fr", "hu", "in", "it", "iw", "ja", "ko",
    "pl", "pt-rBR", "ro", "ru", "tr", "uk", "zh-rCN",
]
# Only read by kotlin-reflect / the coroutine debugger, neither of which we use.
RESOURCE_EXCLUDES = ["DebugProbesKt.bin", "kotlin/**", "META-INF/*.version"]


def block(kts: bool) -> str:
    q = '"'
    langs = ", ".join(f"{q}{x}{q}" for x in LANGUAGES)
    excludes = ", ".join(f"{q}{x}{q}" for x in RESOURCE_EXCLUDES)
    if kts:
        return f"""

{MARKER} — committed signing key for debug AND release, plus release shrinking.
android {{
    signingConfigs {{
        getByName("debug") {{
            storeFile = file("{KEYSTORE}")
            storePassword = "android"
            keyAlias = "androiddebugkey"
            keyPassword = "android"
        }}
    }}
    defaultConfig {{
        resourceConfigurations += listOf({langs})
    }}
    buildTypes {{
        getByName("release") {{
            signingConfig = signingConfigs.getByName("debug")
            isMinifyEnabled = true
            isShrinkResources = true
        }}
    }}
    packaging {{
        resources {{
            excludes += setOf({excludes})
        }}
    }}
    lint {{
        checkReleaseBuilds = false
    }}
}}
"""
    return f"""

{MARKER} — committed signing key for debug AND release, plus release shrinking.
android {{
    signingConfigs {{
        debug {{
            storeFile file("{KEYSTORE}")
            storePassword 'android'
            keyAlias 'androiddebugkey'
            keyPassword 'android'
        }}
    }}
    defaultConfig {{
        resourceConfigurations += [{langs}]
    }}
    buildTypes {{
        release {{
            signingConfig signingConfigs.debug
            minifyEnabled true
            shrinkResources true
        }}
    }}
    packaging {{
        resources {{
            excludes += [{excludes}]
        }}
    }}
    lint {{
        checkReleaseBuilds false
    }}
}}
"""


def patch(app_dir: str) -> bool:
    for name in ("build.gradle.kts", "build.gradle"):
        path = os.path.join(app_dir, name)
        if not os.path.exists(path):
            continue
        with open(path, encoding="utf-8") as f:
            src = f.read()
        if MARKER in src:
            print(f"  already patched: {path}")
            return True
        with open(path, "w", encoding="utf-8") as f:
            f.write(src + block(name.endswith(".kts")))
        print(f"  pinned signing + release config: {path}")
        return True
    print(f"  ERROR: no app build.gradle(.kts) under {app_dir}", file=sys.stderr)
    return False


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Usage: patch_signing.py <app_module_dir>")
        sys.exit(1)
    sys.exit(0 if patch(sys.argv[1]) else 1)
