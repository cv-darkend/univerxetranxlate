# univerxetranxlate

A desktop translator for Windows and Linux, written in Rust with [GPUI](https://gpui.rs): select
text in any application, press a hotkey and read the translation in a small popup. Inspired by
[QTranslate](https://github.com/ahatem/QTranslate); this is new code, not a port.

## Status

Early version for x86_64: the hotkey, the translation and the popup work, without a tray icon,
settings or an installer.

- Windows: automatic tests on a real Windows cover the popup, the clipboard and the hotkey. It has
  also been used by hand in a browser without problems; other applications have not been tried yet.
- Linux: made for KDE Plasma 6 on Wayland, and tested on a virtual one. Other Wayland desktops need
  the protocols `ext_data_control_manager_v1` and `zwlr_layer_shell_v1` and the `GlobalShortcuts`
  portal; the program says which one is missing. X11 is not supported.

## Use

### Download

The [latest release](https://github.com/cv-darkend/univerxetranxlate/releases/latest) has one file
for each system. No account is needed.

- **Windows** 10 (1703 or later) and 11: `univerxetranxlate-windows-x86_64.zip`. Right-click it and
  choose **Extract All**, then open `univerxetranxlate.exe` in the new folder. The `.exe` is not
  signed, so SmartScreen can show "Windows protected your PC": choose **More info** and then **Run
  anyway**.
- **Linux**: `univerxetranxlate-linux-x86_64.tar.gz`. Unpack it and go to its folder:

  ```sh
  tar -xf univerxetranxlate-linux-x86_64.tar.gz
  cd univerxetranxlate-linux-x86_64
  ./univerxetranxlate --help
  ```

  It needs glibc 2.39 or later and the library `libxkbcommon.so.0`, which desktops with Wayland
  have. The program starts on Debian 13, Ubuntu 24.04 and 26.04, Fedora 40 and 44, openSUSE Leap 16
  and Arch Linux, but not on Debian 12. That is only about starting: "Status" says which desktops
  it works on.

### On Windows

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

### On Linux

The desktop gives hotkeys only to programs that it knows, so run this once. It writes one small file
that names the program; it does not add it to the menu:

```sh
mkdir -p ~/.local/share/applications && printf '[Desktop Entry]\nType=Application\nName=univerxetranxlate\nNoDisplay=true\n' > ~/.local/share/applications/io.github.cv_darkend.univerxetranxlate.desktop
```

Then start `./univerxetranxlate` in a terminal, which has to stay open. The first time, the desktop
opens a window that asks whether the program may have `Ctrl+Q`. Accept it there or choose other keys;
Plasma warns that `Ctrl+Q` is also the usual key to quit. The terminal then says which keys are in
force. Later you can change them in the shortcuts page of the system settings, and also there if you
refused.

**While the program runs, `Ctrl+Q` no longer quits other applications.** Choose other keys if you
use it for that.

1. Select text in any application and press the hotkey.
2. A popup next to the cursor shows the translation, or why there is none. **Copy** puts the
   translation on the clipboard.
3. Press Esc or click in another window to close the popup. If you raised the focus stealing
   prevention of Plasma above "Low", up to the strictest level, the popup opens without the focus:
   use its button, or click on it first.

To quit, press Ctrl+C in the terminal. What you copied from the popup leaves the clipboard then,
unless a clipboard manager keeps it, as the one of Plasma does.

### Language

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
  requests, one after another. Closing the popup or pressing the hotkey again stops the ones that
  were not sent yet.

On Windows:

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

On Linux:

- The program reads the primary selection, the text that a middle click pastes. It sends no keys and
  does not touch the clipboard. Many applications leave the last selection there: without a new one,
  the hotkey translates the earlier text again, even that of another application. An application
  that does not fill it gives "No text was selected".
- What a password manager marks as private also counts as no text.
- An application that takes more than a second to deliver its text gets no translation.
- A click on something that never takes the focus, such as the empty part of a panel, does not close
  the popup.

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

### On Linux

Needs a C compiler and the headers of xkbcommon and fontconfig (Fedora: `libxkbcommon-devel` and
`fontconfig-devel`; Debian and Ubuntu: `libxkbcommon-dev` and `libfontconfig-dev`).

```sh
cargo build --release --locked -p univerxetranxlate
```

The result is `target/release/univerxetranxlate`. For development:

```sh
cargo run -- --demo
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

On Windows the tests press keys and replace the clipboard, so run them on a desktop that nobody is
using, with `cargo test --workspace --locked -- --test-threads=1`.

## Layout

- `crates/core`: logic without operating system or UI code.
- `crates/platform`: operating system integration, for Windows and for Linux with Wayland.
- `crates/app`: the `univerxetranxlate` program and its popup.

## License

[MPL-2.0](LICENSE). The shaders in `crates/app/shaders` are compiled from GPUI (Apache-2.0).

Each download has the licenses of the software inside its program: `THIRD-PARTY-LICENSES` for the
Rust packages and `RUST-STANDARD-LIBRARY-LICENSES.html` for the Rust standard library. CI makes the
first one from `about.toml` and `about.hbs` with
[cargo-about](https://github.com/EmbarkStudios/cargo-about).
