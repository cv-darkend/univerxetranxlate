# univerxetranxlate

A desktop translator for Windows, written in Rust with [GPUI](https://gpui.rs): select text in any
application, press a hotkey and read the translation in a small popup. Inspired by
[QTranslate](https://github.com/ahatem/QTranslate); this is new code, not a port.

## Status

Early technical spike. Only the popup's demo works: the `Ctrl+Q` hotkey, reading the selected text
and translating it are not implemented yet. Windows x86_64 is the first target. The workspace also
builds and runs its tests on Linux, where only the demo is available and needs Wayland.

## Demo

```sh
univerxetranxlate --demo
```

It opens the popup with fixed Spanish, Japanese, Arabic and emoji samples, without network or
hotkey. Close it with Esc or its button. `--help` lists the options.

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
This path has not been tried yet.

```sh
cargo build --release --locked
```

### On Linux, for development

Needs a C compiler and the xkbcommon headers (Fedora: `libxkbcommon-devel`).

```sh
cargo run -- --demo
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

## Layout

- `crates/core`: logic without operating system or UI code.
- `crates/platform`: operating system integration; only Windows is planned for now.
- `crates/app`: the `univerxetranxlate` program and its popup.

## License

[MPL-2.0](LICENSE). The shaders in `crates/app/shaders` are compiled from GPUI (Apache-2.0).
