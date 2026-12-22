#!/usr/bin/env python3
"""Fail the build if an APK could not replace the released one, or lost its JNI side.

Checks, on the finished APK (standard library only, nothing is executed from it):
  1. it is signed (APK Signature Scheme v2) with the committed certificate, the one
     the released v0.7.139 carries. Another certificate means Android refuses the
     update and the user has to uninstall, losing config, sign-in and playlists;
  2. the applicationId is unchanged, and versionCode did not go down (a lower one is
     refused as a downgrade);
  3. a release-variant APK is not `debuggable`;
  4. R8 kept every Java class our and wry's Rust code looks up by name, and libmain.so
     exports the JNI functions those classes bind to.

Usage: verify_apk.py <app.apk> [--allow-debuggable]
"""
import argparse
import hashlib
import re
import struct
import sys
import zipfile

# SHA-256 of the certificate in android-src/debug.keystore. NEVER change this without
# a v3 key-rotation lineage: it is what makes updates install in place.
CERT_SHA256 = "c7b72be56332d99a5cd6a40e6ebe936d8c9cbcecb1971593f202038e10e1d3ed"
PACKAGE = "com.temidaradev.kopuz"
# v0.7.139 has versionCode 1 (the dx template hardcodes it).
MIN_VERSION_CODE = 1

ATTR_VERSION_CODE = 0x0101021B
ATTR_DEBUGGABLE = 0x0101000F
V2_BLOCK, V3_BLOCK = 0x7109871A, 0xF05368C0

# Reached by name over JNI (find_app_class in crates/player, find_class in wry) or
# from the manifest.
REQUIRED_CLASSES = [
    f"com/temidaradev/kopuz/{c}"
    for c in (
        "MediaReceiver", "MediaSessionHelper", "MusicService", "PlaybackService",
        "PotMinter", "RendererRecovery", "RestartActivity", "Updater", "YtLogin",
        "YtRefresh", "YtSession",
    )
] + [
    f"dev/dioxus/main/{c}"
    for c in (
        "Ipc", "MainActivity", "RustWebChromeClient", "RustWebView",
        "RustWebViewClient", "WryActivity",
    )
] + [
    "androidx/core/content/FileProvider",
    # Loaded reflectively by Media3's DefaultMediaSourceFactory (SoundCloud HLS).
    "androidx/media3/exoplayer/hls/HlsMediaSource$Factory",
]


def _prefixed(buf, off):
    n, = struct.unpack_from("<I", buf, off)
    return buf[off + 4:off + 4 + n], off + 4 + n


def signer_certs(apk: bytes):
    """SHA-256 of the first signer's certificate, per signature scheme block."""
    eocd = apk.rfind(b"PK\x05\x06")
    cd, = struct.unpack_from("<I", apk, eocd + 16)
    if apk[cd - 16:cd] != b"APK Sig Block 42":
        return {}
    size, = struct.unpack_from("<Q", apk, cd - 24)
    pos, end, out = cd - size, cd - 24, {}
    while pos < end:
        length, ident = struct.unpack_from("<QI", apk, pos)
        value = apk[pos + 12:pos + 8 + length]
        pos += 8 + length
        if ident in (V2_BLOCK, V3_BLOCK):
            signer, _ = _prefixed(_prefixed(value, 0)[0], 0)
            signed, _ = _prefixed(signer, 0)
            _, off = _prefixed(signed, 0)  # digests
            cert, _ = _prefixed(_prefixed(signed, off)[0], 0)
            out[ident] = hashlib.sha256(cert).hexdigest()
    return out


def _string_pool(d, off):
    count, _, flags, start, _ = struct.unpack_from("<5I", d, off + 8)
    out = []
    for i in range(count):
        p = off + start + struct.unpack_from("<I", d, off + 28 + 4 * i)[0]
        if flags & 0x100:  # UTF-8: utf16 length, then byte length
            p += 2 if d[p] & 0x80 else 1
            n, p = d[p], p + 1
            if n & 0x80:
                n, p = (n & 0x7F) << 8 | d[p], p + 1
            out.append(d[p:p + n].decode("utf-8", "replace"))
        else:
            n, = struct.unpack_from("<H", d, p)
            out.append(d[p + 2:p + 2 + 2 * n].decode("utf-16le"))
    return out


def manifest_info(d: bytes):
    """(package, versionCode, debuggable) from a binary AndroidManifest.xml."""
    pos, strings, res_ids = 8, [], ()
    package, version, debuggable = None, None, False
    while pos < len(d):
        kind, header, size = struct.unpack_from("<HHI", d, pos)
        if kind == 0x0001:
            strings = _string_pool(d, pos)
        elif kind == 0x0180:
            res_ids = struct.unpack_from(f"<{(size - header) // 4}I", d, pos + header)
        elif kind == 0x0102:
            _, name, start, step, count = struct.unpack_from("<IIHHH", d, pos + 16)
            for i in range(count):
                a = pos + 16 + start + i * step
                _, key, _, _, _, value = struct.unpack_from("<IIIHHI", d, a)
                res = res_ids[key] if key < len(res_ids) else 0
                if strings[name] == "manifest" and strings[key] == "package":
                    package = strings[value]
                elif strings[name] == "manifest" and res == ATTR_VERSION_CODE:
                    version = value
                elif strings[name] == "application" and res == ATTR_DEBUGGABLE:
                    debuggable = value != 0
        pos += size
    return package, version, debuggable


def dex_classes(d: bytes):
    """Names (a/b/C) of the classes DEFINED in one dex file."""
    str_off, = struct.unpack_from("<I", d, 0x3C)
    type_off, = struct.unpack_from("<I", d, 0x44)
    cls_n, cls_off = struct.unpack_from("<II", d, 0x60)
    out = set()
    for i in range(cls_n):
        t, = struct.unpack_from("<I", d, cls_off + 32 * i)
        s, = struct.unpack_from("<I", d, type_off + 4 * t)
        p, = struct.unpack_from("<I", d, str_off + 4 * s)
        while d[p] & 0x80:
            p += 1
        out.add(d[p + 1:d.index(b"\0", p + 1)].decode("utf-8", "replace")[1:-1])
    return out


def elf_exports(d: bytes):
    """Names of the defined dynamic symbols of an ELF64 library."""
    shoff, = struct.unpack_from("<Q", d, 0x28)
    step, count = struct.unpack_from("<HH", d, 0x3A)
    sections = [struct.unpack_from("<IIQQQQIIQQ", d, shoff + i * step) for i in range(count)]
    out = set()
    for s in sections:
        if s[1] != 11:  # SHT_DYNSYM
            continue
        names = sections[s[6]][4]
        for off in range(s[4], s[4] + s[5], 24):
            name, _, _, shndx = struct.unpack_from("<IBBH", d, off)
            if shndx:
                p = names + name
                out.add(d[p:d.index(b"\0", p)].decode("utf-8", "replace"))
    return out


def native_methods(d: bytes, wanted):
    """`Java_…` symbol names the `native` methods of `wanted` classes in a dex need."""
    def uleb(p):
        r = shift = 0
        while True:
            b = d[p]
            p += 1
            r |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                return r, p

    str_off, = struct.unpack_from("<I", d, 0x3C)
    type_off, = struct.unpack_from("<I", d, 0x44)
    meth_off, = struct.unpack_from("<I", d, 0x5C)
    cls_n, cls_off = struct.unpack_from("<II", d, 0x60)

    def string(i):
        p, = struct.unpack_from("<I", d, str_off + 4 * i)
        _, p = uleb(p)
        return d[p:d.index(b"\0", p)].decode("utf-8", "replace")

    def mangle(s):
        s = s.replace("_", "_1").replace("/", "_")
        return re.sub(r"[^A-Za-z0-9_]", lambda m: f"_0{ord(m[0]):04x}", s)

    out = set()
    for i in range(cls_n):
        fields = struct.unpack_from("<8I", d, cls_off + 32 * i)
        cls = string(struct.unpack_from("<I", d, type_off + 4 * fields[0])[0])[1:-1]
        data = fields[6]
        if cls not in wanted or not data:
            continue
        sf, p = uleb(data)
        inf, p = uleb(p)
        dm, p = uleb(p)
        vm, p = uleb(p)
        for _ in range(2 * (sf + inf)):
            _, p = uleb(p)
        for n in (dm, vm):
            idx = 0
            for _ in range(n):
                delta, p = uleb(p)
                flags, p = uleb(p)
                _, p = uleb(p)
                idx += delta
                if flags & 0x100:  # ACC_NATIVE
                    name, = struct.unpack_from("<I", d, meth_off + 8 * idx + 4)
                    out.add(f"Java_{mangle(cls)}_{mangle(string(name))}")
    return out


def verify(path: str, allow_debuggable: bool = False):
    """List of problems (empty = fine)."""
    with open(path, "rb") as f:
        raw = f.read()
    problems = []
    certs = signer_certs(raw)
    if V2_BLOCK not in certs:
        problems.append("no APK Signature Scheme v2 block")
    for ident, digest in certs.items():
        if digest != CERT_SHA256:
            problems.append(
                f"signed with certificate {digest} (block {ident:#x}), expected "
                f"{CERT_SHA256}: installed apps could NOT update to this APK"
            )
    with zipfile.ZipFile(path) as z:
        package, version, debuggable = manifest_info(z.read("AndroidManifest.xml"))
        dex = [z.read(n) for n in z.namelist() if re.fullmatch(r"classes\d*\.dex", n)]
        libs = [n for n in z.namelist() if re.fullmatch(r"lib/[^/]+/libmain\.so", n)]
        exports = {n: elf_exports(z.read(n)) for n in libs}
    if package != PACKAGE:
        problems.append(f"applicationId is {package!r}, expected {PACKAGE!r}")
    if version is None or version < MIN_VERSION_CODE:
        problems.append(f"versionCode {version} is below {MIN_VERSION_CODE}")
    if debuggable and not allow_debuggable:
        problems.append("APK is debuggable")
    classes = set().union(*(dex_classes(d) for d in dex)) if dex else set()
    missing = [c for c in REQUIRED_CLASSES if c not in classes]
    if missing:
        problems.append("classes missing from dex: " + ", ".join(missing))
    needed = set().union(*(native_methods(d, set(REQUIRED_CLASSES)) for d in dex)) if dex else set()
    if not libs:
        problems.append("no libmain.so")
    for lib, have in exports.items():
        # `main` is dlsym'd by dioxus to start the app.
        absent = sorted((needed | {"main"}) - have)
        if absent:
            problems.append(f"{lib} does not export: " + ", ".join(absent))
    print(
        f"  {path}: {len(raw) / 1e6:.2f} MB, {package} versionCode {version}, "
        f"debuggable={debuggable}, {len(classes)} classes, {len(needed)} native methods"
    )
    return problems


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description="Check that an APK can replace the released one.")
    ap.add_argument("apk")
    ap.add_argument("--allow-debuggable", action="store_true")
    args = ap.parse_args()
    found = verify(args.apk, args.allow_debuggable)
    for p in found:
        print(f"  ERROR: {p}", file=sys.stderr)
    sys.exit(1 if found else 0)
