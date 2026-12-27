# Linux: Ctrl+Q on Wayland

Makes the program that `windows-spike.md` built for Windows work on the user's Linux desktop.
First target: KDE Plasma 6.8 on Wayland. Branch `feat/linux-wayland`, on top of `feat/windows-spike`.

## Specs

- **S1 Whole flow.** On Linux with Wayland, `univerxetranxlate` without `--demo` keeps running: select text in any application, press the hotkey, and a popup shows "Translating…" and then the translation, or why there is none. `--to` works as on Windows.
- **S2 Hotkey.** `Ctrl+Q` is asked for through the desktop (XDG `GlobalShortcuts` portal, or better evidence for another way). The user can accept or change it in the desktop's own dialog or settings, and the program says which keys are in force. If it is refused or taken, a clear message says so. One press gives one translation.
- **S3 Selection.** The text comes from the primary selection. The program sends no keys and never reads, changes or restores the user's clipboard, except for Copy. Content that a password manager marks as private is not read. Nothing selected gives "No text was selected.".
- **S4 Popup.** It opens on the monitor with the cursor, next to the cursor and inside the screen, above the other windows and with the keyboard focus. Esc and a click elsewhere close it. If the cursor's place cannot be known, it still opens on the right monitor. The user's screens: 1707x1067 at scale 1.5 on the left, 1920x1080 at scale 1 on the right.
- **S5 Copy.** The button puts the translation on the clipboard, and it stays there after the popup closes. "Copied" only appears once it is true.
- **S6 Privacy.** The selected text never reaches logs, errors or files. It only goes to the translation service.
- **S7 Windows keeps working.** Its behavior, tests and `.exe` do not change. The Linux dependencies are not built into it.
- **S8 Other desktops.** X11, or a Wayland desktop without the needed protocols, gets a message that names what is missing. `--demo` works as before.

Out of scope: tray, start at login, packages, other providers, tuning for GNOME or wlroots.

## Tasks

- [x] T1 — Platform crate: hotkey, selection, copy, support check (S2, S3, S5, S8) — writer — commit: 0d6092b
- [x] T2 — App: popup on Wayland and the whole flow; README, help (S1, S4, S6, S7) — writer — commit: 0d6092b
- [ ] T3 — CI, review and the user's try on this computer (S1-S7) — parent, then user — commit: pending

## Log

- L1 (user, 2026-12-27): "Mientras hagamos un compile aqui, quiero probarlo."
- L2 (user, 2026-12-27): "Pero me referia para linux, o solo quedo hecho para windows?" Asked when to do it, the user chose "Hacerla ahora (recomendado): Ctrl+Q completo en tu KDE con Wayland. La versión de Windows sigue sus pruebas en paralelo."
- L3 (parent, read on the user's session): KWin 6.8.4 offers `ext_data_control_manager_v1`, `zwlr_layer_shell_v1` v5, `zwp_primary_selection_device_manager_v1`, `wp_fractional_scale_manager_v1` and `xdg_activation_v1`; the `GlobalShortcuts` portal is version 2. gpui 0.3.0 has `WindowKind::LayerShell`. No `Ctrl+Q` is in `kglobalshortcutsrc`.
- L4 (parent): `Ctrl+Q` quits many KDE applications. While this program runs, the global shortcut wins over that; the README has to say so.
- L5 (T1-T2 evidence, 0d6092b): the whole flow works in a private headless Plasma/KWin 6.8.4 with two outputs at scales 1.5 and 1: place, corner, fullscreen, Copy, Esc, click outside, second press, held keys, nothing selected, private content, silent owners, dialog accepted and refused, portal killed and back, second copy, missing pieces. 156 tests, reran by the parent; clippy on both targets; `cargo build-windows` and the same Windows dependency tree. First frame 52-126 ms after the press, translation 1.1-1.4 s. The portal needs an installed .desktop file for a program outside a Flatpak; the program prints the command.
- L6 (known limits): a press without a new selection translates the last one again; a click on an empty part of the panel does not close the popup; with KWin's strictest focus-stealing prevention Esc needs a click first; selections of the user's own applications are unproven until T3.
