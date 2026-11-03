# Construction et recette Linux J1

Prérequis : Rust stable, Node/npm, `cargo-tauri` v2, bibliothèques de développement
GTK3 et WebKitGTK 4.1, outils de paquetage Tauri. Depuis la racine du dépôt :

```bash
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_INCREMENTAL=0
./build-release.sh desktop
```

Le mode `desktop` construit aussi le CLI. Le hook Tauri construit et copie le
CLI dans `crates/code-explorer-desktop/binaries/code-explorer-<target>` avant
le paquetage `externalBin`. Les paquets et le CLI sont sous
`$CARGO_TARGET_DIR/release`. Les versions CLI, Tauri et interface sont 0.3.0.
Pour ne construire que DEB/RPM : `./build-release.sh desktop --bundles deb,rpm`.
Ce sont aussi les formats choisis par défaut sous Linux pour J1. AppImage peut
être demandé explicitement avec `--bundles appimage`, mais n'est pas validé ici
(`linuxdeploy` échoue sur l'hôte de recette).
Une construction directe `cargo tauri build --bundles deb,rpm` depuis le crate desktop utilise le
même hook, après `npm ci` dans son dossier `ui`.

### Construction Cargo directe en mode debug sur Linux

Le hook Tauri ne s'exécute pas avec `cargo build --workspace` : le sidecar
doit donc être préparé d'abord. Depuis une archive des sources et un répertoire
`target` vide, avec Rust et les bibliothèques système ci-dessus déjà installés :

```bash
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --locked --offline -p code-explorer-cli
triple=$(rustc -vV | sed -n 's/^host: //p')
mkdir -p crates/code-explorer-desktop/binaries
cp "$CARGO_TARGET_DIR/debug/code-explorer" "crates/code-explorer-desktop/binaries/code-explorer-$triple"
cargo build --locked --offline --workspace --features code-explorer-desktop/desktop-app
```

Le sidecar est un artefact local, à reconstruire depuis la même révision et à
ne pas commiter. Le mode hors ligne exige que les dépendances Cargo et les
binaires ONNX nécessaires soient déjà présents dans les caches utilisés. Cette
construction debug ne fabrique ni installateur ni paquet de distribution.

Le PDF J1 exige encore Node, Playwright et Chromium (B4, prévu pour J3) :

```bash
npm install -g playwright
npx playwright install chromium
python3 scripts/test-j1.py --cli "$CARGO_TARGET_DIR/release/code-explorer"
cargo test --release -p code-explorer-cli
cd crates/code-explorer-desktop/ui
npm run test:e2e
```

Sur l'hôte J1, les 113 tests de génération et les 7 tests d'intégration
Anthropic passent. La suite CLI globale rencontre un échec dans
`commands::doctor::tests::bulk_names_the_big_directory_the_index_would_swallow`
(fichier non modifié par J1) ; ne pas interpréter cette procédure comme une
preuve que la suite globale est verte. Les 22 e2e passent avec le site HTML
généré fourni à `CODE_EXPLORER_HTML_PATH`.

Le test Python de confidentialité utilise un dépôt .NET réel dont le chemin
peut être donné par `J1_DOTNET_FIXTURE`. Il en crée une copie temporaire sous
`_qa/` et la supprime à la fin. Les tests d'interface utilisent explicitement
le build Vite `e2e`; les données fictives sont absentes du build de production.
Pour les tests HTML, définir `CODE_EXPLORER_HTML_PATH` vers un site généré ;
autrement ces quatre tests sont marqués comme non exécutés.

L'enrichissement Claude utilise les instructions JSON du prompt, la validation
et l'insertion réelles du produit. Il n'envoie pas `response_format` via la
couche compatible OpenAI d'Anthropic ; le budget configuré est conservé entre
4096 et 64000 jetons, sans le plancher Gemini. Aucun appel distant n'est simulé
par le produit. `config test` envoie une petite page synthétique sans sources
client, puis exige une introduction effectivement insérée ; un échec sort 1.

Avec une configuration Anthropic et `ANTHROPIC_API_KEY` dans l'environnement :

```bash
python3 scripts/test-j1.py --cli "$CARGO_TARGET_DIR/release/code-explorer" --live
code-explorer generate docs --path /chemin/depot --enrich --enrich-profile fast
```

Le test réel est volontaire et peut être facturé par le fournisseur. En absence
de clé, `--live` indique explicitement qu'il n'a pas été exécuté.

Les noms des auteurs Git sont exclus des nouvelles documentations par défaut.
`generate docs --include-authors` les inclut volontairement (également disponible
pour HTML, PDF, DOCX et `all`). Cela ne constitue pas une anonymisation générale
des noms qui seraient déjà écrits dans le code ou les documents d'entrée.
