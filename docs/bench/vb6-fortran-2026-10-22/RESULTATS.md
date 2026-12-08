# Résultats VB6/VBA et Fortran, 22 octobre 2026

Comparaison à `32811de` ; mêmes questions et mêmes corpus que le chantier COBOL.
Trois indexations neuves par corpus/version, sans Git ni embeddings ni LLM,
binaire dev (debug désactivé), machine partagée. Le banc est déterministe (Cypher),
pas une évaluation de `ask`. [Vérité terrain et limites des scores](VERITE_TERRAIN.md).

| Corpus | Exactes avant → après | TP / FP / FN après | Pipeline médian | Phase calls médiane |
|---|---:|---:|---:|---:|
| carddemo | 8/10 → 8/10 | 34 / 19 / 3 | 1089 ms | 8 ms |
| vb6 | 0/10 → 10/10 | 10 / 0 / 0 | 6543 ms | 669 ms |
| quadpack | 0/10 → 10/10 | 17 / 0 / 0 | 198 ms | 4 ms |

Les cinq dépendances VB6 (V06–V10) donnent **5 TP, 0 FP** ; les quatre questions
d'appelants Fortran et l'inclusion F10 donnent **12 TP, 0 FP**. Les questions de
présence ne justifient aucune précision générale. COBOL conserve ses 30 dépendances
justes sur C03–C07 ; sa recherche documentaire C09 conserve 19 faux résultats,
et la question DB2 C10 reste sans réponse.

Audit supplémentaire des ensembles complets d'appels sortants, sans filtre sur la
cible : **8/8 exacts, 12 TP, 0 FP, 0 FN**, dont quatre liens sur DGEMM/DGEMV de
LAPACK en format fixe. Deux routines sans appel statique servent de contrôles
négatifs. Ce n'est pas un échantillon indépendant en aveugle ni un audit exhaustif.

## Charge du résolveur

200, 1 000 et 2 000 couples source/cible (400 à 4 000 fichiers). Une passe par taille,
ordre croissant, caches OS non purgés, charge variable : tendances seulement.
Scénario unique : exactement N liens. Scénario homonymes : exactement zéro lien.

| Langage / scénario | calls 200 | calls 1 000 | calls 2 000 |
|---|---:|---:|---:|
| vb6 / uniques | 8 ms | 96 ms | 114 ms |
| vb6 / homonymes | 16 ms | 79 ms | 81 ms |
| fortran / uniques | 10 ms | 20 ms | 63 ms |
| fortran / homonymes | 4 ms | 32 ms | 43 ms |

La structure de l'index évite le balayage des symboles par appel et borne les listes
d'homonymes à deux. Les temps incluent toutes les résolutions de la phase `calls`,
pas seulement VB/Fortran. Les mesures de charge précèdent le dernier garde-fou
`.ctl` et le nettoyage Clippy : le résolveur mesuré est sémantiquement celui livré.
Son empreinte est dans `verification.json`. L'audit fonctionnel est rejoué sur le
binaire livré dans `verification-livraison/verification.json`.

## Validation

**1 603 tests réussis, 0 échec, 7 ignorés**, `cargo test --locked --workspace --no-fail-fast`,
y compris les 73 tests Desktop, 12 tests COBOL et 15 tests VB/Fortran. Six tests
nouveaux étaient rouges avant l'implémentation. Les ignorés préexistants restent
ignorés ; aucun test nouveau n'est ignoré. `cargo check --locked --workspace --all-targets`
passe. Clippy termine avec les avertissements préexistants ; aucun dans les trois
nouveaux extracteurs/résolveur. Formatage ciblé et `git diff --check` passent.

Le HOME neuf exigeait un navigateur pour le test DOCX : Chrome système sélectionné
par `CODE_EXPLORER_CHROMIUM_CHANNEL=chrome`, sandbox maintenu, Xvfb privé. Le binaire
CLI compilé a été placé temporairement dans `crates/code-explorer-desktop/binaries/`
pour le build Tauri ; aucun paquet Desktop publié ni interface graphique validée.

Les arbres partiels sont signalés : pdXCF.cls sur PhotoDemon ; quadpack_generic.F90,
quadpack_tests.F90 et quadpack_test_module.F90 sur QUADPACK. Les réponses mesurées
restent exactes, sans prétendre que ces fichiers sont intégralement compris.
[Autres limites](../../VB6_FORTRAN.md).

## Reproduction

Sous HOME isolé et TMPDIR dans `_qa`, avec Cargo configuré localement :

```sh
lm-resizer exec -- python3 docs/bench/legacy-2026-10-22/fetch.py --root _qa/corpora
lm-resizer exec -- cargo build --locked -p code-explorer-cli
python3 docs/bench/legacy-2026-10-22/run.py --binary target/debug/code-explorer --root _qa/corpora --output _qa/preuves --phase apres
python3 docs/bench/vb6-fortran-2026-10-22/verify.py --binary target/debug/code-explorer --corpora _qa/corpora --work _qa/verification --output _qa/preuves --scale
```

Les scripts enveloppent les indexations longues avec LM Resizer et relisent tout
tee avant d'archiver une sortie. `lapack.json` fige quatre sources réelles et LICENSE.
Aucun corpus n'est incorporé au produit. Les preuves de cette mission sont dans
dossier de preuves du lot du 22 octobre 2026.
