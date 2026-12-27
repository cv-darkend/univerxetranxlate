# GPUI's Direct3D 11 shaders, compiled

GPUI's Windows renderer embeds compiled shaders. On Windows it compiles them with `fxc.exe`; a
release build from any other system must provide them through `GPUI_SHADERS_DIR`, as
`cargo build-windows` does with this directory.

- **Source:** `src/shaders.hlsl` of the crate `gpui_renderer_d3d11` 0.3.0, unmodified
  (SHA-256 `2ad091dc17a94084f160656f1bedd7fb76dbe0691e6a2908bd952cd94695b8e2`).
  License: Apache-2.0; parts adapted from Microsoft Terminal, MIT.
- **Compiler:** `D3DCompileFromFile` of Wine's own `d3dcompiler_47.dll`, from Wine 11.23 (Staging),
  with profiles `vs_4_1` / `ps_4_1` and optimization level 3. Wine is LGPL-2.1-or-later. No Microsoft
  compiler is used or included here.
- **Names:** `<module>_vs.cso` and `<module>_ps.cso`, as the renderer's build script expects.

## Regenerate

Needed when `gpui_renderer_d3d11` changes in `Cargo.lock`; `crates/app/tests/shaders.rs` fails until
then. Update the version and the hash in `regenerate.sh`, here and in that test, check that the
renderer's `build.rs` still lists the same modules, and run:

```sh
crates/app/shaders/regenerate.sh
```

It needs `cargo`, `x86_64-w64-mingw32-gcc` and Wine. It finds the source in the Cargo registry,
checks its hash, builds `compile.c` and runs it under Wine once per shader. It makes Wine use its
own `d3dcompiler_47.dll`, even in a prefix that has Microsoft's, and prints the Wine version: if it
is not the one above, update it there. The same Wine version gives identical files; another version
may give different, equivalent bytecode.

Older compilers can fail: vkd3d-compiler 1.19 rejects `SV_ClipDistance`. Fedora 45's Wine 11.23
packages lack the `winmd` files, so creating a new Wine prefix hangs; use an existing prefix.
