# Mermaid embarqué

Bundle autonome Mermaid **12.3.0**, inchangé, avec sa licence MIT amont.
Seuls `dist/mermaid.min.js`, `LICENSE` et `package.json` du paquet sont conservés.
La compilation Rust n’exécute ni Node ni npm et ne télécharge aucun asset.
`CODE_EXPLORER_MERMAID_PACKAGE` reste une surcharge explicite.

Source : `https://registry.npmjs.org/mermaid/-/mermaid-12.3.0.tgz`.
Intégrité SHA-512 du tarball (identique au package-lock.json Desktop) :
`4113TdXeLAsMruJ79OpFL5O8+LTFXhQqZ260rF3tgUmiNAtRm4Uume04I+65PRN6yZ69J4f8rVYWW8zRk65UYw==`.

Mise à jour : choisir une version dans le lock Desktop, télécharger son tarball,
vérifier son SHA-512 contre `integrity`, extraire ces trois fichiers, puis lancer
`cargo test -p code-explorer-output embedded_mermaid_is_the_pinned_bundle`
et le build CLI sans `node_modules`. Mettre à jour cette notice avec le lock.

SHA-256 de `dist/mermaid.min.js` :
`336df803d87a38b70a01e736e666c8f7601d2ce42f5e47c8fafe5d721074b9a3`.
