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

La vérification native des archives Windows et macOS reste à faire pour cette version. Les candidats au code mort demandent une revue humaine. Voir `docs/AUDIT-REPORT.md` et `docs/windows-export.md`.
