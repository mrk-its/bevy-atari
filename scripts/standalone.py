#!/usr/bin/env python3
"""Packs the emulator, ROMs and programs into a single html file, which can be opened without a web server.

usage: standalone.py [--cube] <dir with wasm-bindgen output> <output dir> [cubes=<n>] [file.xex|.atr|.car|.rom ...]

--cube: run six emulators on sides of a cube, programs are repeated if there are less than six of them
cubes=<n>: number of cubes, all of them display the same emulators

If there is a <program>.keys file next to a program, it is packed too: timed key presses, see README.md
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
    n_cubes = 1
    for arg in [arg for arg in args if arg.startswith("cubes=")]:
        args.remove(arg)
        n_cubes = arg.removeprefix("cubes=")
        if not cube or not n_cubes.isdecimal() or not 1 <= int(n_cubes) <= 10000:
            sys.exit(f"{arg}: expected 1-10000 cubes, with --cube only")
        n_cubes = int(n_cubes)
    wasm_dir, out_dir = map(Path, args[:2])

    roms, programs, scripts = [], [], []
    for path in [Path(p) for p in args[2:] or DEFAULT_FILES]:
        if not path.is_file():
            sys.exit(f"{path}: file not found")
        data = path.read_bytes()
        key = binary_key(path, data)
        files = roms if key in ROMS else programs
        if key in [f["key"] for f in files] and (key in ROMS or not cube):
            sys.exit(f"{path}: there is already other {key} file")
        files.append({"key": key, "name": path.name, "data": b64(data)})
        script = path.with_suffix(".keys")
        if key not in ROMS and script.is_file():
            if scripts and not cube:
                sys.exit(f"{script}: there is already other .keys file")
            scripts.append({"key": "keys", "name": script.name, "data": b64(script.read_bytes()), "program": files[-1]})
    if "osrom" not in [f["key"] for f in roms]:
        data = (ROOT / "os.rom").read_bytes()
        roms.append({"key": "osrom", "name": "os.rom", "data": b64(data)})

    if cube:
        if len(programs) > N_SIDES:
            sys.exit(f"cube has {N_SIDES} sides only, {len(programs)} programs given")
        for n, program in enumerate(programs):
            program["slots"] = list(range(n, N_SIDES, len(programs)))
    for script in scripts:
        program = script.pop("program")
        if cube:
            script["slots"] = program["slots"]
    # loading a program removes the script of the previous one, so scripts have to be the last
    files = roms + programs + scripts

    title = Path(programs[0]["name"]).stem if programs else "atari"
    if cube:
        title = "cube" if len(programs) > 1 else f"{title}_cube"
        if n_cubes > 1:
            title = f"{title}_{n_cubes}"
    values = {
        "TITLE": html.escape(title),
        "WASM": b64(gzip.compress((wasm_dir / "standalone_bg.wasm").read_bytes(), mtime=0)),
        # "</script>" inside of a js string would end the script element
        "WASM_JS": (wasm_dir / "standalone.js").read_text().replace("</script", "<\\/script"),
        "POKEY": b64((ROOT / "web/pokey/pokey.js").read_bytes()),
        "CONFIG": f"cubes={n_cubes}" if cube else "",
        "FILES": json.dumps(files).replace("<", "\\u003c"),
    }
    template = (ROOT / "scripts/standalone.html").read_text()
    page = re.sub(r"@([A-Z_]+)@", lambda m: values[m[1]], template)

    out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / f"{title}.html"
    out.write_text(page)
    print(f"{out}: {out.stat().st_size / 1e6:.1f} MB, contains: {', '.join(f['name'] for f in files)}")


main()
