# Banc de pertinence des symboles

Ce banc mesure la recherche CLI BM25 après une indexation neuve, sans modèle,
embeddings, réseau ni configuration personnelle. Les sources factices et les
attendus sont versionnés dans `scripts/fixtures/symbol-relevance/` : JavaScript,
TypeScript, C# et Python. Les 21 cas couvrent propriétés de module, constantes,
camelCase, snake_case, acronymes, chiffres, préfixes composés, homonymes et deux
requêtes sans résultat attendu.

## Rejouer

Depuis la racine, avec une CLI construite à partir de la révision à tester :

```bash
python3 -m unittest discover -s scripts -p test_symbol_relevance.py -v
cargo test --offline --locked -p code-explorer-cli --test symbol_relevance
python3 scripts/symbol-relevance-bench.py \
  --binary target/debug/code-explorer \
  --output _qa/pertinence.json --require-perfect
```

Le test Rust vérifie les mêmes 21 cas par la CLI. Le script Python produit en
plus les métriques et toutes les commandes, sorties, codes de retour, identités
attendues et manquantes. Une identité est le triplet fichier/type/nom : une
fonction homonyme ne remplace pas une propriété. Les rangs proviennent des cinq
premières réponses de `query --compact`, dans l'ordre émis. Une sortie dont le
format est inconnu fait échouer le banc. Un fichier de résultat existant est
refusé pour conserver les preuves précédentes.

Le script crée et supprime ses corpus et son HOME dans `--work-dir` (par défaut
`_qa/` du dépôt). Il ne réutilise aucun index existant. Sous Windows, utiliser
`python` et `target\debug\code-explorer.exe`.

Pour le symptôme karts de l'étude du 2 novembre, ajouter une archive locale
produite depuis le dépôt déjà disponible, sans clone supplémentaire :

```bash
git -C /chemin/boucle-du-verger archive d9f5cf9 -o /chemin/lot/_qa/karts.tar
python3 scripts/symbol-relevance-bench.py \
  --binary target/debug/code-explorer \
  --karts-archive _qa/karts.tar \
  --output _qa/pertinence-karts.json --require-perfect
```

Les six cas karts ciblent `driftGrip` (nom complet, séparation par espace et par
underscore), `driftBoost`, `DEFAULT_TUNING` et `toggleAutopilot`. La preuve
enregistre le SHA-256 de l'archive fournie, celui du binaire et sa version.
L'appelant doit consigner la révision Git de l'archive : le script ne déduit pas
une révision à partir d'un tar et ne garantit pas sa provenance.

## Métriques et seuil

Pour chaque requête positive, `R` est l'ensemble explicite des identités
pertinentes attendues et `S5` les cinq premiers résultats :

| Mesure | Définition |
|---|---|
| Hit@1 / Hit@5 | Part des requêtes positives avec au moins une identité pertinente au rang 1 / dans S5 |
| Rappel macro@5 | Moyenne de `|R ∩ S5| / |R|` par requête positive |
| Rappel micro@5 | Somme des identités attendues retrouvées, divisée par la somme des attendus |
| MRR@5 | Moyenne de l'inverse du premier rang pertinent, zéro en cas d'absence dans S5 |
| Négatifs réussis | Requêtes sans attendu qui ne renvoient aucun résultat ; dénominateur séparé |
| Cas réussis | Tous les attendus présents, aucun interdit, ordre imposé respecté, négatifs vides |

`--require-perfect` sort avec le code 1 dès qu'un cas échoue. Le cas `point`
demande **Function et Property**, avec Function en tête : un Hit@5 égal à 1 ne
suffit donc pas à prouver un rappel égal à 1. `RemoveBg` doit retrouver
`RemoveBgCommand` sans les classes qui ne contiennent que Remove ou Bg.
`driftGrip` doit retrouver la propriété exacte sans son helper homonyme partiel.

Ces mesures portent sur les attendus explicites. Elles ne constituent pas une
mesure de précision sur tous les résultats possibles, de rappel sur tous les
symboles d'un dépôt, de vitesse, ni de qualité générale des recherches en
langage naturel. Les six variantes karts ne sont pas six défauts indépendants.

## Origine du faux négatif

La référence `dc010ca` n'était pas la tête locale la plus avancée au début du
lot. La base retenue `85a5b3f` contient la réunion `0e44209`, `46aeb3f` et les
correctifs Windows du chantier de construction. Elle contient déjà
l'indexation des constantes et propriétés de module (`6fcfb73`, `ef8fe74`) et
la recherche par sous-mots (`d060fd7`). Le banc doit être rejoué avec un binaire
issu de cette base, puis réindexer les corpus : changer le code sans remplacer
le binaire installé ne suffit pas. Aucune nouvelle modification du moteur ne
doit être déduite du seul échec d'une ancienne CLI.

## Mesure du 2 novembre 2026

Même corpus factice et même archive karts `d9f5cf9`, SHA-256
`a3b215e77d2b42bb67b278022fbee27ebea5368fabec51c78f7ce9936d0209ef`.
Chaque passage repart sans index. La comparaison porte sur le binaire installé
0.2.1 et une CLI Linux debug 0.3.0 construite sur la base `85a5b3f` ; elle ne
mesure pas isolément l'effet d'un seul commit.

| Corpus / CLI | Cas réussis | Hit@1 | Hit@5 | Rappel macro@5 | Rappel micro@5 | MRR@5 |
|---|---:|---:|---:|---:|---:|---:|
| Factice / 0.2.1 installée | 6/21 | 0,2632 | 0,2632 | 0,2368 | 0,2273 | 0,2632 |
| Factice / 0.3.0 construite | 21/21 | 0,8947 | 1,0000 | 1,0000 | 1,0000 | 0,9474 |
| Karts / 0.2.1 installée | 1/6 | 0,1667 | 0,1667 | 0,1667 | 0,1667 | 0,1667 |
| Karts / 0.3.0 construite | 6/6 | 1,0000 | 1,0000 | 1,0000 | 1,0000 | 1,0000 |

Les deux requêtes négatives factices passent dans les deux versions. Le rappel
factice est calculé sur 19 requêtes positives et 22 identités attendues.
`driftGrip` manque avec 0.2.1 ; la CLI construite le renvoie comme Property au
rang 1 dans `physics.js:22`. Les index karts contiennent respectivement 4 084
et 5 990 nœuds pour les mêmes 49 fichiers analysés. Ce volume supérieur ne
constitue pas à lui seul une preuve de meilleure précision.

Les preuves complètes sont les JSON `avant-021.json` et `apres-030.json` du lot
`20261102-finir-code-explorer-banc-de-pertinence-des-symboles/auteur/preuves`
dans le partage de Patrice. Le test CLI, les 24 tests FTS ciblés et les trois
tests des métriques passent sous Linux. La première compilation distante
Windows est bloquée avant les tests par le cache ONNX absent (`ort-sys`, code
101) ; cette mesure ne valide pas ce banc sous Windows.
