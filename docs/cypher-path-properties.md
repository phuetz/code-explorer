# Propriétés des relations sur les chemins bornés

Le moteur mémoire accepte `MATCH (c)-[r:EXTENDS*1..3]->(b)`.
`RETURN r` reste une liste de relations dans l'ordre du parcours.
`RETURN r.confidence, r.reason` produit des scalaires pour une seule arête,
des listes ordonnées pour plusieurs arêtes et des listes vides pour zéro arête.
Une propriété absente garde sa valeur JSON `null` à sa position dans la liste.
`DISTINCT` compare ces valeurs projetées, y compris les listes.

Chaque prédicat atomique de `WHERE` portant sur une propriété de `r` doit
être vrai pour toutes les arêtes du chemin ; il est faux sur un chemin vide.
Ainsi `WHERE r.confidence >= 0.5` conserve les chemins dont toutes les arêtes
atteignent ce seuil. Les opérateurs `AND`, `OR`, `NOT` combinent ensuite ces
résultats : `NOT (r.reason = 'x')` signifie que toutes les arêtes ne portent
pas la raison `x`, tandis que `r.reason <> 'x'` exige qu'aucune ne la porte.
Il s'agit d'une extension du sous-ensemble local, pas de la syntaxe Neo4j.

`ORDER BY` conserve son ordre total existant : scalaires numériques d'abord,
puis chaînes et représentations JSON des listes en ordre lexicographique.
Les propriétés `source_id`/`sourceId` et `target_id`/`targetId` sont synonymes,
sur une relation simple comme sur un chemin.
