# Prototype COBOL en format fixe

Le pipeline commun CLI/Desktop extrait les symboles et des appels du COBOL en
format fixe. Ce support est expérimental.
Le banc public et ses réponses attendues figurent dans `docs/bench/legacy-2026-10-22`.

## Périmètre

- Extensions `.cbl`, `.cob`, `.cobol`, `.cpy`, sans distinction de casse.
- Grammaire IBM Enterprise COBOL de Spantree, commit et notice MIT conservés dans
  `vendor/tree-sitter-cobol/PROVENANCE.md` et `LICENSE`.
- Format fixe : séquence en colonnes 1–6, indicateur en 7, code en 8–72.
  La zone de séquence accepte les caractères ASCII imprimables, notamment les
  marqueurs alphanumériques (`CR0001`), y compris sur les lignes exécutables.
  Les tabulations dans les sept premières colonnes et les caractères non ASCII
  dans la séquence restent refusés : avertissement avec ligne et cause, sans
  expansion arbitraire des tabulations. Dans CardDemo, cela concerne
  `app/cpy/CSLKPCDY.cpy:31` et `app/cpy/CUSTREC.cpy:6` (tabulation en colonne 1).
  Les lignes de commentaire, de débogage (`D`) et la zone après 72 sont traitées
  par le scanner de la grammaire. Le format libre est refusé avec avertissement.
- `PROGRAM-ID`, sections et paragraphes deviennent des `Function` avec une
  description de leur nature ; les données nommées deviennent des `Variable`.
  `DEFINES` relie les sections au programme et les paragraphes à leur section
  ou au programme ; sans PROGRAM-ID (copybook isolé), le fichier est le parent.
  Le propriétaire des instructions reste le paragraphe courant.
- Les `PERFORM` simples produisent des `CALLS` dans le programme courant.
  Les paragraphes homonymes gardent des identifiants distincts ; aucun repli
  vers le paragraphe d'un autre fichier.
- `CALL 'programme'` produit un lien seulement vers un `PROGRAM-ID` unique.
  Les cibles externes, dynamiques ou ambiguës restent des diagnostics,
  sans arête arbitraire. L'index des PROGRAM-ID est construit une fois par phase
  de résolution, puis interrogé par nom sans distinction de casse ; il est
  reconstruit lors des analyses incrémentales.
- `COPY nom.` produit un `IMPORTS` vers un unique `.cpy` de même nom,
  sans deviner l'ordre des bibliothèques de compilation.

## Limites volontaires

Pas d'expansion `COPY REPLACING`, `COPY OF/IN`, ni de configuration SYSLIB.
Pas d'expansion `PERFORM THRU/THROUGH`, de contrôle du flot par chute de paragraphe,
`GO TO`, `ALTER`, `ENTRY`, ni d'analyse des valeurs de cibles dynamiques.
Sur CardDemo figé, 303 plages PERFORM restent non développées ; 531 des
894 paragraphes ont une vivacité `unknown`. Aucun n'est marqué comme candidat
mort. Ces nombres limitent une prestation d'analyse du flot, même quand les
liens simples sont exacts.
Les copies ne sont pas injectées dans le programme : `IMPORTS` documente la
relation physique, sans prétendre résoudre les noms après prétraitement.
Le format libre, les programmes imbriqués ou multiples par fichier ne sont
pas couverts. L'encodage EBCDIC n'est pas ajouté.

La grammaire reconnaît certaines syntaxes `EXEC SQL`/`EXEC CICS`, mais ce prototype
n'extrait pas les tables DB2, curseurs, transactions, fichiers VSAM ou JCL en
entités et dépendances sémantiques. Une recherche documentaire peut retrouver
une instruction READ sans prouver la filiation d'un fichier physique.

Les sous-arbres ERROR/MISSING sont ignorés et un avertissement signale un AST
partiel. Le parseur a une limite de deux secondes par fichier. Le compteur
historique « Parsed » compte les passages au parseur, pas les AST sans erreur.
Aucune couverture complète ne peut être déduite de ce compteur.

La grammaire amont annonce CardDemo comme corpus cible. Un bon résultat sur ce
banc est donc une preuve d'intégration, pas un score de généralisation. Avant
vente, ajouter plusieurs corpus indépendants et des dialectes client autorisés.

## Validation et reproduction

Les tests `crates/code-explorer-ingest/tests/cobol.rs` vérifient les graphes,
l'indexation incrémentale et les absences de faux liens, avec des programmes
synthétiques distincts du corpus public. Utiliser un HOME et TMPDIR isolés.

```bash
cargo test -p code-explorer-core -p code-explorer-lang --lib
cargo test -p code-explorer-ingest --test cobol
cargo test -p code-explorer-ingest
cargo build --locked -p code-explorer-cli
python3 docs/bench/legacy-2026-10-22/fetch.py --root _qa/legacy
python3 docs/bench/legacy-2026-10-22/run.py --binary target/debug/code-explorer \
  --root _qa/legacy --output /chemin/preuves --phase after
```

Supprimer les copies de corpus sous `_qa/legacy` après la mesure. Les résultats
ne contiennent que des métadonnées et des sorties de requêtes, pas de copie des
sources clientes ou de corpus dans le dossier de partage.
