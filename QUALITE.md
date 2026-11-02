# Qualification du moteur et de la CLI

La passe qualité du 2 novembre 2026, livrée dans `94ac6f8fd90927c6a942a8323327cb5a7ef2fc9f`, corrige les chemins d’indexation invalides et les recherches vides CLI/MCP. Le code corrigé appartient à `4045b86`.

Régressions reproductibles, depuis les sources :

```bash
cargo test --locked -p code-explorer-cli --test first_hour_inputs
cargo test --locked -p code-explorer-mcp --lib query_rejects_blank_text_before_resolving_a_repository
cargo test --locked --workspace --exclude code-explorer-desktop --no-fail-fast
```

Ces tests utilisent le profil test Cargo par défaut, sans `--release`. Les tests de génération DOCX demandent aussi Node, Playwright et un Chromium utilisable avec son sandbox.

La qualification Linux du moteur ne certifie pas les interfaces Tauri/React, les installateurs, Windows ou macOS. Les tests ignorés concernant des API et modèles réels demandent une recette séparée. Voir [la recette à froid](docs/BUILDING-COLD.md) et [le plan de publication](PLAN-PUBLICATION.md) pour la candidate courante.
