fn main() {
    for path in [
        "src/parser.c",
        "vba/src/parser.c",
        "src/scanner.c",
        "src/tree_sitter/parser.h",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    cc::Build::new()
        .include("src")
        .file("src/parser.c")
        .file("vba/src/parser.c")
        .file("src/scanner.c")
        .warnings(false)
        .compile("tree-sitter-vb6");
}
