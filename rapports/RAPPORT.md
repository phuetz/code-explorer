# Banc indépendant : Code Explorer contre graphify — 22 octobre 2026

Banc exécuté dans un conteneur cloud (Ubuntu 24.04, 4 cœurs, 15 Go), sans LLM ni réseau vers
un modèle : les deux outils travaillent en mode **déterministe** (analyse syntaxique seule).
Les sorties brutes, la vérité terrain, les mesures et les scripts sont dans `donnees/`.

## En bref

| Type de question (10 chacun) | Code Explorer | graphify | Qui gagne |
|---|---|---|---|
| Qui appelle X / impact si je change X | **6,1** / 10 | **6,8** / 10 | graphify, de 0,7 point, entièrement sur ky (méthodes privées `#…`) |
| Chemin d'appel entre deux fonctions de fichiers différents | **4** / 10 juste, 0 trompeur | **3** / 10 juste, **6 trompeurs** | Code Explorer en justesse (+1) et surtout en fiabilité ; graphify en coût (1 appel contre 17 en moyenne) |
| Questions locales (témoin) | 10 / 10 (9 au 1er appel) | 10 / 10 (7 au 1er appel) | égalité ; Code Explorer 13× plus rapide en médiane |
| Indexation du gros dépôt (Django, 2 929 fichiers) | **21 s, 0,87 Go** | 86 s, 1,70 Go | Code Explorer, 4× plus rapide, 2× moins de mémoire |

**Où Code Explorer gagne vraiment, vu de l'extérieur :**

1. **Le passage à l'échelle de l'indexation.** Django : 21 s contre 86 s, et 0,87 Go de mémoire
   maximale contre 1,70 Go. ripgrep : 1,1 s contre 2,9 s.
2. **Des réponses de chemin qui ne mentent pas.** Quand Code Explorer ne trouve pas de chemin
   d'appel, il ne renvoie rien. graphify, faute de filtre sur les relations, a présenté **6 fois
   sur 10** comme « plus court chemin » un trajet passant par `contains`, `imports` ou
   `references`. Pour un agent qui ne vérifie pas, c'est une mauvaise réponse sûre d'elle. Deux
   de ces six chemins d'appel existaient pourtant dans le `graph.json` de graphify (K-P2, D-P1),
   mais sa CLI ne permet pas de ne suivre que les appels.
3. **Python, et le graphe d'appel « par import nommé ».** Sur Django, Code Explorer fait 11/12,
   graphify 10/12. Le gain vient des chemins D-P1 et D-P4, que Code Explorer suit correctement
   jusqu'à `salted_hmac` à travers `Signer.sign_object → sign → signature → base64_hmac`.
4. **La vue `context`.** En un seul appel, elle donne appelants **avec ligne d'appel et niveau de
   confiance**, appelés, héritage et chemins à deux sauts. Sur K-C2, elle trouve les 3 appelants,
   récursion comprise, quand les deux commandes `impact`/`affected` n'en trouvent que 2.
5. **La latence par question sur les petits dépôts** : 0,02 à 0,06 s, contre 0,2 à 0,5 s pour
   graphify.

**Où il perd :**
- le TypeScript moderne, faute d'extraire les méthodes privées `#run()` ;
- le coût des questions de chemin : sa CLI n'a pas de commande de chemin, et `cypher` est limité
  à un saut, d'où 169 requêtes et 156 s pour 10 questions (contre 18 appels et 36 s) ;
- la bavardise d'`impact` (nœuds `File`, `Class`, `TodoMarker`, fichiers de test) ;
- le choix silencieux d'un homonyme.

**Aucun des deux** ne résout en Rust un appel de méthode inter-fichiers fait sur une variable
(`haystack_builder.build_from_result(…)`) : 0/2 de part et d'autre (R-C1, R-C2), et c'est la
première cause d'échec sur ripgrep.

Ce banc confirme le résultat négatif du banc local sur les questions générales : sur les
questions locales (témoin), les deux outils font 10/10. L'écart se joue sur le graphe d'appel,
et il dépend surtout du langage.

---

## 1. Outils et installation

| | Code Explorer | graphify |
|---|---|---|
| Source | `github.com/phuetz/code-explorer`, branche par défaut `main`, commit `75d5e50` | source officielle `github.com/Graphify-Labs/graphify` (lien « Repository » du paquet PyPI `graphifyy`), tag `v0.9.94`, commit `c588b72d` |
| Licence constatée | BUSL-1.1 (`Cargo.toml`) | **Apache-2.0** (`LICENSE`, et `license_expression` sur PyPI) ; le dépôt contient aussi un `LICENSE-MIT` |
| Construction | `cargo build --release`, rc=0 en 312 s (rustc 1.94.1) | `pip install <source clonée>` dans un venv Python 3.11 |
| Indexation | `code-explorer analyze --force <dépôt>` (sans `--embeddings`, sans LLM) | `graphify extract <dépôt> --code-only` (AST seul, sans LLM) |

**Obstacles rencontrés pour construire Code Explorer** (ce sont aussi des constats) :
1. `cargo build --release` sur l'espace de travail compile `code-explorer-desktop` (Tauri) :
   échec `gdk-sys` sans GTK. Corrigé en installant les paquets listés par
   `INSTALLATION_UBUNTU.md` (l. 387).
2. Le build script d'`ort-sys` **télécharge ONNX Runtime à la compilation** depuis
   `cdn.pyke.io`. Le proxy du conteneur l'a refusé (403). La CLI active d'office
   `code-explorer-search/embeddings`, donc `ort` est obligatoire même sans `--embeddings`.
   Contourné **sans modifier le code** : `libonnxruntime.so.1.24.2` a été extrait de la roue
   PyPI officielle `onnxruntime==1.24.2`, puis passé par
   `ORT_LIB_LOCATION=… ORT_PREFER_DYNAMIC_LINK=1`, avec `LD_LIBRARY_PATH` à l'exécution.

## 2. Dépôts et indexation

| Dépôt | Langage | Révision | Fichiers source | Lignes |
|---|---|---|---|---|
| `sindresorhus/ky` (petit) | TypeScript | `v2.2.0` — `3541888` | 98 | 36 231 |
| `BurntSushi/ripgrep` (moyen) | Rust | `15.1.0` — `af60c2d` | 100 | 52 292 |
| `django/django` (gros) | Python | `5.2.7` — `3cff320` | 2 930 | 489 391 |

Chaque outil a indexé **sa propre copie** de chaque dépôt, pour qu'aucun index ne pollue
l'autre. Temps et mémoire maximale ont été mesurés par `/usr/bin/time -v` : une première
exécution, puis trois répétitions forcées (`donnees/indexation/repetitions.tsv`). Les valeurs
ci-dessous sont les **médianes des trois répétitions** ; l'écart entre essais est inférieur à
10 %.

| Dépôt | Code Explorer : temps / mémoire max / index | graphify : temps / mémoire max / index | Nœuds / arêtes (CE ; graphify) |
|---|---|---|---|
| ky | 4,82 s / 298 Mo / 5,5 Mo | **2,58 s / 94 Mo / 0,7 Mo** | 822 / 2 381 ; 709 / 1 581 |
| ripgrep | **1,12 s / 80 Mo** / 13,8 Mo | 2,85 s / 98 Mo / 8,0 Mo | 3 693 / 9 378 ; 4 108 / 8 856 |
| django | **21,1 s / 867 Mo** / 258 Mo | 85,6 s / 1 704 Mo / **146 Mo** | 47 589 / 197 101 ; 50 524 / 121 247 |

Sur ky, la durée de Code Explorer vient du parsing TypeScript (2,7 s pour 98 fichiers) et de la
phase `processes` (1,5 s) : voir `donnees/indexation/ce-ky.log`. Index de graphify :
`graphify-out/` ; index de Code Explorer : `.codeexplorer/`.

## 3. Protocole des questions

- **Vérité terrain établie à la main avant toute indexation**, à l'aide de `grep`, de la lecture
  du code et d'un petit script `ast` Python pour nommer la fonction englobante d'un site d'appel
  (`donnees/scripts/enclosing.py`, étranger aux deux outils). Fichier :
  `donnees/verite-terrain.json`, empreinte SHA-256 `8275d762…b824ec` relevée avant le premier
  `analyze`/`extract` (`donnees/verite-terrain.horodatage`). Il n'a pas été modifié ensuite.
- **30 questions** : 10 « appelants/impact » (7 appelants, 3 impacts), 10 chemins d'appel
  inter-fichiers, 10 locales en témoin. Elles se répartissent en 9 sur ky, 9 sur ripgrep et
  12 sur Django.
- **Une commande principale par outil et par type, fixée avant de voir les réponses :**

| Type | Code Explorer | graphify |
|---|---|---|
| appelants / impact | `impact X --direction upstream` | `affected "X"` |
| chemin | aucune commande de chemin dans la CLI ; `cypher` ne fait qu'un saut, donc parcours en largeur par requêtes `MATCH (a)-[:CALLS]->(b) WHERE a.id = '…'` successives (≤ 8 niveaux, ≤ 300 requêtes), toutes journalisées (`donnees/scripts/ce_path.py`) | `path "A" "B"` |
| local | `context X` | `explain "X"` |

  Des commandes secondaires (`context` et `query` pour Code Explorer, `explain` et `query` pour
  graphify) ont été exécutées et conservées, mais **n'entrent pas dans le score**.
- **Ambiguïtés.** Quand l'outil signale une ambiguïté, ou choisit d'office un homonyme, la
  question est relancée avec l'identifiant que l'outil propose lui-même. Prévue à une relance,
  la règle a été portée à **deux relances** lorsque graphify redemandait l'identifiant complet
  après la syntaxe `chemin::symbole` qu'il avait suggérée (R-P2, D-P4). Les relances sont
  comptées dans le temps et les jetons.
- **Jetons ≈ caractères de sortie ÷ 4.** Le fichier d'encodage de `tiktoken` est inaccessible
  depuis le conteneur : ce sont des ordres de grandeur, comparables entre outils, pas des jetons
  exacts.
- **Barème** (`donnees/notation.json`) :
  - *appelants* : part des appelants directs attendus présents au premier niveau. Les
    appelants réels situés dans les tests ne sont pas pénalisés ; un faux appelant est signalé.
  - *impact* : moitié rappel des appelants directs, moitié rappel de la chaîne transitive
    attendue, en symboles et non en fichiers.
  - *chemin* : 1 seulement si le chemin rendu n'est fait que d'appels et correspond à l'attendu
    ou à une variante acceptée.
  - *local* : fichier et ligne justes, plus l'héritage pour les classes.

## 4. Résultats par type de question

### 4.1 Qui appelle X / impact si je change X

| Question | Attendu (direct) | Code Explorer | graphify |
|---|---|---|---|
| K-C1 `normalizeRetryOptions` | 4 : constructor, #run, #calculateRetryDelay, #fetch | **0,25** — constructor seul ; le nœud `File Ky.ts` remplace les méthodes privées | **1** — 4/4 avec lignes |
| K-C2 `cloneDeep` | 3 dont récursion | 0,67 | 0,67 |
| K-C3 impact `getBodySize` | streamRequest + chaîne de 8 | 0,5 — transitif 0/8 (que des `File`) | 0,56 — transitif 1/8 (profondeur 2) |
| R-C1 `build_from_result` | 4 (search, search_parallel, files, files_parallel) | **0** + faux amont `Struct HaystackBuilder` | **0** (« No affected nodes ») |
| R-C2 `strip_dot_prefix` | `HiArgs::haystack_builder` | 0 + même faux amont | 0 |
| R-C3 impact `jaccard_index` | find_similar_names + chaîne de 6 | 0,67 — suggest, Parser::parse, puis faux `Struct Parser → new` | 0,58 — suggest |
| D-C1 `rotate_token` | login, alogin | 1 | 1 |
| D-C2 `is_same_domain` | 3 | 1 | 1 |
| D-C3 impact `salted_hmac` | 3 | 1 | 1 |
| D-C4 `escape_leading_slashes` | 2 | 1 | 1 |
| **Total** | | **6,09** | **6,81** |

Coût (commandes principales et relances) : médiane de 0,06 s et 392 jetons pour Code Explorer,
contre 0,28 s et 258 jetons pour graphify. graphify gagne de 0,7 point, entièrement sur ky ;
sur Django, les deux outils sont parfaits. Sur ripgrep, ils échouent ensemble là où l'appel
passe par une variable.

### 4.2 Chemin d'appel entre deux fonctions de fichiers différents

| Question | Code Explorer (requêtes cypher, durée) | graphify (`path`) |
|---|---|---|
| K-P1 `createRequest → getBodySize` | non trouvé (18 req., 0,3 s) — méthodes `#…` absentes | **trompeur** (contains/imports_from) |
| K-P2 `Ky.create → getRetryTimingHeader` | non trouvé (17 req.) | **trompeur** ; le vrai chemin existe dans son `graph.json` |
| K-P3 `createInstance → deepMerge` | **juste** (4 req.) | **juste** |
| R-P1 `main → flags::config::args` | non trouvé — `flags::parse()` non résolu | « No directed path found » |
| R-P2 `run → search_path` (fonction libre) | non trouvé | **trompeur**, après 2 relances |
| R-P3 `files_parallel → HaystackBuilder::build` | non trouvé (2 req.) | **trompeur** |
| D-P1 `login → get_random_string` | **juste**, 5 nœuds (55 req., 81 s) | **trompeur** ; le vrai chemin existe dans son `graph.json` |
| D-P2 `HttpRequest.get_host → is_same_domain` | **juste** (5 req., 7 s) | **juste** |
| D-P3 `render → get_template` | non trouvé — `loader.render_to_string` mal résolu | **juste** |
| D-P4 `signing.dumps → salted_hmac` | **juste**, 6 sauts (24 req., 36 s) | **trompeur** (`dumps <-contains- signing.py -imports-> salted_hmac`), après 2 relances |
| **Total** | **4 / 10**, 169 requêtes, 156 s, ≈ 11 400 jetons | **3 / 10**, 18 appels, 36 s, ≈ 390 jetons ; **6 trompeurs** |

Contrôle hors barème (`donnees/graphify-chemins-calls-seulement.txt`) : en ne suivant que les
arêtes `calls` de son propre `graph.json`, graphify aurait obtenu **5/10**, en ajoutant K-P2 et
D-P1. La donnée existe ; c'est sa commande `path`, sans filtre de relation, qui la noie.

### 4.3 Questions locales (témoin)

Les deux outils font **10/10** sur la localisation (fichier, ligne et héritage).

| | Code Explorer | graphify |
|---|---|---|
| Juste au premier appel (nom nu) | 9 / 10 — K-L1 : choisit **d'office et en silence** la méthode `RetryMarker.isRetryMarker` (l. 164) au lieu de la fonction exportée (l. 175) | 7 / 10 — K-L1, K-L2, R-L2 : **ambiguïté signalée** (code 3) avec les candidats |
| Durée médiane / jetons médians | **0,05 s** / 238 | 0,65 s / 212 |

Ni l'un ni l'autre n'affiche la signature ni le corps d'une fonction : « quels paramètres »,
« que renvoie-t-elle » demandent une lecture de fichier en plus, chez les deux.

## 5. Défauts trouvés dans Code Explorer (avec la commande qui les reproduit)

Pour toutes les commandes : `export LD_LIBRARY_PATH=<dossier de libonnxruntime>`, depuis la
racine du dépôt indexé (`code-explorer analyze --force .`).

1. **Méthodes privées ECMAScript (`#nom()`) non extraites** (TypeScript/JavaScript). Ky en a une
   trentaine dans `Ky.ts` ; leurs appels sont rattachés au nœud `File`. C'est la cause de K-C1,
   K-C3, K-P1 et K-P2.
   `cd ky && code-explorer cypher "MATCH (n) WHERE n.filePath='source/core/Ky.ts' RETURN n.name, n.label"`
   → 39 nœuds, dont `#retryCount`… en `Property`, mais aucun `#run`, `#fetch`, `#retry`.
   `code-explorer impact normalizeRetryOptions --direction upstream` → `File Ky.ts` au lieu
   de `#run`, `#calculateRetryDelay`, `#fetch`.
2. **Collision d'identifiants entre homonymes d'un même fichier** : une fonction libre et une
   méthode de même nom partagent `Function:<fichier>:<nom>`, et l'une disparaît ou les deux
   fusionnent.
   `cd ripgrep && code-explorer context search_path` → appelant `search_path` sur lui-même
   (`search.rs:347`, c'est en réalité la méthode `SearchWorker::search_path` qui appelle la
   fonction libre).
   `cd django && code-explorer cypher "MATCH (n) WHERE n.name='dumps' AND n.filePath='django/core/signing.py' RETURN n.id, n.startLine"`
   → 1 seul résultat (l. 131) : `JSONSerializer.dumps` (l. 124) n'existe pas dans le graphe.
3. **Rust : appels de méthode inter-fichiers sur une variable non résolus, et `HAS_METHOD`
   présenté comme dépendance amont.**
   `cd ripgrep && code-explorer impact build_from_result --direction upstream`
   → `Struct HaystackBuilder`, puis `Function new`. Les 4 vrais appelants de `main.rs`
   (l. 113, 184, 240, 301) manquent.
4. **Rust : appels qualifiés par un chemin de module non résolus** (`flags::parse()`,
   `crate::flags::config::args()`).
   `cd ripgrep && code-explorer cypher "MATCH (a)-[:CALLS]->(b) WHERE b.id = 'Function:crates/core/flags/config.rs:args' RETURN a.id"`
   → 0 résultat, alors que `parse_low` l'appelle (`flags/parse.rs:95`).
5. **Python : appel par attribut de module résolu vers une méthode homonyme d'une autre classe.**
   `cd django && code-explorer cypher "MATCH (a)-[:CALLS]->(b) WHERE a.id = 'Function:django/shortcuts.py:render' RETURN b.id"`
   → `Function:django/template/engine.py:render_to_string` (méthode `Engine.render_to_string`),
   alors que le code appelle `django.template.loader.render_to_string`.
6. **Fausse arête vers une fonction globale homonyme d'une méthode de chaîne.**
   `cd django && code-explorer context escape_leading_slashes` →
   `-> Function format [confiance 0.50; global @ django/utils/http.py:313]`, qui pointe vers
   `django/utils/dateformat.py:format`, alors que la ligne 313 appelle `"/%2F{}".format(…)`.
7. **`cypher` : pas de longueur variable, pas de variable de chemin, et des agrégations
   silencieusement vides.**
   `code-explorer cypher "MATCH (a)-[:CALLS*1..8]->(b) RETURN a.name"` → `Cypher parse error: Expected RBracket, got Star`.
   `code-explorer cypher "MATCH p=(a)-[:CALLS]->(b) RETURN p"` → `Expected LParen, got Ident("p")`.
   `code-explorer cypher "MATCH (a)-[r]->(b) RETURN type(r), count(*)"` → « OK 2380 results » de
   `{}` vides, au lieu d'une erreur ou d'un comptage.
   Les erreurs affichent en outre une **pile d'appels Rust** brute (`Stack backtrace: …`).
8. **Aucune commande de chemin dans la CLI ni dans le MCP** (`find_path` n'existe que dans
   `code-explorer-desktop/src/commands/graph.rs:356`). Une question de chemin coûte donc en
   moyenne 17 requêtes (jusqu'à 55), et ≈ 1,4 s par requête sur Django.
9. **Index rechargé à chaque appel de CLI** : ≈ 1 s par commande sur Django (instantané de
   106 Mo), contre 0,01 à 0,06 s sur les petits dépôts. C'est ce qui rend le parcours D-P1
   long (81 s).
10. **Homonyme choisi d'office en silence.**
    `cd ky && code-explorer context isRetryMarker` → la méthode `RetryMarker.isRetryMarker`
    (l. 164-166), avec la bonne cible reléguée sous « Other matches ». graphify, lui, refuse et
    liste les candidats.
11. **`impact` bavard et dilué** : il mélange nœuds `File`, `Class`, `TodoMarker` et fichiers
    de test. `cd ky && code-explorer impact getBodySize --direction upstream` annonce
    « 43 symbols », presque tous des fichiers, et aucun symbole au-delà de `streamRequest`.
12. **Build** : `cargo build --release` exige GTK/WebKit (bureau), et télécharge ONNX Runtime au
    moment de la compilation, même pour la CLI sans embeddings (§ 1).

Défaut relevé côté graphify, pour équilibrer : sa commande `path` ne filtre pas les relations
et présente des chemins structurels comme réponses (§ 4.2). `affected` s'arrête à 2 niveaux
par défaut (`--depth` pour aller plus loin), ce qui limite les questions d'impact.

## 6. Ce que je n'ai pas pu vérifier

- **Un dépôt Java.** Le « gros » dépôt est en Python (Django) ; aucun Java n'a été testé.
- **Le mode sémantique et les LLM.** `--embeddings`, `--llm-enrich`, `ask` et `--rerank` côté
  Code Explorer, l'extraction sémantique et le nommage des communautés côté graphify n'ont pas
  été évalués : il n'y avait ni modèle ni clé, et les deux ont tourné en mode AST pur.
- **La justesse d'un agent** utilisant ces outils (MCP, skill). Le banc mesure les réponses de
  la CLI, pas l'effet sur un agent.
- **Des jetons exacts** : approximation caractères ÷ 4, faute d'accès à l'encodage de
  `tiktoken`.
- **La parité exacte de construction.** Code Explorer a été lié dynamiquement à ONNX Runtime
  1.24.2 issu de PyPI, et non au binaire que télécharge normalement `ort-sys`. Sans effet
  attendu sur l'indexation sans embeddings, mais non prouvé.
- **La stabilité des scores** : une seule exécution par question (les questions sont
  déterministes), et seulement 30 questions. Un écart de 0,7 point sur 10 n'est pas
  statistiquement solide.
- **Le choix des cibles** n'est pas neutre : il a été fait par moi avant d'exécuter les outils,
  mais en connaissant les langages et l'existence de méthodes privées dans ky.
- **Le budget en dollars** : aucun appel facturé n'a été fait (ni LLM ni API). Le coût réel de la
  session cloud ne m'est pas visible.
