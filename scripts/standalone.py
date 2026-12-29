#!/usr/bin/env python3
"""Packs the emulator, ROMs and programs into a single html file, which can be opened without a web server.

usage: standalone.py [--cube] <dir with wasm-bindgen output> <output dir> [file.xex|.atr|.car|.rom ...]

--cube: run six emulators on sides of a cube, programs are repeated if there are less than six of them
"""

import base64
import gzip
import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_FILES = [ROOT / "demos/laser_demo.xex"]
ROMS = ("osrom", "basic")
N_SIDES = 6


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
    args = sys.argv[1:]
    cube = "--cube" in args
    if cube:
        args.remove("--cube")
    wasm_dir, out_dir = map(Path, args[:2])

    roms, programs = [], []
    for path in [Path(p) for p in args[2:] or DEFAULT_FILES]:
        if not path.is_file():
            sys.exit(f"{path}: file not found")
        data = path.read_bytes()
        key = binary_key(path, data)
        files = roms if key in ROMS else programs
        if key in [f["key"] for f in files] and (key in ROMS or not cube):
            sys.exit(f"{path}: there is already other {key} file")
        files.append({"key": key, "name": path.name, "data": b64(data)})
    if "osrom" not in [f["key"] for f in roms]:
        data = (ROOT / "os.rom").read_bytes()
        roms.append({"key": "osrom", "name": "os.rom", "data": b64(data)})

    if cube:
        if len(programs) > N_SIDES:
            sys.exit(f"cube has {N_SIDES} sides only, {len(programs)} programs given")
        for n, program in enumerate(programs):
            program["slots"] = list(range(n, N_SIDES, len(programs)))
    files = roms + programs

    title = Path(programs[0]["name"]).stem if programs else "atari"
    if cube:
        title = "cube" if len(programs) > 1 else f"{title}_cube"
    values = {
        "TITLE": html.escape(title),
        "WASM": b64(gzip.compress((wasm_dir / "standalone_bg.wasm").read_bytes(), mtime=0)),
        # "</script>" inside of a js string would end the script element
        "WASM_JS": (wasm_dir / "standalone.js").read_text().replace("</script", "<\\/script"),
        "POKEY": b64((ROOT / "web/pokey/pokey.js").read_bytes()),
        "CONFIG": "cube=true" if cube else "",
        "FILES": json.dumps(files).replace("<", "\\u003c"),
    }
    template = (ROOT / "scripts/standalone.html").read_text()
    page = re.sub(r"@([A-Z_]+)@", lambda m: values[m[1]], template)

    out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / f"{title}.html"
    out.write_text(page)
    print(f"{out}: {out.stat().st_size / 1e6:.1f} MB, contains: {', '.join(f['name'] for f in files)}")


main()
