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

## Observation historique du 2 novembre 2026

Le corpus factice versionné a donné 6/21 cas réussis avec la CLI 0.2.1 et
21/21 avec une CLI 0.3.0. Cette comparaison historique ne mesure pas l’effet
isolé d’un commit et ne remplace pas un rejeu sur la révision évaluée.
Les deux requêtes négatives passent dans les deux versions ; le rappel est
calculé sur 19 requêtes positives et 22 identités attendues.

| Corpus / CLI | Cas réussis | Hit@1 | Hit@5 | Rappel macro@5 | Rappel micro@5 | MRR@5 |
|---|---:|---:|---:|---:|---:|---:|
| Factice / 0.2.1 | 6/21 | 0,2632 | 0,2632 | 0,2368 | 0,2273 | 0,2632 |
| Factice / 0.3.0 | 21/21 | 0,8947 | 1,0000 | 1,0000 | 1,0000 | 0,9474 |

Seul le corpus factice fourni est reproductible depuis ce dépôt. Les mesures
sur des corpus externes non distribués ne sont pas présentées comme preuve.
