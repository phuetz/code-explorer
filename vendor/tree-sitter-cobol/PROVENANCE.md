# Provenance

Source : https://github.com/Spantree/tree-sitter-cobol-enterprise
Commit : `86a2c479cb7e299e8dc3bb9db7a346502335d21e` (24 avril 2026).
Archive SHA-256 : `6c35900fe5bed58ac50aedf7f10d9692590d47e2b9202bc48bf4084a3d664224`.

`grammar.js`, `src/scanner.c` et `LICENSE` sont conservés sans modification.
Le fichier LICENSE conserve les notices MIT Spantree et Yutaro Sakamoto.
Le README amont indique une dérivation de yutaro-sakamoto/tree-sitter-cobol ;
ce dernier dit s'inspirer d'opensource-cobol : la provenance historique complète
n'a pas fait l'objet d'un audit juridique dans cette mission.

Parser généré avec `tree-sitter-cli 0.24.7`, `tree-sitter generate --abi 14`.
Les bindings Rust et le build.rs sont adaptés à tree-sitter 0.24.
Aucun téléchargement ni générateur nécessaire pour compiler Code Explorer.
La grammaire est pour le format fixe (colonnes 7 et 8–72), pas le format libre.

Le générateur 0.24.7 a produit un parser ABI 14 de 8,6 Mio environ. Les trois
en-têtes générés `src/tree_sitter/*` sont couverts par `LICENSE.tree-sitter`
(Max Brunsfeld, MIT). SHA-256 du parser.c :
`70277f33d6130e3ceda8b1b5dcae232b029afa44aeca97671cb50d6166b7af5b`.

Validation amont à ce commit : 30/31 exemples passent avec 0.24.7.
`Inline PERFORM UNTIL with READ AT END` attend `exception_phrase` mais obtient
`io_handler` ; aucune modification silencieuse du test amont.
Le prototype n'utilise aucun de ces deux noms pour l'extraction des appels.
