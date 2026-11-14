# Licences des paquets CLI

Ce document accompagne `LICENSE`, `THIRD-PARTY-NOTICES` et
`licenses/inventory.json`. Il décrit les dépendances de la CLI construite sans
option supplémentaire par `.github/workflows/release.yml`, pour Linux x64,
Windows x64 et macOS ARM64.

## Inventaire reproductible

`scripts/release-licenses.py` est l'équivalent versionné d'un inventaire
`cargo about` pour ce périmètre. Il utilise `cargo metadata --locked --offline`
et, **pour chaque cible**, `cargo tree --locked --offline -p code-explorer-cli
--target <cible> --edges normal,build --prefix none --format '{p}'`.
Les dépendances de test sont exclues. Les outils de compilation et macros sont
conservés par prudence ; l'inventaire est un surensemble de ce que l'édition
des liens conserve effectivement. Ce n'est pas une liste aveugle de Cargo.lock
ni une prétention de désassembler trois binaires natifs.

La fermeture des dépendances d'exécution de **Mermaid 12.3.0** vient du verrou
`crates/code-explorer-desktop/ui/package-lock.json`. Le build Rust lit pourtant
le bundle déjà versionné dans `crates/code-explorer-output/assets/mermaid` :
le hash de ce bundle fait donc aussi partie des entrées surveillées. Ce bundle
est embarqué en entier dans le binaire, y compris elkjs ; les notices de toute
la fermeture verrouillée sont conservées par prudence.
Les archives npm sont vérifiées avec leur `integrity`, sans installation ni
exécution de script. Le verrou `export-runtime/package-lock.json` apporte les
notices de Playwright et playwright-core 1.59.1, et de l'option fsevents pour
macOS, même si ce dernier n'est pas installé sur Windows.

Les textes de licence, copyright et NOTICE sont conservés intégralement dans
`THIRD-PARTY-NOTICES`, dédupliqués par SHA-256. Les sous-répertoires natifs des
crates sont parcourus aussi : ring/BoringSSL, Oniguruma et les composants
vendus avec les crates ne disparaissent pas derrière la licence du wrapper.
Seuls le BOM UTF-8, les fins de ligne et les espaces de fin de ligne sont
normalisés ; les textes et attributions ne sont pas réécrits.
Quand le paquet Cargo omet sa licence (notamment plusieurs grammaires
tree-sitter), le texte est récupéré dans le dépôt amont à la révision de
`.cargo_vcs_info.json`, depuis `path_in_vcs` puis ses parents, jamais à la tête courante.
Une sous-licence, par exemple `tree-sitter/src/unicode/LICENSE`, ne remplace
pas la licence propre du paquet à sa racine ; `license_file` explicite est
aussi pris en compte. Les liens exacts sont dans
l'inventaire. Pour khroma 2.1.0, le manifeste omet la licence ; le fichier
`package/license` déclare MIT et justifie l'exception explicite du générateur.
Le paquet tree-sitter-swift 0.7.1 omet aussi LICENSE et marque sa source
`dirty` : le texte MIT récupéré à sa révision déclarée est joint, mais la
correspondance avec cette source modifiée reste signalée à la relecture.
La collecte conserve aussi les pluriels LICENSES/NOTICES, ThirdPartyNotices,
THIRD-PARTY/THIRD_PARTY et UNLICENSE, notamment les attributions des composants
internes de Playwright/playwright-core et de tinyexec. Pour npm, une notice
de sous-composant ne dispense pas d'une licence propre à la racine du paquet ;
si celle-ci manque, la génération s'arrête pour examen.

ONNX Runtime est un second niveau de dépendance : `ort-sys 2.0.0-rc.12`
télécharge par défaut les archives CPU **1.24.2** depuis sa table `dist.txt`.
Les trois téléchargements sont vérifiés par le SHA-256 de cette table ;
l'inventaire donne aussi les fichiers natifs et leurs empreintes. La licence
Microsoft et son `ThirdPartyNotices.txt` de la même version sont joints.
Cette notice couvre plusieurs variantes (dont Eigen sous MPL-2.0 et des
composants optionnels) ; elle ne prouve pas à elle seule la composition de
chaque bibliothèque statique pyke. Ce point reste signalé `review_required`.
La sélection MIT de ces entrées concerne ONNX Runtime lui-même, et ne
relicencie pas ses dépendances.

Pour reproduire, utiliser Python **3.11+**, Cargo/Rust avec les dépendances
verrouillées disponibles dans un CARGO_HOME isolé, et un accès réseau pour les
textes/amonts et les paquets npm. Les tests du workflow requièrent PyYAML
6.0.1 (`python3 -m pip install PyYAML==6.0.1`). Aucun build n'est nécessaire :

```sh
python3 scripts/release-licenses.py --generate --cache _qa/license-cache
python3 scripts/release-licenses.py --check
python3 -m unittest discover -s scripts -p 'test_release_licen*.py' -v
```

`--check` est hors ligne. Il refuse une modification des manifestes, verrous,
licences propres au produit, du bundle, du générateur, ou du workflow de
release sans régénération. Il contrôle les sélections et l'intégrité des
notices : chaque bloc non vide est rehaché sur sa propre clé SHA-256, et
chaque référence doit pointer vers un bloc présent. Les composants Cargo,
avec leurs empreintes, et les exclusions explicites de
`licenses/cargo-excluded.json` doivent partitionner exactement les paquets
externes de Cargo.lock. Les exclusions représentent les paquets hors de la
fermeture CLI normale/build établie à la génération ; leur modification
fait partie des entrées surveillées. Pour npm, les deux fermetures verrouillées
(Mermaid et Playwright, dépendances optionnelles comprises) sont recalculées
et comparées intégralement (identités, URL et intégrités). Les trois entrées
ONNX doivent être présentes. Ce contrôle de fraîcheur ne remplace pas une nouvelle revue des
licences quand les dépendances changent. Une construction avec d'autres
features, un Mermaid de remplacement ou un ORT fourni via l'environnement
demande son propre inventaire et sa recette.
Les empreintes des entrées textuelles normalisent CRLF en LF pour les
extractions Git Windows ; celles des téléchargements et payloads portent
toujours sur leurs octets bruts.

## Choix non GPL et obligations conservées

Décision du 14 novembre 2026 : les licences **EPL-2.0** (elkjs dans le bundle
Mermaid) et **MPL-2.0** (colored dans la CLI Rust) sont acceptées dans le
produit. Leurs notices sont jointes aux archives ; les sources correspondantes
des composants couverts EPL/MPL, avec les modifications éventuelles, doivent
être disponibles pour les destinataires selon les termes de ces licences.

| Composant ou expression | Choix appliqué | À conserver / fournir |
|---|---|---|
| `MIT OR Apache-2.0` et anciennes variantes avec `/` | MIT | Copyright, autorisation et exclusion de garantie intégralement. |
| `MIT AND …` ou autre conjonction | Toutes les branches `AND` | Les obligations s'additionnent ; aucune branche n'est perdue. |
| DOMPurify 3.4.17 : `MPL-2.0 OR Apache-2.0` | Apache-2.0 | Licence, attributions et notices ; signaler d'éventuelles modifications. |
| elkjs 0.12.1 : `EPL-2.0 OR GPL-3.0-or-later` | **EPL-2.0**, sans recours à la licence secondaire GPL | Notice EPL et disponibilité des sources couvertes, y compris modifications éventuelles. |
| colored 3.1.1 | MPL-2.0 | Notice et disponibilité des sources des fichiers couverts, y compris modifications éventuelles. |
| ring : `Apache-2.0 AND ISC` | Apache-2.0 **et** ISC | Textes et attributions de ring et du code natif embarqué. |
| Mermaid, Lodash/Underscore, Cytoscape et autres composants MIT | MIT | Textes et copyrights originaux, y compris les commentaires de licence anciens du bundle. |

La source exacte des crates est accessible par les URL de téléchargement
crates.io de l'inventaire. Les archives npm, avec leurs URL et empreintes,
restent accessibles au même endroit. Pour les sources Java de l'algorithme
ELK et les scripts de génération d'elkjs, conserver aussi le projet amont
[elkjs 0.12.1, révision publiée](https://github.com/kieler/elkjs/tree/624ae90aa37110033a8af59c5ccbb292708b4317) et sa correspondance
avec [Eclipse ELK](https://github.com/eclipse-elk/elk). Avant distribution,
la recette doit vérifier et archiver les sources correspondantes couvertes
EPL/MPL ; une URL tierce n'est pas une promesse de disponibilité indéfinie.
Les sources de ces composants tiers ne sont pas modifiées. La préparation
du binaire remappe uniquement les noms de sources diagnostics ONNX décrits
ci-dessous.

Références des obligations : [Apache-2.0, article 4](https://www.apache.org/licenses/LICENSE-2.0),
[MPL-2.0, distribution des formes exécutables](https://www.mozilla.org/en-US/MPL/2.0/FAQ/),
[EPL-2.0, distribution et licence secondaire](https://www.eclipse.org/legal/epl-2.0/faq/).
Les textes complets joints priment sur ce résumé.

Le parseur refuse les expressions mal formées et les licences sans branche
autorisée. Il n'accepte aucune GPL ni LGPL dans la fermeture Rust/npm.
La présence du mot GPL dans une alternative non choisie, dans la licence
BSL ou dans le texte MPL n'est pas une sélection de GPL.

## Paquets et compléments Windows

Le profil release utilise les règles stables `--remap-path-prefix` de
`.cargo/config.toml` (également appliquées aux autres profils) pour neutraliser
les racines utilisateur Linux/macOS/Windows et les chemins de travail locaux.
Ne pas remplacer ces règles par des `RUSTFLAGS` personnels lors du build.
Les deux assembleurs refusent un binaire contenant `/home/` ou un chemin
Windows sous `C:\Users\` (y compris les variantes de casse et de séparateur).
Le contrôle porte sur les octets du binaire avant la création de l'archive.
Les archives natives ONNX précompilées contiennent également des noms de
sources sous `/home/runner/work/ort-artifacts/ort-artifacts/onnxruntime/`.
`scripts/prepare-release-binary.py` remplace ce seul préfixe de noms de sources
C++ terminés par NUL par `/build/agent/work/ort-artifacts/ort-artifacts/onnxruntime/`,
de même longueur. Cette adaptation des diagnostics conserve les offsets et la
taille du binaire ; elle ne change pas le code des composants. Le binaire
compilé est conservé, un nouveau fichier est créé exclusivement et tout autre
chemin personnel provoque un refus. La préparation précède l'assemblage,
les empreintes et l'attestation ; elle ne doit pas être appliquée après signature.

Les trois archives CLI de release incluent la licence racine, les notices,
l'inventaire et ce document. Les commandes d'assemblage, sans publication :

```sh
cargo build --locked --release -p code-explorer-cli
python3 scripts/prepare-release-binary.py --binary target/release/code-explorer --output target/release/code-explorer-portable
python3 scripts/package-release.py --binary target/release/code-explorer-portable --output candidate.tar.gz
# Windows : préparer code-explorer.exe vers code-explorer-portable avant :
python3 scripts/package-windows-export.py --binary target/release/code-explorer-portable --output candidate.zip
```

Le workflow configure Python 3.11 avec `actions/setup-python@v5` avant les
commandes Python, invoquées uniformément par `python` sur les trois OS.
Dans les TAR, les propriétaires sont neutralisés (`uid=gid=0`, noms vides,
en-têtes PAX locaux supprimés), l'exécutable est en 0755 et les quatre documents
en 0644, indépendamment des permissions des fichiers de départ. Les dates TAR
et gzip sont fixées à zéro ; gzip n'embarque aucun nom de fichier source.
Les dates ZIP sont fixées au 1er janvier 1980 et ses modes sont normalisés
(0755 pour les exécutables/scripts Windows, 0644 pour les autres fichiers).
À octets d'entrée et versions Python/zlib identiques, les archives sont
reproductibles, indépendamment des dates, permissions et noms de sortie.

Les DLL voisines de l'exécutable et le runtime Windows optionnel contiennent
des composants que les verrous Rust/npm ne décrivent pas complètement
(Chromium, FFmpeg, dépendances système, etc.). L'assembleur exige désormais
`--extra-licenses <manifeste.json>` avant de les joindre. Le préparateur doit
relire la licence et les obligations de chaque composant ; il n'y a pas de
case d'approbation automatique inventée par ce lot. Format du manifeste :

```json
{
  "schema": 1,
  "files": {
    "example.dll": {
      "sha256": "EMPREINTE_DES_OCTETS_REELLEMENT_JOINTS",
      "license": "MIT",
      "notice": "TEXTE_COMPLET_ET_COPYRIGHT_DU_COMPOSANT"
    }
  }
}
```

Les clés sont exactement les noms dans le ZIP : `example.dll` ou
`export-runtime/node_modules/...`, `export-runtime/browsers/...`. Tous les
fichiers supplémentaires doivent apparaître, avec leur empreinte et leur
notice. Le manifeste et les notices complémentaires sont joints au paquet.
Une licence LGPL n'est acceptée par cette voie que pour un `.dll`, `.so`,
`.dylib` ou `.exe` distinct, avec la notice jointe et un objet
`separate_library` de la forme suivante :

```json
{
  "file": "example.dll",
  "source": {
    "url": "https://example.org/corresponding-source.tar.gz",
    "sha256": "EMPREINTE_SHA256_HEXADECIMALE_DES_SOURCES"
  },
  "replacement": "Remplacer la DLL adjacente puis relancer le programme."
}
```

`file` doit correspondre à la clé du manifeste ; l'URL des sources doit être
HTTPS, son empreinte doit avoir 64 chiffres hexadécimaux et la procédure de
remplacement doit être renseignée. Les chaînes et booléens seuls sont refusés.
Ces déclarations structurées exigent une vérification réelle du préparateur :
le contrôle ne télécharge pas les sources et ne prouve pas leur correspondance,
ni le remplacement/reliaison effectif, ni les autres obligations LGPL. Une bibliothèque LGPL liée statiquement n'est pas autorisée par
cette règle. Aucun runtime Chromium préparé n'a été qualifié par ce lot.
Node.js et le navigateur téléchargé par `install-export.cmd` ne sont pas
contenus dans l'archive CLI de base ; les notices livrées par leur propre
distribution doivent être conservées après installation.

Les installateurs **desktop**, **NexusBrain**, le kit USB avec chat et leurs
frontends sont des livrables distincts ; cet inventaire CLI ne les couvre pas.
Leurs configurations ne sont pas modifiées pour faire passer les notices CLI
pour un inventaire complet de ces applications. Ils demandent un inventaire
Rust/npm/native propre avant toute livraison.
