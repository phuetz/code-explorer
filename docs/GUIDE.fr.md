# Code Explorer : guide complet

Version 0.2.4 · [English](GUIDE.md) · [Guide d’installation](../INSTALLATION.md) · [Site français](index.fr.html)

Code Explorer construit une carte locale d’un dépôt : fichiers, symboles, imports,
appels et héritage. Sa CLI et son serveur MCP permettent de chercher une définition,
retrouver ses appelants et estimer les conséquences d’une modification, avec les
chemins et lignes à vérifier dans les sources.

Pour l’essayer en cinq minutes avec un binaire déjà construit, suivre la
[démonstration à deux fichiers](#une-démonstration-reproductible) : `analyze`
crée l’index, `query` retrouve une fonction et `impact` montre son appelant.
Le [parcours automatisé](../scripts/publication-smoke.py) vérifie ces résultats et
les réponses MCP ; il ne demande ni compte ni clé API. La compilation et le
téléchargement des dépendances sont hors de ces cinq minutes.

![Du dépôt aux réponses vérifiables](architecture.svg)

Le moteur est écrit en Rust et utilise tree-sitter. L’indexation, la recherche
lexicale et l’analyse d’impact fonctionnent sans clé API. Les fonctions LLM,
les embeddings et certains rendus demandent des dépendances ou services supplémentaires.
Un graphe statique reste une approximation : les appels dynamiques et les relations
non résolues doivent être vérifiés dans le code.

## Langages pris en charge

Bash (`.sh`, `.bash`), Scala (`.scala`, `.sc`) et SQL (`.sql`) sont activés par défaut via les options Cargo indépendantes `bash`, `scala` et `sql` de `code-explorer-ingest`. Les appels de ces trois langages ne sont résolus qu’à l’intérieur d’un même fichier. En Scala, les appels avec receveur sont laissés sans cible, et un appel situé dans une classe dont un parent n’est pas défini une seule fois dans le fichier (type de bibliothèque, classe anonyme d’un type externe) reste sans arête. En SQL, chaque instruction est analysée séparément. Une fonction sans clause `RETURNS` (paramètres `OUT`) n’est pas indexée ; les appels d’un corps que la grammaire ne comprend pas, notamment dans les blocs PL/pgSQL `IF`, sont perdus ; un appel hors fonction dans une instruction en erreur est ignoré. Un appel qualifié exige une définition avec le même schéma ; un appel sans schéma ne vise qu’une définition unique sans schéma ou dans `public`, sans lecture de `search_path`. Les procédures, les tables à nom qualifié, le `DELIMITER` de MySQL et les dialectes tels que T-SQL restent hors de la couverture vérifiée. Sur le corpus de régression PL/pgSQL de PostgreSQL 17, 223 des 229 `CREATE FUNCTION` sont indexés.

HCL/Terraform (`.tf`, `.tfvars`, `.hcl`) est activé par défaut via l’option Cargo `hcl`. Les blocs statiques de premier niveau, dont les ressources, sources de données, modules, variables, sorties et valeurs `locals`, sont indexés ; les blocs imbriqués ne deviennent pas des ressources. Les affectations isolées dans les fichiers `.tfvars` ne sont pas encore des symboles. Les références et dépendances Terraform ne sont ni évaluées ni reliées.

Rattle (`.rt`) réutilise l’analyseur et les requêtes tree-sitter Rust sans nouvelle dépendance, après un prétraitement qui remplace la syntaxe propre à Rattle par des espaces, à longueur d’octets et numéros de lignes conservés : clauses de contrat (`requires`, `ensures`, `ghost`, `total_if`, `panics_only_if`, `canceled`, `always`, `spec`, `for "..."`), closures à contrats avec ou sans `-> RetType`, blocs `async` à clauses, imports `ghost { ... };`, déclarations et champs invariants `ghost`, `impl ... as Nom`, `pub impl`, `asm fn`, `final fn`, `safe fn`/`safe static`, blocs `unsafe extern { ... }` et types étrangers `pub type Nom;`, modificateurs `pin` (champs nommés ou de tuple, receveurs et paramètres `&pin mut`/`&pin const`/`pin self`/`pin mut self`, motifs `ref pin const`/`ref pin mut`, retours `&pin`, `let pin`), `<level l>` et `logic l` sur les fonctions, traits, structs, enums, unions, alias de type et `impl`, bornes de niveau dans `where` (y compris `l >= { m + 1 }`), `Fn<m>(...)`/`fn<m>(...)`, `do { ... } finally { ... }`, arguments génériques négatifs `::<-N>`, `derive()` vide dans `macro_rules!` et intérieur de `prove! { ... }`. Les contrats extraits et les déclarations `ghost` deviennent des nœuds `Annotation`, recherchables par `query` avec un extrait contrôlé par hachage. Une arête `DECORATES` relie chaque annotation dont le propriétaire est résolu, y compris vers le nœud `Trait` pour les signatures de méthodes sans corps. Les fermetures et les blocs `async` à contrats ont leur propre nœud `CodeElement`, identifié par sa position dans l’arbre syntaxique. Les appels internes aux méthodes `impl` partent de la méthode (`Type.méthode`), et `context --with-source` restitue le source `.rt` d’origine avec ses contrats. La coloration desktop réutilise la grammaire Shiki Rust pour `.rt`/`rattle`. Seule l’extension `.rt` en minuscules est reconnue, comme par le compilateur Rattle : un fichier `.RT` ou `.Rt` n’est pas indexé. Les fichiers `.rs` restent traités comme Rust.

Mesure du 20 décembre 2026 sur la copie du dépôt public de Rattle (commit `3237c149`). Sur 7 643 fichiers `.rt` réguliers, `tree-sitter-rust` 0.23.3 en lit 3 613 sans erreur avant prétraitement et 7 632 après (29 `ERROR` et 1 `MISSING`). Le prétraitement extrait 80 137 contrats et déclarations `ghost`, dont 461 clauses de fermeture ou de bloc `async`. Le parcours du corpus compte 359 liens symboliques séparément.

| Racine de `analyze --skip-git` | Fichiers `.rt` | Nœuds `Annotation` `.rt` | Appels `.rt` entre fichiers | `IMPORTS` depuis les fichiers `.rt` |
|---|---:|---:|---:|---:|
| Sous-arborescence `rattle/` | 7 509 | 79 700 | 36 638 | 24 109 |
| Racine du dépôt `rattle-main/` (avec `rattle/`, `antt/` et `x86-model/`) | 7 509 | 79 700 | 36 415 | 23 892 |

Les 134 autres fichiers `.rt`, exclus par défaut sous `build/` ou `target/`, portent 437 contrats et `ghost`, dont 12 des nouvelles clauses d’expression. `--include build --include target` réintègre ces dossiers. Les deux index contiennent 447 clauses de fermeture et 2 clauses de bloc `async` reliées par `DECORATES` à leurs expressions.

### Limites observées sur le corpus Rattle

- 11 fichiers gardent une erreur d’analyse. 7 sont des fixtures d’erreur volontaires du dépôt : `tests/errors/impl_trait/headers.rt`, `tests/errors/impl_trait/repeated.rt`, `tests/errors/modules/swallowed_macro.rt`, `tests/errors/syntax.rt`, `tests/errors/tests/swallowed.rt`, `tests/errors/tests/unread_text.rt` et `tests/language/errors/macro_contracts.rt`. 4 sont du Rust valide que `tree-sitter-rust` 0.23.3 ne sait pas lire : une variable nommée `raw` juste après `&` (`compiler/antt/src/module.rt`, `compiler/antt/src/send.rt`), un motif à champs numérotés `{ 1: 0, .. }` (`tests/language/patterns/numbered_fields/main.rt`) et une plage préfixe `..=expr` (`tests/language/plain_drops/shown.rt`). Autour de chaque erreur, des symboles peuvent manquer ou être mal rattachés.
- Les contrats des gabarits `macro_rules!` restent hors index, comme les fonctions que leur expansion produit. Le relevé lexical des corps entre accolades, après masquage des commentaires et des chaînes, donne 888 occurrences distinctes (646 formes de clause et 242 `ghost <ident>`). La comparaison des TSV historiques lors de l’arrêt de l’extraction dans les gabarits donne 814 entrées retirées (`80 490 → 79 676`).
- Sous `rattle/`, 781 des 79 700 nœuds `Annotation` restent sans `DECORATES` et sont reliés au fichier par `DEFINES`. Ce total regroupe 284 clauses de fonctions sans corps et 3 `ghost` en blocs `extern`, 121 clauses de fonctions sans corps d’un `impl` (même si le type est défini dans le fichier), 367 `ghost` d’`impl` dont le propriétaire reste non résolu parmi les types et traits du fichier, et 6 annotations de fixtures d’erreur. Les 29 `ghost` sur alias locaux de la mesure sont reliés à leur `TypeAlias`. Pour un `impl`, la résolution d’alias couvre les noms simples ou préfixés par `self::` avec une déclaration non ambiguë dans le même bloc.
- Les fonctions sans corps (signatures de trait, déclarations `extern`, fonctions sans corps d’un `impl`) ne créent pas de nœud `Function`, comme en Rust.
- Les marqueurs `level`, `logic`, `pin`, `safe`, `final`, `asm` et le nom de `impl ... as Nom` sont effacés avant l’analyse : aucun nœud ni propriété ne les représente.
- Les expressions AnTT des contrats et de `prove! { ... }` restent hors de l’analyse des appels et des références. Une `Annotation` de clause conserve un extrait condensé de 512 caractères au maximum dans sa description. Le prétraitement efface le contenu de `prove! { ... }`.
- Les fichiers de spécifications et preuves AnTT (`.antt`) ne sont pas indexés.

La mesure historique ci-dessous porte sur quatorze langages analysés par tree-sitter : Python, JavaScript, TypeScript
(et TSX), Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby, Swift et Razor
(`.cshtml`, `.razor`). Mesure du 22 novembre 2026 sur des dépôts de deux fichiers
(une fonction définie dans l’un, appelée depuis l’autre), binaire Linux de cette
version :

| Ce qui est vérifié | Langages |
|---|---|
| Définition indexée et appel résolu vers le bon fichier | les 14 sauf Razor : 13 |
| `impact` retrouve l’appelant | les mêmes 13 (C et C++ : préciser l’identifiant, déclaration et définition portant le même nom) |
| Lien d’import fichier → fichier | Python, JavaScript, TypeScript, Java, Rust, C, C++, Ruby |
| Lien d’import fichier → fichier via un espace de noms PSR-4 | PHP |
| Imports par paquet ou espace de noms (sans lien fichier → fichier) | Kotlin, Go, C#, Swift : l’appel reste résolu |

Pour Java, `impact` peut relier un appel à la classe courante, à une classe englobante ou à un supertype indexé, y compris dans une lambda, une classe anonyme, un record ou un enum. Il reconnaît aussi les appels sur une classe du même paquet ou importée explicitement, sur un paramètre, une variable locale ou un champ de type déclaré, ainsi que les imports statiques explicites. Une méthode privée, une méthode statique d’interface ou une méthode de visibilité de paquet vue depuis un autre paquet ne se transmet pas à la sous-classe. Un import statique explicite de même nom peut alors s’appliquer.

Le résolveur compare les types de paramètres après effacement dans le contexte de chaque déclaration. Pour les tableaux, il lit le type d’élément et le nombre de dimensions dans l’arbre syntaxique. `int... parts`, `int @Mark ... parts`, `int @Mark [] parts`, `int /* commentaire */ [] parts` et `int parts[]` désignent tous un paramètre `int[]`. Une annotation avant les points de suspension conserve l’arité variable. Lorsque la classe de `checkout` hérite de la méthode concrète `Grand.cost` et d’une méthode par défaut `Discount.cost` de même signature, son appel non qualifié `cost(new int[]{3})` relie `checkout` à `Grand.cost`. Un rang de tableau différent ou deux types `Arg` de paquets différents donnent des surcharges distinctes. Face à une méthode de superclasse abstraite et à une méthode par défaut de même signature, le résolveur s’abstient. Il tient aussi compte de la visibilité des types membres hérités pour identifier les paramètres. Si la liste de paramètres d’une méthode reste illisible, le résolveur s’abstient de choisir une déclaration concurrente de ce nom.

Pour un appel non qualifié ou sur `this`, une cible peut rester candidate à la confiance 0,5 quand un supertype extérieur au dépôt pourrait déclarer une autre méthode ou changer le sens d’un type de paramètre. Les cibles de méthode établies par ce résolveur portent la confiance 0,85.

Limites connues pour Java :

- les surcharges d’un même fichier forment un seul nœud : `impact` sur l’une compte les appelants de toutes ; si plusieurs types du fichier déclarent ce nom, le résolveur s’abstient ;
- le résolveur s’abstient quand plusieurs fichiers restent compatibles avec le nom, l’arité et la forme de l’appel après examen des redéfinitions ;
- la redéfinition d’une méthode d’une superclasse générique après substitution de son argument de type n’est pas reconnue : avec `class App extends Base<String>`, `total(String)` redéfinit `total(T)` pour javac, mais Code Explorer y voit deux surcharges et l’appel `total("article")` reste sans arête ;
- aucune arête n’est créée pour un receveur `var`, `new X().m()`, un appel chaîné (`get().m()`), un receveur de type générique, une variable de motif, de `catch` ou de ressource, un paramètre de lambda, un accesseur implicite de record, ni une méthode portant le nom d’une méthode d’`Object` ou d’`Enum` appelée avec des arguments ;
- un appel qualifié (`Classe.m()`, `champ.m()`, `paramètre.m()`) n’a d’arête que dans une classe de premier niveau, éventuellement dans une de ses lambdas, qui n’implémente aucune interface et dont la superclasse éventuelle est une classe du dépôt sans parent ; il reste sans arête dans une classe imbriquée ou anonyme, un enum, un record, une interface, ou dans un fichier qui contient un import étoile.

Un résultat nul ne garantit donc pas l’absence d’appelants.

Par rapport à la 0.2.2, la résolution Java est plus stricte et des appels que la 0.2.2 reliait restent sans arête. Sur trois dépôts mesurés le 30 novembre 2026, le nombre d’arêtes d’appel passe de 97 à 163 (Spring Petclinic), de 5 231 à 3 924 (Gson) et de 5 079 à 6 914 (Apache Commons Lang 3.14.0) ; parmi les arêtes de la 0.2.2 qui disparaissent, 13, 894 et 298 visaient la méthode que javac appelle réellement. Sur ces trois dépôts, aucune arête de la résolution Java ne pointe vers un autre fichier que celui de la méthode appelée selon javac.

Le banc Linux du 1er décembre 2026 compare cinq indexations complètes par version, en alternant leur ordre et en excluant l’historique Git. Les quatre threads utilisent les mêmes quatre cœurs pour les deux binaires. Les valeurs sont des médianes sur ce poste partagé.

| Charge | Threads | CPU utilisateur 0.2.2 → 0.2.3 | Pic de mémoire résidente 0.2.2 → 0.2.3 |
|---|---:|---:|---:|
| Classe de 4 000 méthodes | 4 | 0,23 → 0,25 s (+8,7 %) | 69,7 → 77,0 Mio |
| Apache Commons Lang 3.14.0 | 4 | 3,19 → 1,38 s (−56,7 %) | 182,6 → 179,7 Mio |
| Apache Commons Lang 3.14.0 | 24 | 7,51 → 2,87 s (−61,8 %) | 229,6 → 218,9 Mio |

Le binaire Linux examiné lors de la recette exige GLIBC 2.39 ou plus ; le binaire produit par la CI doit être vérifié séparément.

Razor : la page est indexée, mais un appel d’une vue `.cshtml` vers une méthode
C# n’est pas encore relié. Pour ASP.NET, Code Explorer relève aussi contrôleurs,
vues, routes, `Web.config` et modèles EDMX.

Le [support expérimental du COBOL en format fixe](COBOL_PROTOTYPE.md)
indexe les programmes, leurs paragraphes, des appels et les liens vers les copybooks.
Le [support expérimental de VB6, VBA et Fortran](VB6_FORTRAN.md) indexe
les déclarations et résout les liens dont la portée est établie.

## Installer la CLI

Depuis le dépôt, donner à l’installateur l’URL du répertoire des assets de la
release choisie. Il télécharge le paquet et sa somme SHA-256, vérifie la somme,
puis installe l’exécutable dans `~/.local/bin`. Le code de sortie est non nul
si la vérification échoue. Une installation existante reste utilisable dans ce cas.

```sh
sh scripts/install.sh --base-url "$RELEASE_URL"
```

```powershell
./scripts/install.ps1 -BaseUrl $ReleaseUrl
```

Le script sh sélectionne Linux x86_64 ou macOS Apple Silicon. Le script
PowerShell installe le paquet Windows x86_64. Utiliser `--install-dir` ou
`-InstallDir` pour choisir un répertoire déjà dans le PATH. Les deux scripts
acceptent aussi `CODE_EXPLORER_BASE_URL` et `CODE_EXPLORER_INSTALL_DIR`.

**Windows PowerShell** : suivre le [parcours Windows](../INSTALLATION.md#windows-x64--archive-précompilée)
pour vérifier et extraire le ZIP, construire la CLI seule et lancer la démonstration.
Les exemples Bash ci-dessous demandent un shell compatible ; PowerShell utilise
`Get-FileHash`, `Expand-Archive`, `Set-Content` et `$env:PATH`.

Depuis un checkout des sources, installer la CLI en une commande (Rust ≥ 1.88,
chaîne C/C++ et dépendances natives nécessaires) :

```bash
cargo install --locked --path crates/code-explorer-cli
```

Pour installer depuis la branche publique disponible sur GitHub :

```bash
cargo install --locked --git https://github.com/phuetz/code-explorer code-explorer-cli
```

La version installée dépend de la révision publique ; vérifier `code-explorer --version`.
Pour les binaires précompilés, choisir une archive réellement disponible dans les
Releases et sa somme correspondante.

Depuis un dossier vide, télécharger l’archive et sa somme depuis la
[release choisie](https://github.com/phuetz/code-explorer/releases), puis :

```bash
sha256sum -c code-explorer-linux-x86_64.tar.gz.sha256
tar -xzf code-explorer-linux-x86_64.tar.gz
mkdir -p "$HOME/.local/bin"
# Refuser d'écraser une installation existante.
test ! -e "$HOME/.local/bin/code-explorer" && install -m 755 code-explorer "$HOME/.local/bin/code-explorer"
export PATH="$HOME/.local/bin:$PATH"
code-explorer --version
```

Une somme de contrôle détecte une archive altérée ; vérifier aussi la provenance
avec `gh attestation verify code-explorer-linux-x86_64.tar.gz --repo phuetz/code-explorer`
lorsque l’attestation de cette release est disponible. Le workflow fournit des
archives propres à chaque plateforme ; consulter les prérequis de chacune dans
[INSTALLATION.md](../INSTALLATION.md). Ne pas remplacer un binaire pendant qu’un serveur l’utilise.

Pour construire depuis les sources, Rust ≥ 1.88 et une chaîne C/C++ sont nécessaires :

```bash
cargo build --locked --release -p code-explorer-cli
./target/release/code-explorer --version
```

Une compilation n’est pas promise en cinq minutes. Pour une cible initialement vide,
les dépendances Node et les variantes desktop, suivre [la recette à froid](BUILDING-COLD.md).

## Une démonstration reproductible

Créer un dossier vide, puis deux fichiers synthétiques :

```bash
mkdir ce-demo && cd ce-demo
printf 'def normalize_name(name):\n    return name.strip().lower()\n' > names.py
printf 'from names import normalize_name\n\ndef find_product(name):\n    return normalize_name(name)\n' > shop.py
code-explorer analyze . --skip-git
code-explorer query normalize_name
code-explorer context normalize_name
code-explorer impact normalize_name --direction upstream
code-explorer status
```

La recherche doit retrouver `normalize_name` dans `names.py` ; le contexte et
l’impact amont doivent nommer `find_product` dans `shop.py`. `--skip-git` convient
à cette fixture sans historique. Dans un dépôt Git, utiliser `analyze .`.
Après une modification, relancer `analyze . --incremental` et vérifier `status`.

Le parcours automatisé vérifie aussi les erreurs d’entrée, la persistance entre
processus et les réponses MCP réelles :

```bash
python3 scripts/publication-smoke.py --binary /chemin/absolu/code-explorer --output smoke.json
python3 scripts/symbol-relevance-bench.py --help
```

Le premier script utilise un dossier temporaire isolé puis le supprime. Son JSON
contient les commandes, codes de retour, durées et l’empreinte du binaire testé.
Les résultats d’un petit exemple ne mesurent ni le rappel général ni le coût
d’une session d’agent.

### Indexer un dépôt en lecture seule

Choisir un dossier de stockage hors du dépôt et le réutiliser pour consulter l’index.

```bash
code-explorer analyze /sources/projet --storage-dir /cache/code-explorer
code-explorer status /sources/projet --storage-dir /cache/code-explorer
code-explorer query normalize_name --repo /sources/projet --storage-dir /cache/code-explorer
```

`CODE_EXPLORER_STORAGE_DIR` fournit le même réglage à `analyze`, `status`, `query`,
`context`, `impact`, `doctor`, `list`, `cypher`, `path`, `coverage`, `diagram`, `clean`, `watch`, `mcp` et `serve` (MCP sur HTTP). Une option `--storage-dir`
explicite prend le dessus. Chaque chemin de dépôt résolu reçoit son propre
sous-dossier dans le dossier choisi, même si plusieurs dépôts portent le même nom.
Le stockage contient les graphes, les caches d’analyse et son `registry.json`.
Un chemin relatif comme `../cache` part du dossier courant. Le dossier choisi peut avoir
un lien symbolique parmi ses parents, mais ne peut pas être lui-même un lien.
Pour le nettoyage, les chemins du registre doivent être absolus, sans `..` ni lien.

Pour retrouver ces dépôts dans `list_repos`, lancer `code-explorer mcp` avec le
même réglage. Avec `--sfd-tools`, les brouillons sont écrits sous `docs/_drafts`
dans l’index externe. Avec `--all-tools`, `rename` est disponible en aperçu.
Le stockage par défaut reste `<dépôt>/.codeexplorer` avec le registre du profil utilisateur.

## Connecter un agent

Depuis le dépôt, prévisualiser les dix clients, puis configurer ceux dont le
profil ou l’exécutable a été trouvé. La détection utilise les fichiers locaux
et le PATH. La recherche fonctionne sans lancer les clients.

```sh
code-explorer mcp-install --detect --dry-run --json
code-explorer mcp-install --detect
code-explorer analyze .
```

L’aperçu indique pour chaque client `detected`, `selected`, `scope`, `path`,
`changed` et le texte complet `content`. Avec `--detect`, la portée par défaut
est le profil utilisateur. Un fichier modifié est sauvegardé à côté sous le
suffixe `.bak`. Une nouvelle exécution à contenu identique conserve le fichier
et sa sauvegarde. Relancer le client pour charger le serveur stdio.

| Client (`--client`) | Fichier du profil utilisateur |
|---|---|
| Claude Code (`claude`) | `~/.claude.json` |
| Claude Desktop (`claude-desktop`) | `Claude/claude_desktop_config.json` dans le dossier de configuration des applications |
| Codex (`codex`) | `$CODEX_HOME/config.toml`, par défaut `~/.codex/config.toml` |
| Cursor (`cursor`) | `~/.cursor/mcp.json` |
| VS Code (`vscode`) | `Code/User/mcp.json` dans le dossier de configuration des applications, pour le profil par défaut |
| Windsurf Cascade (`windsurf`) | `~/.codeium/windsurf/mcp_config.json` |
| Gemini CLI (`gemini`) | `~/.gemini/settings.json` |
| OpenCode (`opencode`) | `~/.config/opencode/opencode.json`, ou `opencode.jsonc` existant |
| Google Antigravity (`antigravity`) | `~/.gemini/config/mcp_config.json` |
| Code Buddy (`code-buddy`, commande `buddy`) | `~/.codebuddy/mcp.json` |

OpenCode 1.x utilise `mcp`. Pour un profil vierge OpenCode 2.x, ajouter
`--opencode-major 2` pour écrire sous `mcp.servers`. Un fichier qui contient
déjà cette structure est reconnu automatiquement. La présence d’Antigravity dans
`~/.gemini` demande un indice supplémentaire pour détecter Gemini CLI, par
exemple son exécutable ou son fichier `settings.json`. Sous Linux, les chemins de
configuration des applications et d’OpenCode suivent `XDG_CONFIG_HOME`.

Pour configurer Claude Code dans le dépôt, exécuter
`code-explorer mcp-install --client claude --scope project`. Cette commande
met aussi à jour la section Code Explorer de `CLAUDE.md` et `AGENTS.md`.
La configuration contient le chemin de l’exécutable de la machine : relisez-la avant de la commiter.
Le catalogue MCP par défaut contient `list_repos`, `query`, `context`,
`impact`, `path`, `cypher`, `search_code` et `read_file`. `mcp --all-tools`
active les outils d’analyse supplémentaires.
Pour les autres portées et exemples, consulter le [guide d’intégration](agent-install.md).

### Laisser l’agent mettre l’index à jour

```sh
code-explorer mcp --allow-update
```

Cette option ajoute un outil, `update_index`, à une session stdio. Il lance
`analyze --incremental --saved-options` sur un dépôt déjà enregistré, puis les
autres outils répondent à partir du nouveau graphe, sans redémarrage. La réponse
donne le nombre de fichiers ajoutés, modifiés, supprimés et relus, et
`fullParseReason` si des fichiers inchangés ont dû être relus. Passé
`wait_seconds` (45 par défaut), une mise à jour inachevée répond
`status: running` : elle continue, les autres outils répondent encore à partir de
l’index précédent, et l’appel suivant rend son résultat. `serve` et `serve-chat`
ne proposent jamais cet outil.

### Actualiser l’index après un commit

```sh
code-explorer hook install
git commit -m "Mise à jour"
code-explorer status --json
code-explorer hook uninstall
```

Le hook `post-commit` appelle le hook exécutable qui était déjà en place.
Il lance `code-explorer analyze --incremental --saved-options` en arrière-plan, ce
qui garde les exclusions et les autres options de l’index existant. La valeur de
`CODE_EXPLORER_STORAGE_DIR` à l’installation est retenue pour les commits faits sans elle. Les analyses de
commits rapprochés s’exécutent en série. Après le commit, `status --json`
indique `INDEXED` et `changed_source_files: 0` une fois l’analyse terminée.
Les erreurs se retrouvent dans `post-commit.code-explorer/analysis.log` sous
le répertoire de hooks indiqué à l’installation. La désinstallation restaure
le hook précédent et son mode. Un `core.hooksPath` interne au dépôt est pris
en compte. Un répertoire de hooks extérieur partagé est signalé à l’utilisateur.

Avec `mcp --sfd-tools`, `write_sfd_draft` exige l’extension `.md` en minuscules
et renvoie `INVALID_ARGUMENTS` pour un nom comme `etude-economie`. Si le dossier
ne contient aucune page Markdown, `validate_sfd` indique `RED` avec zéro page
scannée. `validate-docs` donne aussi `RED` et sort avec le code `2`
(`status: "red"` et `total_pages: 0` avec `--json`).

## Ce que l’on peut vérifier

Pour les tests Rust depuis des sources neuves, voir [Tester le projet](testing.md).

- Définitions et relations : `query`, `context`, `impact`, `cypher`.
- Santé de l’index : `status` et `doctor . --json`.
- Historique Git : `hotspots`, `coupling`, `ownership`, avec un vrai dépôt Git.
- Rapports et documentation : `report`, `generate docs`, `generate html`.
- Pertinence des symboles : [banc reproductible](symbol-relevance.md).

`status` compare les sources au manifeste de la dernière indexation, y compris
les modifications non commitées, ajouts et suppressions. Il indique `STALE` et
le nombre de fichiers sources différents (`changed_source_files` en JSON).
Un manifeste absent/illisible ou une lecture impossible donne un état périmé
avec un compte inconnu (`null`), jamais une preuve de fraîcheur. Les sources
non suivies sont incluses ; les fichiers ignorés/exclus restent hors périmètre,
comme lors de l'indexation. Un arbre Git sale peut être frais après
`analyze --incremental`. Les fichiers hors périmètre ne sont pas comptés.

`status` sort avec le code `0` quand il a rendu un état, y compris `NOT INDEXED`,
et avec le code `1` si une erreur empêche de lire l’état. Le mode texte indique
la commande à lancer depuis le dossier affiché pour créer un index.

`query` recherche les noms et descriptions des symboles : le nom exact passe
en tête, les parties d'identifiant permettent `createDraft` → `handleCreateDraft`.
Ce n'est pas une recherche garantie de sous-chaînes arbitraires ni de texte
littéral. Pour les relations (`createDossier` → méthode `create`), utiliser
`context createDossier`. L'outil MCP `search_code` recherche les symboles puis,
en l'absence de résultat, le texte littéral (sensible à la casse) dans les fichiers
indexés lisibles de 1 Mio au plus. Il renvoie fichier, ligne et extrait ; les
fichiers non indexés et sensibles ne sont pas parcourus.

En recherche lexicale, si chaque terme nomme une déclaration indexée du projet
(`Config Schema`), la CLI `query` et l'outil MCP `query` peuvent les remonter
devant les fichiers. Une déclaration du projet dont le nom couvre tous les
termes maintient le classement habituel. Ainsi, `computeV2Sha256` couvre
`v2 sha256` grâce à ses parties consécutives et dans l'ordre, et `render_engines`
couvre le singulier `render engine`.

Par défaut, cette remontée s'applique aux seules déclarations du projet. Si
`Schema` existe uniquement dans `vendor/`, il reste consultable à son rang
habituel. L'option CLI `--include-third-party` admet le code tiers dans la règle.
La décision porte sur toutes les correspondances lexicales de ces requêtes, ce
qui donne la même première page avec et sans `offset` dans chaque interface.
En MCP, `group_by_process: false` renvoie une liste à plat fondée sur l'index
chargé. La CLI ajoute des correspondances lues dans les sources, regroupe les
résultats pour une recherche de fichiers et privilégie ceux du projet à
priorité de nom égale.

Le [banc des appelants Go](bench/ollama-callers.md) fournit un corpus épinglé,
un oracle et les commandes de comptage. Le [résultat versionné](bench/ollama-callers-results.json)
compare une seule question sur Ollama :

| Texte compté | 0.2.1 historique | 0.3.0 historique | Unité |
|---|---:|---:|---|
| Réponse MCP `context` | 2 071 | 3 739 | jetons `o200k_base` |
| Réponse CLI `context` | 403 | 1 890 | jetons `o200k_base` |
| Lecture complète des fichiers repérés | 153 705 | 153 705 | jetons `o200k_base` |
| grep seul | 1 100 | 1 100 | jetons `o200k_base` |

Aucune session d’agent n’a été mesurée. Ces textes apportent des informations
différentes ; lire des extraits peut coûter moins que la réponse MCP. Ce résultat
historique n’est pas une mesure du binaire installé aujourd’hui et ne démontre
aucun gain universel.
La commande de reproduction, après préparation du corpus décrite dans le document :

```bash
python3 scripts/bench-ollama-callers.py _qa/ollama-callers/source \
  --binary _qa/ollama-callers/release/code-explorer --output _qa/ollama-callers/results
```

## Limites connues

- Pour les commentaires indexés, commencer la requête par un marqueur majuscule :
  `code-explorer query "TODO FIXME authentification"`. Les marqueurs sont combinés
  par OU ; les autres mots filtrent le texte ou le chemin. `--limit`, `--page` et
  `--file-type` s’appliquent. Les commentaires ordinaires sans TODO/FIXME/HACK/XXX
  ne constituent pas un index plein texte ; relancer `analyze` après modification.
- Pour les pages suivantes de `query`, reprendre le `--list-id` affiché avec
  `--page` et conserver la même valeur de `--limit`. Si la liste ou la taille de
  page change, la commande refuse la continuation ; relancer depuis la première
  page. Le parcours `--offset` accepte une taille de page variable.
- Avec `--hybrid`, les pages `--page` parcourent les `max(limit + 1, 20)`
  premiers résultats fusionnés (deux pages avec `--limit 10`) ; la dernière page
  le signale, et `--offset 0` parcourt la liste complète. `--rerank` n’affiche
  qu’une page, car le modèle réordonne à chaque appel : augmenter `--limit`
  (50 au plus) ou relancer sans `--rerank` pour paginer.
- Les fonctions lexicales sont locales ; `ask`, l’enrichissement et le reranking
  peuvent transmettre des données au fournisseur configuré. Ils sont facultatifs.
- L’impact est celui des relations indexées. L’expansion des propriétaires est
  explicite (`--expand-owners`) ; les tests ne sont exclus que sur demande.
- Le DOCX/PDF avec diagrammes requiert Node, Playwright et Chromium. Sans moteur de
  rendu fonctionnel, la commande échoue ; les options de dégradation doivent être
  choisies explicitement. Le sandbox Chromium reste activé par défaut.
- Le desktop, les installateurs natifs et les fonctions nécessitant un modèle ou
  une API réelle ont une qualification distincte de la CLI Linux.
- Une recherche constituée de caractères invisibles non classés comme espaces
  Unicode peut ne produire aucun résultat. Le graphe n’est pas un compilateur.

## Documentation et développement

[Contribuer](../CONTRIBUTING.md) ·
[Construction à froid](BUILDING-COLD.md) · [Changelog](../CHANGELOG.md) ·
[Installation](../INSTALLATION.md).

## Licence

Business Source License 1.1 : usage en production autorisé pour ses propres
besoins commerciaux internes et pour les usages personnels ou non commerciaux.
L’Additional Use Grant exclut le service commercial d’intelligence de code à des
tiers et les produits ou services commerciaux dont la valeur provient
principalement de Code Explorer. Les usages hors de ce périmètre demandent une
licence commerciale. Lire [LICENSE](../LICENSE) pour les conditions complètes et
la date de passage à Apache-2.0.
