#![allow(clippy::disallowed_methods, reason = "build scripts are exempt")]

fn main() {
    println!("cargo::rustc-check-cfg=cfg(gles)");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target_os == "windows" {
        #[cfg(feature = "windows-manifest")]
        embed_resource();
    }
}

#[cfg(feature = "windows-manifest")]
fn embed_resource() {
    let manifest = std::path::Path::new("resources/windows/gpui.manifest.xml");
    let rc_file = std::path::Path::new("resources/windows/gpui.rc");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed={}", rc_file.display());
    // Cross-compiling, embed-resource runs llvm-rc on a preprocessed copy in OUT_DIR from the .rc's own directory,
    // so the crate-relative manifest path only resolves against the copy's directory.
    if !cfg!(windows) {
        let dir = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("resources/windows");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(manifest, dir.join("gpui.manifest.xml")).unwrap();
    }
    embed_resource::compile(rc_file, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
