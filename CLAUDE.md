# bevy-atari

Atari XL/XE emulator in Rust on Bevy 0.20. The browser (wasm32) is the primary target, native builds work too.
See README.md for features and user-facing build instructions.

## Commands

`.cargo/config.toml` defaults to wasm, so anything native needs an explicit `--target`:

```sh
cargo test --target x86_64-unknown-linux-gnu                       # unit tests + boot to Self Test, no window is opened
(cd bevy-atari-antic && cargo test --target x86_64-unknown-linux-gnu)  # offscreen rendering and collisions
EMBED_BINARIES='osrom=os.rom' cargo run --release --target x86_64-unknown-linux-gnu

cargo make serve                          # WebGPU, http://127.0.0.1:4000
cargo make serve-webgl2                   # WebGL2 fallback
cargo make -p release build-webgpu        # -p has to be BEFORE the task name, it is silently ignored after it
cargo make standalone [game.atr]          # single html file in target/standalone, opens from file://
cargo make standalone-cube [cubes=27] [os.rom] a.xex b.xex ...    # up to six programs
```

- Tests render on a GPU (or a software Vulkan / GL driver). `DUMP_DIR=<path>` makes the boot test store screenshots there.
- `cargo make` tasks need `rustup` (they call it to add the wasm32 target, so Arch's `rust` package is not enough) and
  `cargo-make`: `sudo pacman -S rustup cargo-make && rustup default stable`. `wasm-bindgen` is installed to `bin/` by
  the tasks.
- `wasm-bindgen` in `Makefile.toml` must be the same version as in `Cargo.lock`.
- `webgpu` and `webgl2` features are chosen at build time. CI deploys the WebGPU build only.

### cube27

The page with 27 cubes, the same command as in CI. The result is `target/standalone/cube_27.html`:

```sh
cargo make standalone-cube cubes=27 assets/cube27/os.rom assets/cube27/demos/*.xex
```

When only the programs or ROMs change, there is no need to rebuild wasm, run just the packer (its docstring describes
the arguments):

```sh
python3 scripts/standalone.py --cube target/standalone/wasm target/standalone cubes=27 \
  assets/cube27/os.rom assets/cube27/demos/*.xex
```

- `target/standalone/wasm` is created by `cargo make standalone` or `standalone-cube`, it has to exist already.
- `<program>.keys` next to a program is packed automatically (timed key presses).
- Give the ROM explicitly: without it the packer takes `os.rom` from the root of the repo.

## Layout

- `src/main.rs`: app setup, `atari_system` (main emulation loop), `set_binary` (loading ROMs / programs), boot test
- `src/system.rs`: `AtariSystem`: memory map, banking, hardware register dispatch, input
- `src/antic/`, `src/gtia.rs`, `src/pia.rs`, `src/pokey/` (`web.rs`: AudioWorklet, `native.rs`: web-audio-api)
- `src/hooks/`: code run when the CPU reaches given addresses: SIO patch (disk access) and `.xex` loader
- `src/script.rs`: timed key presses (`.keys` files, format is described in README.md)
- `src/messages.rs`: global message queue, the way JS (`src/js_api.rs`) and the debugger control the emulator
- `src/config.rs`: configuration, in the browser taken from the url fragment and local storage
- `src/cube.rs`: six emulators displayed on sides of cubes
- `src/atari800_state.rs`: Atari800 snapshot reader, currently not used
- `bevy-atari-antic/` (git submodule): ANTIC / GTIA rendering, the real work is done in `src/antic.wgsl`
- `web/`: the web page, `web/pokey` (git submodule): POKEY emulation in JS
- `scripts/standalone.py`, `scripts/standalone.html`: packer and page template of standalone files

A change in a submodule needs a commit there and then a commit of the updated pointer here.

## How it works

- Emulation runs in `FixedUpdate` at 50 Hz (PAL), independently of the display rate. Key presses are collected in
  `AtariKeyboard` until the next Atari frame.
- The CPU side collects registers per scanline, video memory and mode lines into `AnticData`. The GPU draws the 384x240
  screen and a collision texture, which is read back asynchronously, so collisions may be late by a frame or two.
- There may be many Ataris (`AtariSlot`). Only the one with `Focused` component gets the keyboard, others are muted.

## Gotchas

- Do not enable Bevy's `multi_threaded` feature: `AnticData` is shared between the main and render worlds.
- `AnticData` asset is uploaded only if marked as modified: use `into_inner()` on the result of `get_mut`.
- `emulator_6502` is patched to a fork, which panics on KIL opcodes. `atari_system` checks for them and stops only the
  affected Atari until its reset. A panic in wasm kills the whole page, so do not panic on bad data from programs.
- `MESSAGES` is a global: two tests running an app at the same time would steal each other's messages.
- Keep the shader free of compute and storage features, it has to work with WebGL2.
- Browsers start audio only after a click or key press. From `file://` audio worklets load only from `data:` urls, and
  modules or `fetch` do not work at all.
- `#basic=<url>` crashes the web app, because `basic` is also a boolean option in `config.rs`.
- The GDB server (`src/gdb.rs`, native) listens on port 9001 on all interfaces.

## Files

Do not commit programs and disk images (`demos/`, `*.xex`, `*.atr`): they are copyrighted. The same goes for generated
standalone files, they contain the OS ROM.

The only exception is `assets/cube27/`: CI packs these programs with `os.rom` from there into a page with 27 cubes, served
in `/cube/` (`master`) and `/test/cube/` (`dev`).
