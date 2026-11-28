# Code Explorer 0.2.3

Cette version élargit l’analyse des dépôts et rend ses limites plus visibles.

## Ce qui change

- Résolution Java améliorée pour certains appels de classe du même paquet ; l’analyse reste partielle et `impact` indique que des relations peuvent manquer.
- Avertissements d’impact affichés dans la CLI et dans les réponses MCP ; diagnostics d’export et outils de vérification corrigés.
- Dépendances de lecture DOCX et de connexions TLS mises à jour ; notices tierces actualisées.
- Archives accompagnées d’un guide, contrôle des versions du greffon et chemins de construction mieux vérifiés.

## Distribution et vérifications

Le workflow prépare des archives Linux x86_64, macOS Apple Silicon et Windows x86_64. Vérifiez les fichiers et attestations effectivement disponibles avant téléchargement. Le binaire Linux examiné exige GLIBC 2.39 ; celui construit par la CI doit être vérifié séparément.

## Limites

Le binaire macOS lié et la recette finale des trois plateformes restent à confirmer avant publication. Le build release Windows réussit localement avec et sans la préparation des dossiers ort-sys : le rouge historique lié aux liens symboliques du runner CI n’a pas été reproduit par ce build local ; la régression est couverte par des tests synthétiques. Mac Intel, Windows ARM64, installateurs et SmartScreen ne sont pas validés par cette reprise. Les candidats au code mort demandent une revue humaine ; voir `docs/AUDIT-REPORT.md` et `docs/windows-export.md`.
