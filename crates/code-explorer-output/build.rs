use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=CODE_EXPLORER_MERMAID_PACKAGE");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let package = env::var_os("CODE_EXPLORER_MERMAID_PACKAGE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("assets/mermaid"));
    let js = package.join("dist/mermaid.min.js");
    let license = package.join("LICENSE");
    let manifest = package.join("package.json");
    for p in [&js, &license, &manifest] {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    let metadata: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).expect(
        "Missing vendored Mermaid asset; restore crates/code-explorer-output/assets/mermaid or set CODE_EXPLORER_MERMAID_PACKAGE",
    ))
    .unwrap();
    let version = metadata["version"].as_str().unwrap();
    let attribution = fs::read_to_string(&license).unwrap();
    let source = fs::read_to_string(&js).unwrap();
    assert!(!source.to_ascii_lowercase().contains("</script"));
    let bundled = format!(
        "/*! Mermaid {version}\n{}\n*/\n{source}",
        attribution.replace("*/", "* /")
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("mermaid_asset.rs");
    fs::write(output, format!("pub const MERMAID_VERSION: &str = {version:?};\npub const MERMAID_JS: &str = {bundled:?};\npub const MERMAID_LICENSE: &str = {attribution:?};\n")).unwrap();
}
