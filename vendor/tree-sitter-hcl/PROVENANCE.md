# Provenance

Source : https://github.com/tree-sitter-grammars/tree-sitter-hcl
Paquet crates.io : `tree-sitter-hcl` 1.1.0, révision amont `009def4ae38ec30e5b40beeae26efe93484ab286`.
SHA-256 de l'archive `.crate` : `5a7b2cc3d7121553b84309fab9d11b3ff3d420403eef9ae50f9fd1cd9d9cf012`.

La grammaire, le parser généré, le scanner, les en-têtes et les bindings Rust sont repris de cette archive. Le manifeste Cargo est adapté à une dépendance locale. La grammaire est sous licence Apache-2.0 ; les en-têtes tree-sitter sont couverts par la notice MIT conservée dans `LICENSE.tree-sitter`.

Le parser est généré en ABI 15 et demande tree-sitter 0.25 ou plus récent. La grammaire utilisée est celle de HCL fournie par le binding Rust amont ; la sémantique complète de Terraform n'est pas implémentée par le parser.
