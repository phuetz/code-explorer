# Levée des réserves — 22 octobre 2026

Base : `e0419de`. Correctifs : `3ee58f4` (R1), `f53bbb1` (R2/R4),
`bea53cd` (R3 et tests R2/R4), `91997fe` (R5).

## Résultats reproduits

| Vérification | Résultat |
|---|---|
| Test R1 sur l'ancienne logique | Rouge : `main -> arr (global.f90)` malgré le tableau importé |
| Tests VB6/Fortran après correction | 19 réussis |
| Banc figé PhotoDemon | 10/10 ; 10 TP, 0 FP, 0 FN |
| Banc figé QUADPACK | 10/10 ; 17 TP, 0 FP, 0 FN |
| Banc CardDemo | 8/10 ; 34 TP, 19 FP, 3 FN ; inchangé |
| Graphe COBOL | 726 liens identiques à la relecture |
| PhotoDemon : présence du nom dans le corps appelant | 33 797/33 797 liens distincts |
| Échantillon VB6 de la relecture (graine 1) | 25/25 mêmes cibles ; types, modules et projets VBP relus |
| LAPACK : présence du nom dans le corps appelant | 10 082/10 082 liens |
| LAPACK : rappel indépendant CALL vers une cible unique | 7 257 retrouvés, 0 manquant |
| Mutation de la relecture (premier candidat arbitraire) | 3 tests échouent, 16 passent ; source restauré |
| Workspace complet, Desktop compris | 1 607 réussis, 7 ignorés, après reprise de la cible CLI |

La première suite complète avait 1 606 réussis et un échec d'environnement :
Chromium absent du HOME isolé. La cible `cli_integration` rejouée avec
`CODE_EXPLORER_CHROMIUM_CHANNEL=chrome` sur un Xvfb privé passe : 52 réussis,
1 ignoré. Aucun sandbox désactivé. Les 73 tests Desktop ont passé ; l'interface
Desktop n'a pas été validée visuellement.

## Reproduction

Sous HOME isolé et avec les corpus vérifiés par `legacy-2026-10-22/fetch.py` :

```sh
cargo test --locked -p code-explorer-ingest --test vb_fortran
cargo test --locked --workspace --no-fail-fast
python3 docs/bench/legacy-2026-10-22/run.py \
  --binary target/debug/code-explorer --root CHEMIN_CORPUS \
  --output CHEMIN_PREUVES --phase reserves
```

Les empreintes des arbres des trois corpus sont identiques à `corpora.json`.
La mutation conserve exactement les deux changements de la relecture :
`Index::module()` renvoie `candidates.first().copied()` ; `Index::resolve()`
tronque les candidats globaux à un élément. Les trois gardes qui échouent sont
`fortran_external_names_are_global_not_same_file_preferred`,
`fortran_duplicate_modules_and_missing_use_do_not_fall_back` et
`vb_unknown_receivers_private_and_duplicates_do_not_guess`.

## Limites conservées

Les fixtures `s7/cpp.F`, `s7/free.f` et `s7/tabbed.f` restent refusées, avec
fichier/ligne/raison dans le résumé et le JSON. Les cinq `.F` à directives CPP
de LAPACK sont également signalés. Le calcul de colonnes Unicode corrige
`s7/latin.f` : les liens DRIVER → WORK et DRIVER → AFTER sont présents.
Le préprocesseur et la détection automatique du format ne sont pas implémentés.

La présence d'un nom ne prouve pas, seule, la justesse de la cible ; les 25 liens
homonymes VB6 contrôlés ne sont pas une preuve universelle d'absence de faux liens.

Le rapport auteur du lot du 22 octobre 2026 et son dossier `preuves/`
conservent les sorties originales.

## Reprise après la relecture indépendante

Le bloquant `e1` est corrigé : un `.cls` sans preuve d'en-tête VB reste exclu,
mais son refus est visible dans `analyze` et `analyze.json`, y compris avec zéro
fichier reparsé. Le diagnostic disparaît après correction de l'en-tête ou retrait
du fichier. Un test reproduit le silence de `125e5a1` puis vérifie ce cycle.

Les trois faux liens Fortran relevés hors banc sont également corrigés :
réexport USE (`e2d`), interface générique (`e2f`), variable COMMON. Les noms
réexportés sont propagés comme bloqueurs, sans attribuer de cible transitive.
Les tests couvrent ONLY, alias, visibilité privée, appels directs conservés,
cycles, modules absents et collisions avec une routine importée.

Mesures de cette reprise : **24 tests VB6/Fortran**, **1 612 tests réussis,
0 échec, 7 ignorés** dans le workspace complet (Chrome système sur Xvfb privé).
Banc inchangé : VB6 **10/10**, Fortran **10/10**, COBOL **8/10**. Comparaison des
liens avec `125e5a1` : **0 retiré et 0 ajouté** sur PhotoDemon (33 804 liens,
33 797 distincts), QUADPACK (75 liens), CardDemo (726), LAPACK (10 082).
L'échantillon garde ses **25/25 cibles** ; rappel CALL LAPACK **7 257/7 257**.
Mutation historique : **3 échecs attendus, 21 réussis**, puis restauration.

Le bruit rustfmt dans `analyze.rs` et `pipeline.rs` a été retiré ; le diagnostic
CPP fixe précise désormais la directive non prise en charge.

Le rapport auteur de la reprise du même lot conserve les preuves.
