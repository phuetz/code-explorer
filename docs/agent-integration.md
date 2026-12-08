# Aide à la recherche de symboles

`code-explorer hook-guide` lit un événement JSON sur l’entrée standard. Pour une
recherche ciblant un symbole, il suggère `context` ou `impact` dans le champ
`additionalContext`. Le texte d’une recherche ordinaire et les événements sans
indice de recherche de symbole donnent une sortie vide.

```bash
printf '%s\n' '{"tool_name":"Grep","tool_input":{"pattern":"normalizeName"}}' |
  code-explorer hook-guide
```

La commande accepte jusqu’à 64 Kio par événement. Elle produit un conseil
local et laisse l’agent décider d’exécuter la recherche. Les indices du graphe
doivent ensuite être vérifiés dans la source.
