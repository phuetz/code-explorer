# Grammaire vb6

Origine : https://github.com/harumiWeb/tree-sitter-vba/tree/83c5c3c3c7210468fb6745b585b5fb6532aa2376
Licence relue à la source : https://github.com/harumiWeb/tree-sitter-vba/blob/83c5c3c3c7210468fb6745b585b5fb6532aa2376/LICENSE (MIT).
Génération : `tree-sitter-cli 0.25.10 generate --abi 14` depuis `vba/vb6` ; runtime conservé 0.24.7.
Grammaire et scanner inchangés. Seuls les bindings Rust/build sont locaux.
Les corpus tiers amont ne sont pas incorporés.
SHA-256 parser.c : `b24f55339515f95b5767deaa578ca046703511fbba1966c4f30dd549ac89d675`.

Dialecte VBA également généré avec la même commande depuis `vba/`. SHA-256 : `278a6ec52ae9620ccfa26fadd80673208a2853df7ecc7c14a24f75c173d2c77b`.

Pour régénérer depuis les sources livrées : exécuter `tree-sitter generate --abi 14`
dans `vb6/`, puis recopier `vb6/src/parser.c` et `node-types.json` dans `src/` ;
le scanner VB6 et les en-têtes sont déjà dans `src/`. Exécuter la même commande
dans `vba/` (son parser reste dans `vba/src/`). Le générateur est celui de
`tree-sitter-cli@0.25.10`. Les en-têtes `src/tree_sitter/*` sont générés par cet
outil MIT. `LICENSE.tree-sitter` conserve leur attribution. La génération ne
fait pas partie du build Cargo.
