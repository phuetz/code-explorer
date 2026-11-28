# Code Explorer 0.2.3

Cette version élargit l’analyse des dépôts et rend ses limites plus visibles.

## Ce qui change

- Résolution des appels Rust qualifiés, des interfaces C# et des imports TypeScript en monorepo ; détection des routes Django.
- Recherche par nom exact, sous-mots camelCase et accents ; constantes et fonctions shell recherchables. Les extraits devenus décalés sont signalés.
- Sept outils MCP par défaut, avec sélection explicite du dépôt en cas d’ambiguïté et indications de fraîcheur et de troncature.
- Rapports d’audit HTML, Markdown, PDF et JSON : cycles, complexité, points chauds, couplage et candidats au code mort, avec annotations des faux positifs.
- Fraîcheur fondée sur les sources, y compris non commitées ; `watch` conserve les relations des fichiers inchangés et les exclusions choisies.
- Exports avec Mermaid local, corrections des listes et tableaux DOCX, lanceurs Windows réparés.
- `serve` exige un jeton, y compris en local ; clés séparées par fournisseur, sandbox Chromium et erreurs DPAPI explicites.

## Distribution et vérifications

Le workflow prépare Linux x86_64, macOS Apple Silicon et Windows x86_64, avec notices de dépendances, sommes SHA-256 et attestations. Vérifier la présence effective de chaque archive sur cette release avant téléchargement.

La validation du 27 novembre sur la révision précédente a réussi : 90 tests Python (8 ignorés) sur Linux et la suite Rust Windows sur host-b. Les résultats de la présente version doivent être confirmés par sa recette propre. Le binaire Linux examiné exige GLIBC 2.39 ; celui de la CI doit encore être contrôlé.

## Limites

Le binaire macOS lié et la recette finale des trois plateformes restent à confirmer avant publication. Le build release Windows réussit localement avec et sans la préparation des dossiers ort-sys : le rouge historique lié aux liens symboliques du runner CI n’a pas été reproduit par ce build local ; la régression est couverte par des tests synthétiques. Mac Intel, Windows ARM64, installateurs et SmartScreen ne sont pas validés par cette reprise. Les candidats au code mort demandent une revue humaine ; voir `docs/AUDIT-REPORT.md` et `docs/windows-export.md`.
