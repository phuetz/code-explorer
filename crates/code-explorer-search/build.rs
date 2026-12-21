use std::path::{Path, PathBuf};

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
    // Because `code-explorer-search` directly depends on `ort-sys`
    // (`links = "onnxruntime"`) on Windows, Cargo executes `ort-sys`'s build
    // script strictly before this script. Forward `DirectML.dll` into
    // `<target>/<profile>` and its `deps`/`examples` directories so Windows
    // executables, test binaries, and export packages find it next to binaries.
    let pkg_name = std::env::var("CARGO_PKG_NAME").unwrap_or_default();
    let Some((build_dir, profile_dir)) = resolve_v2_dirs(&out_dir, &pkg_name) else {
        return;
    };
    let source = build_dir.join("DirectML.dll");
    println!("cargo:rerun-if-changed={}", source.display());
    let Ok(source_meta) = std::fs::metadata(&source) else {
        return;
    };
    if !source_meta.is_file() {
        return;
    }
    let source_len = source_meta.len();
    let source_mtime = source_meta.modified().ok();
    for dir in [
        profile_dir.to_path_buf(),
        profile_dir.join("deps"),
        profile_dir.join("examples"),
    ] {
        let dest = dir.join("DirectML.dll");
        let already_synced = std::fs::metadata(&dest)
            .ok()
            .is_some_and(|meta| meta.is_file() && meta.len() == source_len);
        if !already_synced {
            match std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::copy(&source, &dest).map(|_| ()))
            {
                Ok(()) => {
                    // Preserve `source`'s mtime (written before this build
                    // script started) so emitting `rerun-if-changed` on `dest`
                    // restores deleted DLLs without forcing a second rebuild.
                    if let Some(mtime) = source_mtime {
                        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&dest) {
                            let _ = file.set_modified(mtime);
                        }
                    }
                }
                Err(err) => {
                    if !dest.exists() {
                        println!(
                            "cargo:warning=Could not copy DirectML.dll to {}: {err}",
                            dest.display()
                        );
                    }
                    continue;
                }
            }
        }
        println!("cargo:rerun-if-changed={}", dest.display());
    }
}

fn resolve_v2_dirs<'a>(out_dir: &'a Path, pkg_name: &str) -> Option<(&'a Path, &'a Path)> {
    let pkg_dir = out_dir.ancestors().nth(2)?;
    let build_dir = out_dir.ancestors().nth(3)?;
    if build_dir.file_name().and_then(|name| name.to_str()) != Some("build") {
        return None;
    }
    if !pkg_name.is_empty() && pkg_dir.file_name().and_then(|name| name.to_str()) != Some(pkg_name)
    {
        return None;
    }
    let profile_dir = build_dir.parent()?;
    Some((build_dir, profile_dir))
}
