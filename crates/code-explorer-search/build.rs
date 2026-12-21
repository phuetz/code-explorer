use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var_os("CARGO_FEATURE_EMBEDDINGS").is_none()
    {
        return;
    }
    let Some(out_dir) = std::env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    // Cargo 1.100+ places build script outputs at
    // `<target>/<profile>/build/<pkg>/<hash>/out` instead of
    // `<target>/<profile>/build/<pkg>-<hash>/out`. `ort-sys` 2.0.0-rc.12
    // computes `OUT_DIR.ancestors().nth(3)` in `copy_dylibs`, which resolves
    // to `<target>/<profile>/build` instead of `<target>/<profile>`.
    // Forward `DirectML.dll` into `<target>/<profile>` and its `deps`/`examples`
    // directories so Windows executables and test binaries can load it.
    let Some(build_dir) = out_dir.ancestors().nth(3) else {
        return;
    };
    if build_dir.file_name().and_then(|name| name.to_str()) != Some("build") {
        return;
    }
    let Some(profile_dir) = build_dir.parent() else {
        return;
    };
    let source = build_dir.join("DirectML.dll");
    println!("cargo:rerun-if-changed={}", source.display());
    if !source.is_file() {
        return;
    }
    for dir in [
        profile_dir.to_path_buf(),
        profile_dir.join("deps"),
        profile_dir.join("examples"),
    ] {
        let dest = dir.join("DirectML.dll");
        if dest.exists() {
            continue;
        }
        if let Err(err) = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::copy(&source, &dest).map(|_| ()))
        {
            if !dest.exists() {
                println!(
                    "cargo:warning=Could not copy DirectML.dll to {}: {err}",
                    dest.display()
                );
            }
        }
    }
}
