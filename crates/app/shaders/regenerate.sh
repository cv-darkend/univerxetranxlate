#!/usr/bin/env bash
# Recompiles GPUI's Direct3D 11 shaders into this directory on Linux.
# Needs: cargo, x86_64-w64-mingw32-gcc and Wine. See README.md.
set -euo pipefail

version=0.3.0
sha256=2ad091dc17a94084f160656f1bedd7fb76dbe0691e6a2908bd952cd94695b8e2

here=$(cd "$(dirname "$0")" && pwd)
cargo fetch --locked --manifest-path "$here/../../../Cargo.toml"
source=$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 4 \
    -path "*/gpui_renderer_d3d11-$version/src/shaders.hlsl" -print -quit)
[ -n "$source" ] || { echo "gpui_renderer_d3d11 $version is not in the Cargo registry" >&2; exit 1; }
echo "$sha256  $source" | sha256sum --check --quiet

wine --version
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
x86_64-w64-mingw32-gcc -O2 -Wall "$here/compile.c" -o "$work/compile.exe" -ld3dcompiler_47

for module in quad opaque_quad shadow path_tile underline monochrome_sprite subpixel_sprite polychrome_sprite; do
    for stage in vertex:vs fragment:ps; do
        output="${module}_${stage#*:}.cso"
        # "b": Wine's builtin compiler, even if the prefix or its settings have Microsoft's.
        WINEDLLOVERRIDES=d3dcompiler_47=b WINEDEBUG=${WINEDEBUG:--all} wine "$work/compile.exe" "Z:$source" \
            "${module}_${stage%:*}" "${stage#*:}_4_1" "Z:$work/$output"
        echo "$output"
    done
done
# Only replace the committed files once every shader compiled.
cp "$work"/*.cso "$here/"
