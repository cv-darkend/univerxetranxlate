# univerxetranxlate

A desktop translator for Windows, written in Rust with [GPUI](https://gpui.rs): select text in any
application, press a hotkey and read the translation in a small popup. Inspired by
[QTranslate](https://github.com/ahatem/QTranslate); this is new code, not a port.

## Status

Early technical spike for Windows x86_64: the hotkey, the translation and the popup work, without a
tray icon, settings or an installer. It is not yet tested by hand on a real Windows PC. The
workspace also builds and runs its tests on Linux, where only the demo is available and needs
Wayland.

## Use

Start `univerxetranxlate.exe`. Its console window says when the hotkey is ready and has to stay
open.

1. Select text in any application and press `Ctrl+Q`.
2. A popup next to the cursor shows the translation, or why there is none. **Copy** puts the
   translation on the clipboard.
3. Press Esc or click anywhere else to close the popup. Windows can refuse to give it the focus, for
   example over a program that runs as administrator. Then it closes when you go to another window;
   to close it without leaving that program, use its button, or click on it and press Esc.

To quit, press Ctrl+C in the console or close it. A Ctrl+C less than two seconds after a `Ctrl+Q`
can be ignored, because the program may take it for its own; press it again.

If another program already uses `Ctrl+Q`, the program says so in a window and ends. It also ends, and
says where it failed, after an internal failure.

The translation is into Spanish; `--to` changes that, and the source language is detected:

```sh
univerxetranxlate --to en
univerxetranxlate --to zh-CN
```

`--help` lists the options.

### What is sent

Each press sends the selected text to [MyMemory](https://mymemory.translated.net) over HTTPS,
without an account, together with the target language. Do not use it on text that must stay private.
The program keeps no history and never writes the selected or translated text to its console or to
a log.

### Limits

- MyMemory translates about 5000 characters a day without an account. Long text needs several
  requests, one after another. Closing the popup or pressing `Ctrl+Q` again stops the ones that were
  not sent yet.
- To read the selection the program sends Ctrl+C to the application and then restores the
  clipboard. Text, images, copied files and the private formats of applications come back; metafiles
  and live links to an OLE object do not.
- An application that takes more than 600 ms to copy counts as "no text was selected". Its copy is
  undone if it comes in the 5 seconds after the answer; later it stays on the clipboard.
- If what you had copied cannot be read in full, for example because its application does not
  deliver it, there is no translation and the clipboard stays as it is.
- In a terminal with nothing selected, `Ctrl+Q` can interrupt the running command, because the
  program sends Ctrl+C. Some editors copy the whole line when nothing is selected, so that line is
  translated.
- In windows that run as administrator the answer is "No text was selected", unless this program
  runs as administrator too. It is also the answer for copies that a password manager marks as
  private.

## Demo

```sh
univerxetranxlate --demo
```

It opens the popup with fixed Spanish, Japanese, Arabic and emoji samples, without network or
hotkey. Close it with Esc or its button. `--to` has no use here and is rejected.

## Build

`rust-toolchain.toml` pins the Rust version, and rustup installs it on the first build. If
`RUSTUP_TOOLCHAIN` is set in your environment it overrides that file: unset it, or set it to the
pinned version.

### Windows `.exe`, from Linux

Needs the MinGW-w64 linker (`x86_64-w64-mingw32-gcc`; Fedora: `mingw64-gcc`, Debian and Ubuntu:
`gcc-mingw-w64-x86-64`). From the repository root:

```sh
cargo build-windows --locked
```

The result is `target/x86_64-pc-windows-gnu/release/univerxetranxlate.exe`, a single file that needs
only DLLs included in Windows 10 (1703 or later) and Windows 11. `build-windows` is an alias in
`.cargo/config.toml` that embeds the compiled shaders of `crates/app/shaders`; that directory's
README says how they are made.

### On Windows

Needs the Visual Studio C++ build tools and the Windows SDK, whose `fxc.exe` compiles the shaders.

```sh
cargo build --release --locked
```

### On Linux, for development

Needs a C compiler and the headers of xkbcommon and fontconfig (Fedora: `libxkbcommon-devel` and
`fontconfig-devel`; Debian and Ubuntu: `libxkbcommon-dev` and `libfontconfig-dev`).

```sh
cargo run -- --demo
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

On Windows the tests press keys and replace the clipboard, so run them on a desktop that nobody is
using, with `cargo test --workspace --locked -- --test-threads=1`.

## Layout

- `crates/core`: logic without operating system or UI code.
- `crates/platform`: operating system integration; only Windows is planned for now.
- `crates/app`: the `univerxetranxlate` program and its popup.

## License

[MPL-2.0](LICENSE). The shaders in `crates/app/shaders` are compiled from GPUI (Apache-2.0).
