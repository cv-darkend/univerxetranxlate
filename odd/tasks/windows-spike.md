# windows-spike — select text, press a hotkey, read the translation in a popup

Technical spike of univerxetranxlate: a new Rust + GPUI desktop translator for Windows, inspired by ahatem/QTranslate.
New code, not a file-by-file port. License MPL-2.0. Own name and icon. Branch: `feat/windows-spike`.

## Specs

- **S1 Project.** Cargo workspace, Rust 1.99, edition 2024, MPL-2.0, `publish = false`. Windows x86_64 is the first target ("Me gustaria de una para windows, es en uno de los sistemas donde mas le daran uso"). Crates: `crates/core` (no OS or UI code), `crates/platform` (OS traits plus the Windows implementation; other systems return a clear "not supported yet" error), `crates/app` (GPUI binary `univerxetranxlate`). The workspace must also build and test on Linux.
- **S2 Hotkey.** `Ctrl+Q` works from any Windows application. If another program already owns it, the app says so instead of failing silently.
- **S3 Selection.** On the hotkey the app reads the text selected in the other application: remember the clipboard, release held modifiers, send Ctrl+C, wait for the clipboard sequence number to change (at most 600 ms), read the text, restore the clipboard. No selection means no request, and the popup says that no text was selected. The user's clipboard text is never lost.
- **S4 Translation.** One provider, MyMemory, over HTTPS, behind a `Translator` trait. Source is auto-detected; the default target is Spanish, changeable with `--to <code>`. Network, HTTP-status, quota and malformed-response failures each give a readable message. Text over the provider's 500-byte limit is split on sentence or word boundaries, never inside a character. Selected text is never written to logs.
- **S5 Popup.** Borderless, always on top, near the cursor, fully inside that monitor's work area at any DPI scale. It shows loading, result or error; it has a Copy button; Esc or losing focus closes it. A new request replaces the previous one, and a late answer never overwrites a newer one.
- **S6 Scripts.** `univerxetranxlate --demo` opens the popup with fixed Spanish, Japanese and Arabic samples plus an emoji, without network or hotkey. Arabic must have joined letters and right-to-left order. Record what really renders; do not hide a defect.
- **S7 Windows build.** One documented command on Linux produces a runnable `univerxetranxlate.exe` (target `x86_64-pc-windows-gnu`). A GitHub Actions workflow builds and tests on `windows-latest`. The repository is the private GitHub repo `cv-darkend/univerxetranxlate` (L8); making it public is the user's decision.

Out of scope for the spike: tray, settings, history, more providers, OCR, speech, dictionary, documents, plugins, installer, Linux and macOS integrations.

## Tasks

- [ ] T1 — Workspace, GPUI window with the S6 demo, `.exe` cross-built from Linux (S1, S6, S7) — writer — commit: pending
- [ ] T2 — Core: `Translator`, MyMemory, splitting, popup placement geometry, request ownership (S4, S5) — writer — commit: pending
- [ ] T3 — Windows platform: hotkey, selection capture, cursor and work area (S2, S3, S5) — writer — commit: pending
- [ ] T4 — Wire hotkey → selection → translation → popup in the app; README (S2–S5) — writer — commit: pending
- [ ] T5 — Windows CI workflow and validation on real Windows (S6, S7) — writer, then user — commit: pending

T1 first (it proves the premise). T2 and T3 may run together after T1. T4 needs both.

## Log

- L1 (user, 2026-12-27, verbatim): "Quiero que validemos una cosa probailidades de rebuilt https://github.com/ahatem/QTranslate usando blood lang"
- L2 (user, verbatim): "Bueno y si le hacemos el port en rust con GPUI?"
- L3 (agent proposal the user answered): new design in Rust + GPUI, not a file-by-file port. Step 1, technical spike: "atajo → selección → popup, con textos en español, japonés y árabe". Repo `~/projects/<nombre>`, MPL-2.0, own name and icon.
- L4 (user, verbatim): "Me gustaria de una para windows, es en uno de los sistemas donde mas le daran uso, univerxetranxlate"
- L5 (agent evidence): local toolchain has target `x86_64-pc-windows-gnu`, `x86_64-w64-mingw32-gcc` and Wine; no MSVC, no `fxc.exe`, no Windows VM. `gpui-pre-windows` 0.3.12 `build.rs` compiles HLSL with `fxc.exe` only when the HOST is Windows and debug assertions are off; with debug assertions on, the shaders are compiled at run time. A cross-built release profile therefore probably needs `debug-assertions = true`.
- L6 (agent evidence): snap-desk (GPL-3.0: read for facts, never copy code) patches `gpui-pre-windows` 0.3.12 because borderless windows are placed half a frame too high and the size is scaled twice when a window opens on a display with a different DPI.
- L7 (agent decision): `Ctrl+Q` comes from QTranslate's default. Default target Spanish is an assumption, stated to the user.
- L8 (user, 2026-12-27, verbatim): "pero vamos trabajarlo desde el repo". Asked what it meant, the user chose: "Repo privado en GitHub (recomendado)" (create `cv-darkend/univerxetranxlate` as private, push the branches, use GitHub Actions to build and test on Windows).
- L9 (user, 2026-12-27, verbatim): "O sea deja todo listo e inicio sesion alla." The work continues in a session opened in this repository. T1 was launched from the previous session and cancelled before it wrote any file, so **the next step is T1, from zero**.
- L10 (handoff, T1 brief): an honest "GPUI does not cross-build, because..." with evidence is a valid result. Choose published crates with a single GPUI version in the lockfile (cached locally: gpui-kit / gpui-component 1.0.0, gpui-pre 0.3.12); prefer plain GPUI if the kit adds nothing. Set `debug-assertions` as narrowly as possible (L5). Do not vendor or patch GPUI in T1; report if L6 makes it necessary. Checks: fmt, clippy with `-D warnings`, tests on Linux; release cross-build; exe size and imported DLLs (`x86_64-w64-mingw32-objdump -p`), flagging any a clean Windows lacks; `--help` and `--demo` under Wine with a throwaway WINEPREFIX and a timeout. A Wine-only failure does not prove a Windows failure. No synthetic keyboard or mouse input on the user's desktop.
- L11 (handoff, references): GPUI examples in `~/.cargo/registry/src/*/gpui-pre-0.3.12/examples`; a working GPUI app with Windows CI in `~/projects/gentle-shell-gpui` (`.github/workflows/ci.yml`, `packaging/windows/`). QTranslate can be cloned from https://github.com/ahatem/QTranslate (studied at commit 205fbe97, MPL-2.0); its selection capture is `SelectionCapture.kt` under `ui-swing/.../ui/shared/clipboard/`.
- L12 (open question for the user): is there a real Windows 10/11 PC to try the hotkey, popup and text rendering (T5)? CI on `windows-latest` builds and runs tests but does not replace that manual check.
