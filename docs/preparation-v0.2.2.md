# Préparation de la candidate 0.2.2

Cette préparation ne crée ni tag, ni publication. Les notes utilisateur sont
proposées dans le [changelog](../CHANGELOG.md).

## Contrôles reproductibles

```sh
python3 scripts/check-versions.py
python3 scripts/release-licenses.py --check
cargo build --locked -p code-explorer-cli
# Avant la suite workspace, fournir le sidecar Tauri de la plateforme.
# Sous Linux x86_64, pour les tests uniquement :
mkdir -p crates/code-explorer-desktop/binaries
cp target/debug/code-explorer crates/code-explorer-desktop/binaries/code-explorer-x86_64-unknown-linux-gnu
cargo test --workspace --locked --no-fail-fast
python3 -m unittest discover -s scripts -p 'test_*.py' -v
npm test --prefix chat-ui
npm run build --prefix chat-ui
npm run build --prefix crates/code-explorer-desktop/ui
npm run build --prefix nexus-brain
```

Le test serveur du chat demande une CLI construite : définir
`CODE_EXPLORER_TEST_BINARY` si elle n'est pas dans `target/debug/code-explorer`.
Les suites Playwright des deux interfaces se lancent avec `npm run test:e2e`
depuis leurs dossiers. Pour la documentation HTML, fournir
`CODE_EXPLORER_HTML_PATH` vers une documentation synthétique générée ; sans
ce prérequis quatre scénarios sont ignorés. Utiliser un écran virtuel privé.

Les quatre verrous npm et le verrou Cargo conservent les mêmes dépendances
tierces ; les versions racines passent à 0.2.2. Les empreintes d'entrée de
l'inventaire légal sont actualisées pour ces changements et le workflow.

## Confidentialité

Les deux captures Windows ont été inspectées visuellement ; elles montrent
uniquement la documentation synthétique. Le contrôle des fichiers PNG ne
trouve que les blocs IHDR, IDAT et IEND, sans métadonnée textuelle.

Le scan gitleaks de l'arbre exporté ne détecte aucune fuite. Le scan historique
`v0.2.1..HEAD` signale une clé explicitement factice dans la fonction de test
`secret_config`, au commit `965734ce8ff1b4af90574e7f43d663a0c39b6669` dans
`crates/code-explorer-mcp/src/llm_config.rs:290`. Ce signalement est conservé
sans ajout d'exemption et sans réécriture de l'historique.

Le contrôle intégral inclut les différences de fusion. Depuis la reprise du
18 novembre, lancer `gitleaks git --log-opts="--full-history -m HEAD" --redact`
et comparer le nombre de commits à `git rev-list --count HEAD`. Le scan brut
a retrouvé au commit racine `01c55107` deux exemples synthétiques sur la même
ligne du prédicat `is_allowed_fixture`, dans `tests/secret_scan.rs` (ligne 147).
Le fichier `.gitleaksignore` décrit cette unique empreinte historique. La même
ligne scannée dans un fichier neuf déclenche toujours la règle `generic-api-key`.

La politique privée de `scripts/check-publication.py` reste externe au dépôt ;
le contrôle IP seul ne remplace pas cette politique ni la relecture des images.
Les limites Windows, ARM64 et SmartScreen figurent dans le changelog.

## Résultats Linux du 16 novembre 2026

- Workspace Rust : 1 723 réussis, aucun échec, 7 ignorés (deux mesures de temps,
  quatre appels API réels et un vrai modèle d'embeddings).
- Découverte Python : 53 tests, aucun échec, 7 ignorés ; les 35 tests de licences
  et d'archives passent également après la dernière modification du workflow.
- Chat : 189 tests réussis au rejeu final, comme sur les sources de la base.
  Un passage sous charge avait produit quatre exceptions asynchrones
  `ReferenceError: window is not defined`, après les tests de `LlmStatus` et
  `SystemDiagnostics`. Les sources et tests du chat sont identiques à la base ;
  cette intermittence reste signalée, sans masquer les erreurs de Vitest.
- Builds des trois interfaces, lints chat/desktop, format Rust et cinq tests
  Mermaid réussis. Les installations npm signalent 9 avis modérés dans le chat
  et 7 dans le desktop ; aucun dans Nexus. Aucun verrou tiers n'a été modifié.
- Navigateur : 22 scénarios desktop et 2 Nexus réussis ; les quatre scénarios
  HTML ont aussi été rejoués sur la documentation générée par la CLI 0.2.2.
  Cela ne constitue pas une validation de la fenêtre native Tauri.

Un premier lancement du workspace avait échoué avant les tests faute de sidecar
Tauri ; le rejeu utilise la CLI réellement construite, sans binaire factice.

## Archive Linux x86_64

La candidate `code-explorer-v0.2.2-linux-x86_64.tar.gz` a été construite avec
Rust 1.95.0 via `scripts/build-release.py`, puis préparée et empaquetée par les
scripts officiels. SHA-256 :

```text
98ffd0a5d260dc125816d290a39066e17f96f8520769158bfa4f3798d33d4cc7
```

L'archive contient l'exécutable et les quatre documents légaux. Le contrôle de
version du binaire préparé passe ; les essais CLI et MCP de
`scripts/publication-smoke.py` passent sur l'exécutable extrait de l'archive.
525 chemins diagnostics natifs ont été remappés avant le contrôle du binaire.

**Compatibilité :** cette construction Linux x86_64 requiert GLIBC 2.39 et
GLIBCXX 3.4.30. Elle a été exercée sur Ubuntu avec GLIBC 2.39 ; ce n'est pas une
archive pour les distributions Linux plus anciennes. Aucun installateur natif
ni signature de distribution n'a été produit ici.

Reproduction, avec un HOME de construction isolé et le toolchain disponible :

```sh
python3 scripts/build-release.py --target x86_64-unknown-linux-gnu --path-policy target/release-paths.json
python3 scripts/prepare-release-binary.py --binary target/x86_64-unknown-linux-gnu/release/code-explorer --output target/x86_64-unknown-linux-gnu/release/code-explorer-portable --path-policy target/release-paths.json
python3 scripts/check-versions.py --binary target/x86_64-unknown-linux-gnu/release/code-explorer-portable
python3 scripts/package-release.py --binary target/x86_64-unknown-linux-gnu/release/code-explorer-portable --output code-explorer-v0.2.2-linux-x86_64.tar.gz --path-policy target/release-paths.json
sha256sum code-explorer-v0.2.2-linux-x86_64.tar.gz
```

Le paquet est créé en mode exclusif : choisir une nouvelle sortie pour un rejeu.
