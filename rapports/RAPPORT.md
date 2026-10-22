# Grand banc des concurrents de Code Explorer — 22 octobre 2026 (soir)

Extension du banc de l'après-midi (branche `rapports/cloud-ce-vs-graphify-2026-10-22`) : **mêmes 30
questions, même vérité terrain figée** (SHA-256 `8275d762…b824ec`, copiée dans `donnees/`), mêmes
dépôts aux mêmes révisions, mêmes règles de notation, même conteneur (Ubuntu 24.04, 4 cœurs,
15 Go). Quatre outils ajoutés ; aucun LLM, aucune clé, aucun appel facturé.

## Tableau final des 6 outils

| | Code Explorer | graphify | codegraph | codebase-memory-mcp | graphicle | Understand-Anything |
|---|---|---|---|---|---|---|
| Licence constatée | BUSL-1.1 | Apache-2.0 | MIT | MIT | Apache-2.0 | MIT |
| Version / commit | 0.2.1 — `75d5e50` | 0.9.94 — `c588b72d` | 1.6.2 — `08478eea` | « dev » (dernier tag `pkg/go/v0.12.1`) — `10ab613d` | 0.1.4 — `eccc97c` | 2.9.7 — `e24fcf6` |
| Sans LLM ? | oui | oui (`--code-only`) | oui | oui | oui (`--code-only`) | **non** : indexation par sous-agents LLM → **non évalué** |
| **Appelants / impact** (/10) | 6,09 | 6,81 | 8,81 | **8,97** | 6,81 | — |
| **Chemins** justes (/10) | 4 | 3 | 4 | **7** | 3 | — |
| dont **trompeurs** | **0** | 6 | **0** | 1 | 6 | — |
| **Locales** (/10) | **10** | **10** | 9 | 9 | **10** | — |
| locales justes au 1er appel | 9 | 7 | **10** | **10** | 7 | — |
| **Total** (/30) | 20,1 | 19,8 | 21,8 | **25,0** | 19,8 | — |
| Appels (30 questions) | 190 | 41 | 37 | 63 | 41 | — |
| Jetons de sortie ≈ (30 questions) | 20 214 | 7 205 | **88 580** | **5 573** | 7 205 | — |
| Index Django : temps / mémoire max | 21,1 s / 0,87 Go | 85,6 s / 1,70 Go | 37,3 s / 2,08 Go | 22,8 s / **0,69 Go** ¹ | **11,9 s** / 1,16 Go | — |

¹ mesuré par échantillonnage (voir § 2) ; `/usr/bin/time` ne voit que le client (17 Mo).

Lecture rapide :
- **codebase-memory-mcp est le plus juste** (25/30) et le plus économe en jetons. Il gagne sur les
  appelants (profondeur affichée, tests exclus par défaut, Rust résolu) et surtout sur les
  chemins (7/10, dont les deux de ky à travers les méthodes `#…`). Une seule réponse trompeuse
  (R-P3, arête `build()` mal résolue).
- **codegraph** est le seul, avec codebase-memory-mcp, à résoudre les appels Rust sur variable
  (R-C1, R-C2), et le seul à rendre **signature et code source** dans la réponse locale. Mais ses
  réponses de chemin coûtent ≈ 8 000 jetons chacune (il joint tout le code), et sa vue de
  classe ne montre pas l'héritage.
- **graphicle** se comporte exactement comme graphify (mêmes réponses, mêmes 6 chemins
  trompeurs), plus vite : médiane 0,06 s contre 0,65 s sur les locales, 0,15 s contre 1,06 s
  sur les chemins (seulement 0,20 s contre 0,28 s sur les appelants, tirés par Django), et
  7 fois plus vite à l'indexation de Django.
- **Code Explorer** reste celui qui **ne trompe jamais** sur un chemin (avec codegraph), le plus
  rapide par requête sur les petits dépôts, et le seul avec graphify/graphicle à afficher
  l'héritage ; il est **dernier sur les appelants Rust et TypeScript** et le **plus cher en
  appels** pour un chemin (pas de commande de chemin).

## 1. Installation (depuis la source officielle)

| Outil | Source | Construction | Remarques |
|---|---|---|---|
| codegraph | `github.com/colbymchenry/codegraph` | `npm ci && npm run build` (50 s, Node 22.22.2) | **Télémétrie active par défaut** vers `telemetry.getcodegraph.com` et vérification de mise à jour via `api.github.com` : coupées pour tout le banc par `DO_NOT_TRACK=1 CODEGRAPH_TELEMETRY=0 CODEGRAPH_NO_UPDATE_CHECK=1`. Noyau Rust optionnel non construit (pipeline wasm). |
| codebase-memory-mcp | `github.com/DeusData/codebase-memory-mcp` | `make -f Makefile.cbm cbm -j4` (403 s, gcc) | Tout est vendu (grammaires, SQLite, vecteurs `nomic` 31 Mo) ; binaire de 302 Mo ; aucune requête réseau. `--version` affiche « dev ». `SECURITY.md` décrit une vérification de mise à jour que le code dit avoir supprimée (`src/daemon/application.c:71-82`). |
| graphicle | `github.com/Graphicle-AI/graphicle` | `python3 crates/graphicle/tools/prepare_parser_sources.py` (télécharge 36,6 Mo depuis une release GitHub de `xberg-io/tree-sitter-language-pack`, SHA-256 vérifié, 545 Mo décompressés) puis deux `cargo build --release --locked` (1 832 s au total) | `GRAPHICLE_NO_UPDATE_NOTIFIER=1` pour couper la vérification quotidienne. CLI quasi identique à celle de graphify (c'en est le portage Rust annoncé). |
| Understand-Anything | `github.com/Egonex-AI/Understand-Anything` | `corepack` + `pnpm install --frozen-lockfile && pnpm -r build` (60 s, rc=0) | **Pas de CLI d'indexation** : `/understand` est une *skill* exécutée par un agent hôte, qui lance des sous-agents LLM (`skills/understand/SKILL.md:263`, `:341`) ; les arêtes `calls` inter-fichiers y sont **inférées par le LLM** (`agents/file-analyzer.md:268` : « infer from imports + function names when confident »). Mode sans LLM impossible ⇒ **non utilisé**, conformément à la consigne. |

## 2. Indexation

Chaque outil a sa propre copie des dépôts. Une première indexation (journal complet), puis
3 répétitions forcées ; **médianes des répétitions** (`donnees/indexation/repetitions.tsv`).
Commandes : `codegraph init . -y` puis `codegraph index .` ; `codebase-memory-mcp cli
index_repository '{"repo_path": …}'` avec cache vidé avant chaque essai ; `graphicle graph
extract <dépôt> --code-only [--force]`.

| Dépôt | Code Explorer | graphify | codegraph | codebase-memory-mcp ¹ | graphicle |
|---|---|---|---|---|---|
| ky — temps / mémoire / index | 4,82 s / 298 Mo / 5,5 Mo | 2,58 s / 94 Mo / 0,7 Mo | 5,44 s / 332 Mo / 6,5 Mo | 2,29 s / 133 Mo / 6,7 Mo | **0,47 s / 72 Mo / 0,7 Mo** |
| ripgrep | 1,12 s / **80 Mo** / 13,8 Mo | 2,85 s / 98 Mo / 8,0 Mo | 4,21 s / 364 Mo / 13,6 Mo | 2,79 s / 200 Mo / 23,1 Mo | **0,59 s** / 112 Mo / 8,0 Mo |
| django | 21,1 s / 867 Mo / 258 Mo | 85,6 s / 1 704 Mo / **146 Mo** | 37,3 s / 2 084 Mo / 162 Mo | 22,8 s / **691 Mo** / 259 Mo | **11,9 s** / 1 156 Mo / 165 Mo |
| nœuds / arêtes django | 47 589 / 197 101 | 50 524 / 121 247 | 58 295 / 180 315 | 64 161 / 301 730 | 50 492 / 121 019 |

¹ **Piège de mesure** : pour codebase-memory-mcp, `/usr/bin/time -v` rapporte 17 Mo quelle
que soit la taille du dépôt — le travail est fait par un processus issu d'un `fork()`
(`src/main.c:531`) que `time` ne compte pas. La mémoire indiquée est le pic de RSS de **tous**
ses processus, échantillonné à 5 Hz (`donnees/indexation/cbm-rss-echantillonne.tsv`,
`donnees/scripts/rss_sample.py`). Contre-vérification sur Django : l'échantillonnage donne
2,19 Go pour codegraph et 1,07 Go pour graphicle, cohérents avec `time -v` (2,08 / 1,16 Go).

## 3. Protocole des questions

Identique à l'après-midi : une commande principale par outil et par type, **fixée avant de voir
les réponses** ; relances (≤ 2) seulement si l'outil signale une ambiguïté ou choisit d'office un
homonyme, avec la syntaxe que l'outil propose ; jetons ≈ caractères ÷ 4.

| Type | codegraph | codebase-memory-mcp | graphicle |
|---|---|---|---|
| appelants / impact | `impact X` (secondaire `callers X`) | `cli trace_path {"function_name": X, "direction": "inbound", "depth": 3}` | `graph affected X` (secondaire `graph explain X`) |
| chemin | `explore A B` (section « Flow ») | pas d'outil de chemin et pas de variable de chemin (`RETURN p` refusé), mais motifs à k sauts acceptés : `cli query_graph` avec `(a)-[:CALLS]->(x1)…->(b)` pour k = 1…8 jusqu'au premier résultat (`donnees/scripts/cbm_path.py`) | `graph path A B` |
| local | `node X` (secondaire `query X`) | `cli search_graph {"name_pattern": X}` | `graph explain X` |

Les commandes et sorties de Code Explorer et graphify sont celles de l'après-midi, non rejouées
(`donnees/brut-ce-graphify/`, `donnees/metriques-ce-graphify.tsv`).

## 4. Résultats par type de question

### 4.1 Appelants / impact (barème : rappel des appelants directs ; impact = ½ direct + ½ chaîne transitive)

| Q | CE | graphify | codegraph | cbm | graphicle |
|---|---|---|---|---|---|
| K-C1 `normalizeRetryOptions` (4 directs) | 0,25 | 1 | 1 | 1 | 1 |
| K-C2 `cloneDeep` | 0,67 | 0,67 | 0,67 | 0,67 | 0,67 |
| K-C3 impact `getBodySize` | 0,50 | 0,56 | 0,56 | **0,63** | 0,56 |
| R-C1 `build_from_result` | 0 | 0 | **1** | **1** | 0 |
| R-C2 `strip_dot_prefix` | 0 | 0 | **1** | **1** | 0 |
| R-C3 impact `jaccard_index` | **0,67** | 0,58 | 0,58 | **0,67** | 0,58 |
| D-C1…D-C4 (Django) | 4 | 4 | 4 | 4 | 4 |
| **Total** | 6,09 | 6,81 | 8,81 | **8,97** | 6,81 |
| Jetons médians / question | 392 | 258 | 204 | **102** | 258 |

Remarques : codegraph `impact` groupe par fichier **sans profondeur** (appelants directs et
transitifs mêlés, ex. `run` listé avec les 4 appelants de `build_from_result`) ;
codebase-memory-mcp donne le saut (`hop`) de chaque appelant et exclut les tests par défaut.

### 4.2 Chemins d'appel inter-fichiers

| Q | CE | graphify | codegraph | cbm | graphicle |
|---|---|---|---|---|---|
| K-P1 `createRequest → getBodySize` | ✗ | trompeur | ✗ | **✓** (8 nœuds, 7 requêtes) | trompeur |
| K-P2 `Ky.create → getRetryTimingHeader` | ✗ | trompeur | ✗ (« frontière dynamique ») | **✓** | trompeur |
| K-P3 `createInstance → deepMerge` | ✓ | ✓ | ✓ | ✓ | ✓ |
| R-P1 `main → config::args` | ✗ | ✗ | ✗ | ✗ | ✗ |
| R-P2 `run → search_path` | ✗ | trompeur | ✗ (flux hors sujet) | ✗ | trompeur |
| R-P3 `files_parallel → HaystackBuilder::build` | ✗ | trompeur | **✓** (après relance) | **trompeur** ² | trompeur |
| D-P1 `login → get_random_string` | ✓ | trompeur | ✗ | ✓ | trompeur |
| D-P2 `get_host → is_same_domain` | ✓ | ✓ | ✓ | ✓ | ✓ |
| D-P3 `render → get_template` | ✗ | ✓ | ✓ (après relance) | ✓ | ✓ |
| D-P4 `signing.dumps → salted_hmac` | ✓ | trompeur | ✗ (« frontière dynamique ») | ✓ | trompeur |
| **Justes / trompeurs** | 4 / 0 | 3 / 6 | 4 / 0 | **7** / 1 | 3 / 6 |
| Appels / jetons (10 questions) | 169 / 11 440 | 18 / 390 | 17 / **80 408** | 43 / 3 227 | 18 / 390 |

² `files_parallel` appelle `args.path_printer_builder().build(…)` (`crates/core/main.rs:281`),
c'est-à-dire `PathPrinterBuilder::build` ; codebase-memory-mcp l'a résolu en
`HaystackBuilder.build` — arête fausse, chemin présenté comme réponse.

### 4.3 Locales (témoin)

Tous localisent correctement les 10 définitions. codegraph et codebase-memory-mcp perdent 0,5
sur chacune des deux classes (K-L3, D-L3) : bonne ligne mais **héritage non affiché**. En
revanche ils sont justes **au premier appel 10 fois sur 10** : face à un homonyme, codegraph
renvoie toutes les définitions **avec signature et source**, codebase-memory-mcp les liste avec
leurs lignes — là où Code Explorer en choisit une en silence (K-L1) et graphify/graphicle
refusent (code 3).

## 5. Où un concurrent bat Code Explorer — avec la commande exacte

Pour toutes les commandes : variables du banc (`DO_NOT_TRACK=1 CODEGRAPH_TELEMETRY=0
CODEGRAPH_NO_UPDATE_CHECK=1 GRAPHICLE_NO_UPDATE_NOTIFIER=1`), depuis la racine du dépôt indexé ;
`<projet>` = nom donné par `codebase-memory-mcp cli list_projects`.

| Cas | Code Explorer (commande, résultat) | Le concurrent qui gagne (commande exacte, résultat) |
|---|---|---|
| Appelants de méthodes privées TS (K-C1) | `code-explorer impact normalizeRetryOptions --direction upstream` → constructor seul + `File Ky.ts` | `codebase-memory-mcp cli trace_path '{"project":"<projet>","function_name":"normalizeRetryOptions","direction":"inbound","depth":3}'` → `#run`, `#fetch`, `#calculateRetryDelay`, `constructor` au saut 1 (aussi `codegraph impact normalizeRetryOptions`) |
| Appelants Rust via variable (R-C1) | `code-explorer impact build_from_result --direction upstream` → faux amont `Struct HaystackBuilder` | `codegraph impact build_from_result` → `search`, `search_parallel`, `files`, `files_parallel` (aussi `trace_path` de cbm) |
| Idem (R-C2) | `code-explorer impact strip_dot_prefix --direction upstream` → faux amont | `codebase-memory-mcp cli trace_path '{"project":"<projet>","function_name":"strip_dot_prefix","direction":"inbound","depth":3}'` → `HiArgs.haystack_builder` (saut 1) |
| Impact transitif TS (K-C3) | `code-explorer impact getBodySize --direction upstream` → 43 « symboles », presque tous des fichiers | `trace_path … "getBodySize" … "depth":3` (cbm) → `streamRequest`, `#wrapRequestWithUploadProgress`, `#fetch` |
| Chemin TS à travers `#…` (K-P1) | parcours `cypher` 1 saut : non trouvé (18 requêtes) | `codebase-memory-mcp cli query_graph '{"project":"<projet>","query":"MATCH (a {name:'createRequest', file_path:'source/index.ts'})-[:CALLS]->(x1)-[:CALLS]->(x2)-[:CALLS]->(x3)-[:CALLS]->(x4)-[:CALLS]->(x5)-[:CALLS]->(x6)-[:CALLS]->(b {name:'getBodySize', file_path:'source/utils/body.ts'}) RETURN a.qualified_name, x1.qualified_name, x2.qualified_name, x3.qualified_name, x4.qualified_name, x5.qualified_name, x6.qualified_name, b.qualified_name LIMIT 1"}'` → chemin exact (7ᵉ requête de l'approfondissement) |
| Chemin TS (K-P2) | non trouvé (17 requêtes) | même forme à 4 sauts : `(a {name:'create', file_path:'source/core/Ky.ts'})-[:CALLS]->(x1)-[:CALLS]->(x2)-[:CALLS]->(x3)-[:CALLS]->(b {name:'getRetryTimingHeader', file_path:'source/core/retry-timing.ts'})` → `create → #run → #retryFromError → #calculateRetryDelay → getRetryTimingHeader` |
| Chemin Rust (R-P3) | non trouvé (2 requêtes) | `codegraph explore files_parallel HaystackBuilder::build` → `files_parallel → build_from_result → build` |
| Chemin Python par attribut de module (D-P3) | non trouvé (`loader.render_to_string` mal résolu) | `codegraph explore shortcuts.render loader.get_template`, ou cbm `query_graph` à 2 sauts, ou `graphicle graph path "django/shortcuts.py::render()" "django/template/loader.py::get_template()"` → `render → render_to_string → get_template` |
| Coût d'un chemin trouvé (D-P1) | 55 requêtes `cypher`, 81 s, ≈ 5 200 jetons | cbm : 4 requêtes, 7,3 s, ≈ 310 jetons |
| Homonyme à la question locale (K-L1) | `code-explorer context isRetryMarker` → la mauvaise (méthode l. 164), en silence | `codegraph node isRetryMarker` → les 2 définitions avec source ; `codebase-memory-mcp cli search_graph '{"project":"<projet>","name_pattern":"isRetryMarker"}'` → les 2 avec lignes |
| Signature dans la réponse locale (K-L2…) | `code-explorer context limitResponseSize` → lignes, pas de signature | `codegraph node limitResponseSize` → `(response: Response, request: Request, maxResponseSize: number): Response` + code |
| Indexation (tous dépôts) | Django 21,1 s ; ky 4,82 s | `graphicle graph extract <dépôt> --code-only` → Django 11,9 s ; ky 0,47 s |
| Mémoire d'indexation Django | 867 Mo | codebase-memory-mcp : 691 Mo (échantillonné) |
| Jetons par question d'appelants | médiane 392 | cbm `trace_path` : médiane 102 |

Où Code Explorer garde l'avantage sur **chacun** des quatre :
- face à **graphify et graphicle** : zéro chemin trompeur (contre 6), D-P1 et D-P4 justes ;
- face à **codegraph** : chemins D-P1 et D-P4 (codegraph s'arrête à des « frontières
  dynamiques »), héritage affiché, réponses 30 à 100 fois plus courtes sur les chemins
  (≈ 1 100 jetons/question contre ≈ 8 000) ;
- face à **codebase-memory-mcp** : aucun chemin faux (cbm : R-P3), héritage affiché, latence par
  requête 10 à 20 fois plus faible sur les petits dépôts (0,02–0,06 s contre ≈ 1 s, cbm passant
  par son démon) ;
- face à **tous** : indexation de ripgrep la plus légère en mémoire des six (80 Mo ; graphicle
  reste plus rapide en temps, 0,59 s contre 1,12 s).

## 6. Défauts relevés chez les concurrents (pour équilibrer)

- **codebase-memory-mcp** : arête fausse par résolution de méthode sur le seul nom
  (`files_parallel → HaystackBuilder.build`, cf. note ²) ; mémoire invisible pour `time`
  (processus forké) ; `--version` = « dev » ; `RETURN p` refusé (`expected token type 66, got 85`) ;
  passer le JSON en argument est annoncé comme déprécié ; `SECURITY.md` contredit le code.
- **codegraph** : télémétrie **activée par défaut** ; `explore` joint tout le code source
  (≈ 8 000 jetons par question de chemin, 25 000 caractères sur Django) ; « frontières
  dynamiques » qui coupent les chemins K-P2 et D-P4 ; aucune signalisation d'ambiguïté pour
  `explore` (`main`, `build`, `render` pris en silence) ; héritage absent de la vue de classe ;
  `impact` sans profondeur.
- **graphicle / graphify** : `path` sans filtre de relation ⇒ 6 chemins structurels présentés
  comme réponses ; ambiguïtés qui exigent jusqu'à 2 relances.
- **Understand-Anything** : graphe d'appels inféré par LLM, non reproductible et non évaluable
  hors agent.

## 7. Ce que je n'ai pas pu vérifier

- **Understand-Anything** : aucune réponse mesurée (LLM obligatoire, exclu par la consigne).
- **Les modes sémantiques et LLM** des autres outils (embeddings de codebase-memory-mcp,
  `ask` de graphicle, noyau Rust optionnel de codegraph, enrichissement LLM de Code Explorer).
- **Les serveurs MCP** : seules les CLI ont été évaluées ; codegraph n'expose par défaut que
  `codegraph_explore` en MCP, ce qui changerait l'expérience d'un agent.
- **L'effet sur la justesse d'un agent** : le banc mesure les réponses des outils, pas un agent.
- **La stabilité statistique** : 30 questions, une exécution par question ; des écarts d'un ou
  deux points ne sont pas significatifs. Le choix des cibles a été fait avant l'arrivée de ces
  quatre outils, ce qui l'immunise contre eux, mais pas contre les biais de langage (pas de Java).
- **La parité de mesure mémoire** : échantillonnage à 5 Hz pour codebase-memory-mcp contre
  `getrusage` pour les autres ; un pic plus bref que 200 ms peut lui échapper.
- **Des jetons exacts** (approximation caractères ÷ 4).
- **Le coût cloud réel** de la session (non visible) ; aucun appel facturé n'a été fait.
