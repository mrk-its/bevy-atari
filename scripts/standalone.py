#!/usr/bin/env python3
"""Packs the emulator, ROMs and programs into a single html file, which can be opened without a web server.

usage: standalone.py <dir with wasm-bindgen output> <output dir> [file.xex|.atr|.car|.rom ...]
"""

import base64
import gzip
import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_FILES = ["laser_demo.xex"]


def b64(data):
    return base64.b64encode(data).decode()


def binary_key(path, data):
    """the same rules as in web/js/app.js"""
    ext = path.suffix.lower()
    if ext in (".rom", ".bin"):
        key = {0x4000: "osrom", 0x2000: "basic"}.get(len(data))
        if not key:
            sys.exit(f"{path}: invalid length of rom file: {len(data)}")
        return key
    key = {".xex": "xex", ".atr": "disk_1", ".car": "car"}.get(ext)
    if not key:
        sys.exit(f"{path}: unknown type of file")
    return key


def main():
    wasm_dir, out_dir = map(Path, sys.argv[1:3])
    paths = [Path(p) for p in sys.argv[3:] or DEFAULT_FILES]

    files = {}
    for path in paths:
        if not path.is_file():
            sys.exit(f"{path}: file not found")
        data = path.read_bytes()
        key = binary_key(path, data)
        if key in files:
            sys.exit(f"{path}: there is already other {key} file")
        files[key] = {"key": key, "name": path.name, "data": b64(data)}
    if "osrom" not in files:
        data = (ROOT / "os.rom").read_bytes()
        files["osrom"] = {"key": "osrom", "name": "os.rom", "data": b64(data)}

    title = next((p.stem for p in paths if p.suffix.lower() not in (".rom", ".bin")), "atari")
    values = {
        "TITLE": html.escape(title),
        "WASM": b64(gzip.compress((wasm_dir / "standalone_bg.wasm").read_bytes(), mtime=0)),
        # "</script>" inside of a js string would end the script element
        "WASM_JS": (wasm_dir / "standalone.js").read_text().replace("</script", "<\\/script"),
        "POKEY": b64((ROOT / "web/pokey/pokey.js").read_bytes()),
        "FILES": json.dumps(list(files.values())).replace("<", "\\u003c"),
    }
    template = (ROOT / "scripts/standalone.html").read_text()
    page = re.sub(r"@([A-Z_]+)@", lambda m: values[m[1]], template)

    out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / f"{title}.html"
    out.write_text(page)
    print(f"{out}: {out.stat().st_size / 1e6:.1f} MB, contains: {', '.join(f['name'] for f in files.values())}")


main()
