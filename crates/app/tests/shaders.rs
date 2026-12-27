//! The committed shaders must belong to the locked GPUI renderer: a mismatch builds fine
//! and then draws garbage on Windows.

use std::{fs, path::Path};

const RENDERER_VERSION: &str = "0.3.0";

const MODULES: [&str; 8] = [
    "quad",
    "opaque_quad",
    "shadow",
    "path_tile",
    "underline",
    "monochrome_sprite",
    "subpixel_sprite",
    "polychrome_sprite",
];

#[test]
fn every_shader_of_the_renderer_is_compiled_bytecode() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for module in MODULES {
        for stage in ["vs", "ps"] {
            let path = dir.join(format!("{module}_{stage}.cso"));
            let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            // DXBC container: magic at 0, total size at 24.
            assert_eq!(&bytes[..4], b"DXBC", "{}", path.display());
            let size = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
            assert_eq!(size as usize, bytes.len(), "{}", path.display());
        }
    }
}

#[test]
fn shaders_match_the_locked_renderer() {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let lock = fs::read_to_string(lock)
        .expect("Cargo.lock is readable")
        .replace("\r\n", "\n");
    assert!(
        lock.contains(&format!(
            "name = \"gpui_renderer_d3d11\"\nversion = \"{RENDERER_VERSION}\"\n"
        )),
        "GPUI's renderer changed: run crates/app/shaders/regenerate.sh, then update this test"
    );
}
