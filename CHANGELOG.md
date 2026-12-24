# Changelog

All notable changes to Code Explorer are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.2.4] - 2026-12-24

### Mise à jour de l’index

- La limite de 64 Mo de sources disparaît. Avec un cache valide, la phase d’analyse syntaxique de `analyze --incremental` ne traite que les fichiers nouveaux ou modifiés. Le graphe est reconstruit à chaque passage. La résolution des appels exploite encore le texte des sources, notamment pour Python, Go, C#, Rust et Rattle. Pour Rust et Rattle, elle peut aussi relire sur disque les fichiers des modules recherchés.
- Le cache conserve les informations de syntaxe utiles à la résolution des imports et appels JavaScript et TypeScript et des appels Java. Les requêtes de grammaire sont réutilisées. Les anciens fichiers du cache sont nettoyés et un cache illisible entraîne une nouvelle analyse.
- Le résumé de `analyze` indique combien de fichiers ont été analysés, combien ont changé et, le cas échéant, la raison d’une analyse complète.
- `analyze --saved-options` reprend les exclusions et les réglages des documents et du code tiers, y compris ceux enregistrés par la 0.2.3. Une limite `--max-files` explicite reste prioritaire. `watch` et le hook Git reprennent ces options.
- Les analyses d’un même index se succèdent. La seconde reprend les options après avoir obtenu le verrou. Le suivi des modifications tient compte du contenu effectivement lu, y compris pour les documents modifiés pendant l’analyse.
- Les fichiers temporaires abandonnés par une analyse interrompue sont nettoyés lors d’une analyse ultérieure s’ils ont plus d’une heure.

### MCP

- Si l’index est périmé, les réponses de `query`, `context` et `impact` affichent un avertissement et indiquent comment l’actualiser.
- En stdio, `mcp --allow-update` active `update_index` pour les dépôts enregistrés. L’outil indique le nombre de fichiers ajoutés, modifiés, supprimés et analysés. Les requêtes peuvent continuer pendant la mise à jour et les nouvelles données sont consultables sans redémarrage.
- Si l’attente expire, l’outil indique que le travail continue. Une nouvelle demande permet de connaître le résultat, y compris un échec. Un changement de configuration déclenche une nouvelle vérification.
- Le serveur peut encore répondre après la fermeture de l’entrée. Sous Unix, il quitte si le lecteur disparaît. L’écoute de l’interruption reste active pendant l’attente et l’analyse déjà lancée peut se terminer.

### Stockage et commandes

- `doctor`, `list`, `cypher`, `path`, `coverage`, `diagram`, `watch` et `clean` acceptent `--storage-dir` et `CODE_EXPLORER_STORAGE_DIR`. Les commandes de lecture utilisent le stockage sélectionné. Les chemins relatifs fournis par l’utilisateur partent du dossier courant, y compris `../cache`.
- Pour un index externe, `doctor` tient compte des modifications des sources et indique le dossier de stockage dans la commande de réparation.
- `watch` actualise aussi le registre et les CSV. Le hook Git mémorise le stockage externe à l’installation et tient compte d’un changement à la réinstallation.
- `list` masque les dépôts dont le dossier a disparu et indique leur nombre. `list --all` les affiche. `list --json` conserve toutes les entrées et signale les absences par `"missing": true`. Le registre reste intact.
- `clean` vérifie les chemins du registre et la correspondance entre dépôt et index avant tout effacement. Il conserve les entrées refusées et poursuit le traitement des autres. Les opérations sur le hook Git et le remplacement d’un coffre Obsidian vérifient aussi les liens.
- L’essai de `status` compare le dossier annoncé en tenant compte de la représentation des chemins Windows.

### Langages

- Rattle suit les appels entre paquets voisins d’un espace de travail. La résolution tient compte de la portée des imports, de la visibilité des modules, types et méthodes et du type propriétaire. Les déclarations réservées aux tests par `#[cfg(test)]` ne sont plus prises pour des exports de production.
- TypeScript résout les alias qui se recouvrent dans un ordre stable, en privilégiant la correspondance exacte puis le préfixe le plus long.
- En JavaScript et TypeScript, le dernier argument anonyme d’une route Express devient une fonction nommée par méthode et chemin, par exemple `GET /users/{id}`. Les doublons sont numérotés et chaque fonction garde ses variables. Les chaînes `router.get(...).post(...)` sont reconnues, les chaînes `router.route()` restent hors périmètre.
- Les appels sur un module chargé par `import("literal")` sont suivis dans `then`, après `await` et lors d’une affectation différée. Un appel sur le résultat d’une fonction du module n’est plus attribué au module. Les chemins calculés et les chargeurs paramétrés ne donnent plus de lien par simple homonymie.
- C# retrouve les membres et les types de base par nom. Sur la solution mesurée de 2 137 fichiers, l’analyse complète passe de six minutes à moins de vingt secondes pour le même graphe.

## [0.2.3] - 2026-12-21

### Langages et recherche

- Prise en charge de Rattle (`.rt`, en minuscules comme le compilateur Rattle) en réutilisant l’analyseur Rust sans nouvelle dépendance : prétraitement à offsets conservés pour les contrats (`requires`, `ensures`, `ghost`, `total_if`, `panics_only_if`, `canceled`, `always`, `spec`, `for "..."`), closures à contrats avec ou sans `-> RetType`, blocs `async` à clauses, déclarations/champs `ghost`, `impl ... as Nom`, `pub impl`, `asm fn`, `final fn`, `safe fn`/`safe static`, blocs `unsafe extern` et types étrangers, modificateurs `pin` (champs nommés ou de tuple, receveurs/paramètres `&pin mut`/`&pin const`/`pin self`, motifs `ref pin`, retours et `let pin`), `<level l>` et `logic l` sur fonctions, types et `impl`, bornes de niveau, `Fn<m>(...)`, `do ... finally`, `::<-N>`, `derive()` de `macro_rules!` et `prove! { ... }` ; extraction des contrats en nœuds `Annotation` recherchables via `query` (FTS + extrait authentifié) et reliés par `DECORATES` (y compris `impl Trait for Type` et signatures de trait rattachées au `Trait`) ; appels de méthodes `impl` rattachés à `Type.méthode` ; coloration Shiki via Rust. Mesure du 20 décembre 2026 sur le dépôt public de Rattle (7 643 fichiers) : 7 632 fichiers lus sans erreur après prétraitement, contre 3 613 avant. La liste exacte de ce qui reste mal compris (11 fichiers en erreur, contrats des gabarits `macro_rules!`, 781 contrats sans propriétaire, `.antt`, expressions AnTT) figure dans `docs/GUIDE.fr.md`.
- HCL/Terraform est indexé à partir des blocs statiques de premier niveau ; les références ne sont pas résolues. Le runtime tree-sitter passe à 0.25.10 pour charger la grammaire HCL ABI 15.
- L’indexation prend en charge Bash, Scala et SQL, avec résolution prudente des appels dans chaque fichier ; leurs grammaires peuvent être désactivées par options Cargo.
- Le moteur Cypher en mémoire accepte les groupes parenthésés dans `WHERE`, y compris après `NOT` et dans les combinaisons avec `AND` et `OR`. La profondeur des groupes est limitée à 64 niveaux.
- `query` ne perd plus `computeV2Sha256` pour `v2 sha256` ni `render_engines` pour `render engine` : un nom de déclaration couvre un mot par ses parties (lettres et chiffres), consécutives et dans l'ordre (`computeV256Sha2` ne couvre ni `v2` ni `sha256`), ou par un pluriel régulier. Une fonction de `vendor/` dont le nom couvre la requête ne fait plus reléguer `Config` et `Schema` derrière les fichiers du projet : la règle ne regarde que les lignes affichées avant le code tiers.
- L'outil MCP `query` applique la même règle de noms énumérés que la CLI : à `group_by_process: false`, les premiers résultats coïncident sur `Config Schema`. Une requête de plusieurs mots est classée sur toutes ses correspondances, en CLI comme en MCP, et plus sur les 5 000 premières : quand des milliers de lignes d'un fichier nommé d'après les mots dépassent les déclarations nommées, la première page est la même avec et sans `offset: 0` (`--offset 0` en CLI). La CLI n'annonce plus de page `--page` qu'elle refuserait ensuite au-delà de 5 000 résultats : la dernière page autorisée renvoie vers `--offset 0`, qui parcourt la liste complète. Les écarts restants (sources lues en direct, relégation des tiers, regroupement des fichiers) sont propres à la CLI et documentés dans `docs/GUIDE.fr.md`.
- `query` conserve les déclarations lorsqu’une requête lexicale énumère des noms de symboles indexés. Quand le nom d’une déclaration couvre tous les termes, quelle que soit leur casse, le classement habituel est gardé. Sinon, les noms demandés remontent si un fichier occupe une des premières places ou si tous les termes ont la forme d’un identifiant.
- Hors d’un dépôt Git, `status` ignore les marqueurs `.git` incomplets des dossiers parents pour un dossier non indexé, affiche la commande d’indexation et documente le code de sortie `0` pour `NOT INDEXED`.
- Si l’écriture des métriques d’index échoue, `analyze` indique le dossier concerné et propose de rétablir les droits d’écriture ou de choisir un stockage externe accessible.
- Quand la recherche de symboles ne renvoie aucun résultat, `query` oriente vers la recherche littérale de `search_code` (MCP) ou vers `rg -nF`.
- Pagination opt-in par `offset` pour les recherches MCP `query`, `search_code` et la commande CLI `query`. Les pages suivantes transmettent l'identifiant de liste fourni par la première page ; si les résultats changent, la continuation est refusée et la recherche reprend à zéro. Les doublons entre déclarations et extraits d'une même ligne sont regroupés.
- La pagination CLI `--page` affiche aussi cet identifiant et exige `--list-id` après la première page ; une liste ou une taille de page modifiée est refusée au lieu de répéter ou d'omettre des résultats.
- `query --hybrid --page` classe la même réserve de `max(limit + 1, 20)` résultats fusionnés à chaque page : la page 2 n'est plus refusée avec son propre `--list-id`, et la dernière page signale la borne (`--offset 0` parcourt la liste complète). `query --rerank` n'annonce plus de page suivante et refuse `--page 2`, car le modèle réordonne les candidats à chaque appel.
- Pour `search_code`, la recherche hybride garde d'abord toutes les correspondances textuelles (BM25, nom, puis texte littéral si rien d'autre ne correspond), ajoute ensuite au plus 20 voisins sémantiques marqués `matchType: "semantic"` et indique si elle a réellement été utilisée. En pagination, `total` compte ces seuls résultats et non plus tout l'index de vecteurs.

### Documentation

- README courts en anglais et en français ; le contenu détaillé est dans `docs/GUIDE.md` et `docs/GUIDE.fr.md`. Le guide anglais couvre désormais les installateurs, l’index hors du dépôt, les dix clients MCP et le hook Git.
- Présentation de deux pages en PDF, en anglais et en français (`docs/plaquette`).

### Interfaces et documentation

- Pages de présentation : navigation vers les fonctionnalités et lien de licence corrigés, contrôle des liens locaux ajouté.
- `setup` signale sa dépréciation et indique les commandes `mcp-install` pour VS Code et Cursor.

### Analyse et fiabilité

- Rust suit les retours de fabriques vers les variables locales et les appels chaînés, y compris après `?` et `clone()` lorsque le type est établi ; une variable reçue par `Box`, `Arc`, `Rc`, `Pin` ou une référence garde le type pointé, sauf pour les méthodes du pointeur lui-même ; une borne générique n'est plus prise pour un paramètre, et un nom masqué par une fermeture ou un motif reste sans arête.
- `code-explorer embed --fetch-model` installe MiniLM-L6-v2 ONNX et son tokenizer après vérification SHA-256. `embed` utilise le modèle local par défaut quand il est installé.
- La résolution Java suit les méthodes de la classe courante, des classes englobantes et des supertypes indexés. Elle couvre aussi les receveurs de type déclaré et les imports explicites, y compris statiques. Les règles de visibilité des méthodes et des types membres s’appliquent dans le contexte de chaque déclaration.
- Les signatures Java sont comparées après effacement. Le rang des tableaux est lu dans l’arbre syntaxique, y compris les crochets annotés, commentés ou placés après le nom. `int... parts`, `int @Mark ... parts` et `int @Mark [] parts` ont le même type effacé. Une annotation avant `...` conserve l’arité variable et les autres méthodes du fichier restent accessibles. La méthode concrète héritée de la superclasse l’emporte sur une méthode d’interface par défaut de même signature. Un supertype extérieur peut laisser une arête candidate à 0,5. Les surcharges compatibles de plusieurs fichiers et certaines redéfinitions après substitution générique restent sans arête. Les limites figurent dans le README et les résultats d’impact CLI et MCP en signalent l’incomplétude.
- Sur Spring Petclinic, Gson et Apache Commons Lang 3.14.0, respectivement 13, 894 et 298 arêtes de la 0.2.2 confirmées par javac restent absentes. Sur cinq tours alternés sous Linux, le CPU utilisateur médian de Commons Lang varie de −56,7 % à quatre threads et de −61,8 % à vingt-quatre threads. Sur une classe de 4 000 méthodes, il passe de 0,23 à 0,25 s (+8,7 %).
- Extraction DOCX : conservation des entités XML dans le texte et les passages colorés.
- Diagnostic explicite quand le chemin temporaire empêche Chromium de créer sa socket.

### Distribution et sécurité

- Mise à jour des dépendances de lecture XML et de transport TLS ; inventaire et notices associés actualisés.
- Version du greffon contrôlée, guide inclus dans les archives et chemins de construction complets vérifiés.
- Réparation des harnais de sécurité et d’export HTML ; synchronisation des compétences vérifiée en CI.

## [0.2.2] - 2026-11-16

### Analyse et recherche

- Résolution des appels Rust qualifiés, des interfaces C# et des imports de
  paquets TypeScript en monorepo ; détection des routes Django.
- Recherche par nom exact, sous-mots camelCase et accents ; constantes et
  fonctions shell recherchables, signalement des extraits devenus décalés.
- Indexation des grands corpus et requêtes répétées accélérées ; le mode
  `watch` conserve les appels des fichiers inchangés et les exclusions choisies.
- Catalogue MCP de sept outils par défaut ; sélection ambiguë de dépôt refusée,
  fraîcheur et troncature des réponses rendues visibles.

### Interfaces et documentation

- Chat sur le dépôt avec sources, accès par jeton et gestion des interruptions
  de flux ; clés et choix de modèles isolés par fournisseur.
- Documentation de prise en main et parcours PowerShell du premier client.

### Ajouts

- Rapports d’audit autonomes en HTML, Markdown, PDF et JSON : périmètre,
  cycles, points chauds, couplage, complexité et candidats au code mort.
  Les annotations permettent de qualifier les faux positifs ; voir les
  [limites de l’analyse](docs/AUDIT-REPORT.md).
- Distinction des sources du projet, des bibliothèques embarquées et du code
  généré, avec motifs d’exclusion visibles et réintégration explicite.
- Exports DOCX/PDF avec diagrammes Mermaid locaux et paquet Windows pouvant
  embarquer le moteur de rendu ; voir les [prérequis](docs/windows-export.md).
- `doctor --secrets` vérifie un aller-retour synthétique de chiffrement en
  mémoire et signale les refus DPAPI sans stockage de repli en clair.

### Corrections

- Résolution des appels limitée aux familles de langages compatibles ;
  récepteurs C# typés, méthodes d’interface et arité des génériques préservés.
- Parcours d’impact bornés par `--depth`, expansion des propriétaires explicite
  et exclusion optionnelle des tests dans `context` et `impact`.
- Métadonnées de troncature dans `search_code`, constantes recherchables,
  comparaisons numériques Cypher et propriétés des arêtes accessibles.
- Fraîcheur de l’index fondée sur les sources, y compris les modifications
  non commitées ; `status` accepte un chemin de dépôt.
- Numérotation et imbrication des listes conservées dans les exports ;
  tableaux larges présentés en cartes dans le DOCX.
- Lanceurs Windows renommés et identifiants PowerShell réparés.
- Documentation, résumés de licence et versions des paquets harmonisés.

### Sécurité et compatibilité

- `serve` exige `CODE_EXPLORER_HTTP_TOKEN`, même sur la boucle locale ;
  `--insecure-no-auth` reste limité à celle-ci. Les lanceurs créent un jeton
  par session. Les clés sauvegardées ne suivent pas un changement de fournisseur.
- Accès aux brouillons et documents bornés à leurs racines, Markdown et URL
  filtrés, requêtes de base de données soumises à une garde de lecture seule.
- Sandbox Chromium actif par défaut ; configuration à droits restreints sous
  Unix et protégée par DPAPI sous Windows. DPAPI exige un profil utilisateur
  utilisable ; un refus est une erreur explicite.
- Sommes SHA-256 et attestations prévues par le workflow de distribution.
  La disponibilité et la signature des binaires dépendent de la release choisie.

### Livraison et Windows

- Numéro de version harmonisé à 0.2.2 dans la CLI, les interfaces et les
  configurations Tauri ; contrôle automatisé des manifestes et verrous.
- Notices des dépendances incluses dans les archives ; chemins du constructeur
  remappés et contrôlés avant l'empaquetage.
- Audit Git borné au dépôt demandé, stockage temporaire utilisable en l'absence
  de profil Windows et normalisation CRLF distinguée d'un enrichissement réel.
- Recettes Windows rendues portables (chemins, permissions, fixtures et dates).

### Limites connues de cette candidate

- DPAPI n'est pas validé en session interactive : les deux tests de stockage
  Windows restent en refus code 5 en session 0 ; vérification par l'utilisateur
  requise avant de considérer ce parcours validé.
- ARM64, installateurs MSI/NSIS et fenêtre Tauri native non testés dans cette
  préparation. SmartScreen après téléchargement Internet non exercé.
- Les captures de la recette Windows portent sur une documentation synthétique
  dans Chromium, pas sur la fenêtre native de l'application.

## [0.2.1] - 2026-09-16

### Ajouts

- Compétence d’intégration Grok et installateur idempotent pour Grok/Codex,
  avec préservation des fichiers personnalisés et sauvegarde sous `--force`.

## [0.2.0] - 2026-09-09

### Added

- **`code-explorer doctor <path>`** — one pass over an index reporting path and
  worktree identity, index presence and loadability, schema version, registry
  coherence, file coverage per extension and freshness against `HEAD`, each with
  the command that repairs it. Text output and `--json`; exit code 1 when the
  index is unusable. See [docs/doctor.md](docs/doctor.md).
- **Prose indexing** — Markdown, plain text and reStructuredText files become
  indexed documents whose headings are `Section` symbols and whose internal
  links are graph edges, so `context`, `search_code`, `query` and `impact`
  answer on books, documentation sites and knowledge bases. On by default when
  a repository is less than 30 % code files; `analyze --include-docs` /
  `--no-docs` override. See
  [docs/prose-repositories.md](docs/prose-repositories.md).
- **Index schema stamp** — `meta.json` records the index layout version
  (`repo_manager::INDEX_SCHEMA_VERSION`), so an index written by an older or a
  newer build can be recognised instead of silently misread.
- MCP tool errors carry a structured `data` payload: a stable `code`
  (`REPO_NOT_FOUND`, `INVALID_ARGUMENTS`, `WRITE_QUERY_REJECTED`, …), the
  message and a `hint` telling the caller what to do.
- `IncrementalResult` reports `documents_updated` and `folders_pruned`.

### Fixed

- **The MCP server no longer answers "Repository not found" for a repository
  indexed during the session.** The registry was read once at start-up and
  every tool resolved from that snapshot, so an `analyze` run while an editor
  or agent session was open stayed invisible — while the CLI, which never
  consults the registry, answered correctly on the very same index. The server
  now re-reads the registry when the file changes (one `stat` per call, no
  restart), resolves canonical paths (`.`/`..`, trailing separators, symlinked
  parents, relative arguments) and falls back to an index found on disk. The
  residual error names the path searched, the registry consulted, whether an
  index exists there, and the exact `code-explorer analyze` command.
- **Incremental updates no longer leave orphan nodes.** A deletion or a rename
  left the emptied `Folder` nodes behind, and prose documents were not tracked
  at all, so a removed Markdown file kept its `File` and `Section` nodes and an
  edited one kept its old headings. Folders are pruned bottom-up and documents
  take part in the incremental manifest — only when the index already holds
  documents, so watching a code repository does not turn it into a prose one.
- `list_repos` no longer offers repositories whose index has been deleted; the
  hidden count and the repair command are reported in `_meta`.

### Documentation

- [docs/doctor.md](docs/doctor.md), [docs/prose-repositories.md](docs/prose-repositories.md)
  and an incremental section in
  [docs/INDEX-FRESHNESS.md](docs/INDEX-FRESHNESS.md).
