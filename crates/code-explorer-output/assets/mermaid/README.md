# Mermaid embarqué

Bundle autonome Mermaid **11.17.2**, inchangé, avec sa licence MIT amont.
Seuls `dist/mermaid.min.js`, `LICENSE` et `package.json` du paquet sont conservés.
La compilation Rust n’exécute ni Node ni npm et ne télécharge aucun asset.
`CODE_EXPLORER_MERMAID_PACKAGE` reste une surcharge explicite.

Source : `https://registry.npmjs.org/mermaid/-/mermaid-11.17.2.tgz`.
Intégrité SHA-512 du tarball (identique au package-lock.json Desktop) :
`V6K3C8EBdEsPFZXSKMJe6ppQOENxuHARr9GvHX4hh47lAbhMRD9qf4oEK7LoaRQxULMa80/qt5gHO73aCleBBg==`.

Mise à jour : choisir une version dans le lock Desktop, télécharger son tarball,
vérifier son SHA-512 contre `integrity`, extraire ces trois fichiers, puis lancer
`cargo test -p code-explorer-output embedded_mermaid_is_the_pinned_bundle`
et le build CLI sans `node_modules`. Mettre à jour cette notice avec le lock.

SHA-256 de `dist/mermaid.min.js` :
`581ed7d74bd9048d0e3a91363927d72ef22942d7722546b27f7cc29e35390eb8`.
