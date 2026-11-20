# Construction à froid de la CLI

Cette procédure prépare un exécutable local depuis un arbre Git identifié.
Elle ne signe, ne distribue et ne publie rien. Ne jamais compiler dans la cible
`target/release` d’un dépôt dont le binaire sert déjà à des processus.

## Prérequis

Rust ≥ 1.88, Cargo, une chaîne C/C++, Git, Python 3 et les dépendances système
exigées par les bibliothèques natives. La CI décrit les plateformes prises en charge.
Le paquet Mermaid embarqué est versionné dans les sources ; Node/npm ne sont
pas requis pour compiler la CLI de base. Le rendu DOCX/PDF avec diagrammes
demande Node, Playwright et Chromium. Pour PowerShell, suivre le
[parcours Windows](../INSTALLATION.md#windows--construire-la-cli-depuis-les-sources).
Les fonctions utilisant un modèle ou une API ne sont pas requises pour le parcours local.

## Sources et cible isolées

Depuis le dépôt fourni, avec un arbre de travail propre :

```bash
git diff --exit-code
git diff --cached --exit-code
revision=$(git rev-parse HEAD)
bac="$PWD/_qa/cold-$revision"
test ! -e "$bac" || exit 1
mkdir -p "$bac/source" "$bac/home" "$bac/tmp"
git archive "$revision" | tar -x -C "$bac/source"
printf '%s\n' "$revision" > "$bac/revision.txt"
cd "$bac/source"
# La cible n'existe pas encore. Conserver les chemins de caches/toolchains
# explicitement choisis avant de passer au HOME de test.
env HOME="$bac/home" TMPDIR="$bac/tmp" \
  CARGO_HOME="${CARGO_HOME:?indiquer un cache Cargo}" \
  RUSTUP_HOME="${RUSTUP_HOME:?indiquer les toolchains Rust}" \
  RUSTUP_TOOLCHAIN=1.95.0 CARGO_TARGET_DIR="$bac/target" CARGO_INCREMENTAL=0 \
  cargo build --locked --release -p code-explorer-cli
sha256sum "$bac/target/release/code-explorer"
"$bac/target/release/code-explorer" --version
python3 scripts/publication-smoke.py \
  --binary "$bac/target/release/code-explorer" --output "$bac/smoke.json"
```

Le `HOME` et la cible sont isolés. Le cache Cargo existant n’est pas une preuve de
construction sans réseau depuis une machine vide. Ajouter `--offline` seulement si
les dépendances et le cache ONNX sont présents ; `ORT_CACHE_DIR` peut les désigner.
La toolchain 1.95.0 est celle des essais de cette candidate, pas le minimum annoncé.
Pour la preuve MSRV, rejouer séparément avec 1.88.0 et une cible neuve.

## Vérifier le moteur

Depuis les sources de travail et une cible de test distincte :

```bash
cargo fmt --all -- --check
cargo test --locked --workspace --no-fail-fast
python3 -m unittest discover -s scripts -p 'test_*.py'
node --test crates/code-explorer-output/tests/render-mermaid.test.cjs
```

Les tests CLI Git créent leur propre dépôt ; une archive de sources suffit.
Les tests de bibliothèque desktop n’exigent aucun sidecar. Pour le rendu, utiliser un écran
Xvfb privé si nécessaire et conserver le sandbox Chromium. Les tests ignorés
ne sont pas des succès. Consigner le profil, la toolchain et les dépendances externes.

Sous Windows, lancer Python avec `-X utf8` (ou `$env:PYTHONUTF8 = '1'`) pour
que les fixtures textuelles soient écrites en UTF-8. Les gardes de banc utilisant
`pwd` et `/dev/shm` sont explicitement ignorées sur Windows. Si les dossiers
temporaires sont placés dans un dépôt Git déjà indexé, leurs tests de « dépôt
absent » peuvent hériter du Git ou de l'index parent : utiliser une racine de test
sans index et borner la découverte Git avec `GIT_CEILING_DIRECTORIES`.

## Desktop et distribution

Le desktop Tauri utilise un sidecar CLI. Construire la CLI, puis copier le
binaire dans `crates/code-explorer-desktop/binaries/code-explorer-<target>`
(`.exe` sous Windows), où `<target>` est le triplet Rust de la plateforme,
avant `cargo build -p code-explorer-desktop --features desktop-app`. Tauri
active automatiquement cette fonctionnalité ; les tests de bibliothèque du
workspace n'exigent pas ce sidecar. Ne jamais commiter ce binaire généré.
Le workflow de release crée les archives et leurs sommes. La signature, le tag et
la publication appartiennent au responsable de la release.

Avant de retirer le bac, conserver la révision, les empreintes, les commandes,
les journaux et les résultats JSON. Ne conserver aucune copie de source dans
les livrables. Arrêter uniquement les processus démarrés par cette recette.
