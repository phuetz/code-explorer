# Code Explorer

Version 0.2.3 · [English](README.en.md) · [Guide d’installation](INSTALLATION.md) · [Site français](docs/index.fr.html)

Code Explorer construit une carte locale d’un dépôt : fichiers, symboles, imports,
appels et héritage. Sa CLI et son serveur MCP permettent de chercher une définition,
retrouver ses appelants et estimer les conséquences d’une modification, avec les
chemins et lignes à vérifier dans les sources.

Pour l’essayer en cinq minutes avec un binaire déjà construit, suivre la
[démonstration à deux fichiers](#une-démonstration-reproductible) : `analyze`
crée l’index, `query` retrouve une fonction et `impact` montre son appelant.
Le [parcours automatisé](scripts/publication-smoke.py) vérifie ces résultats et
les réponses MCP ; il ne demande ni compte ni clé API. La compilation et le
téléchargement des dépendances sont hors de ces cinq minutes.

![Du dépôt aux réponses vérifiables](docs/architecture.svg)

Le moteur est écrit en Rust et utilise tree-sitter. L’indexation, la recherche
lexicale et l’analyse d’impact fonctionnent sans clé API. Les fonctions LLM,
les embeddings et certains rendus demandent des dépendances ou services supplémentaires.
Un graphe statique reste une approximation : les appels dynamiques et les relations
non résolues doivent être vérifiés dans le code.

## Langages pris en charge

Quatorze langages sont analysés par tree-sitter : Python, JavaScript, TypeScript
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

Pour Java, `impact` suit la recherche de méthode du compilateur dans les cas courants : appel non qualifié vers la classe courante, une classe englobante ou un supertype indexé (lambdas, classes anonymes, records, enums, interfaces et classes imbriquées compris), appel sur une classe du même paquet ou importée explicitement, sur un paramètre, une variable locale ou un champ de type déclaré (dans les conditions ci-dessous), import statique explicite. Comme pour le compilateur, une méthode privée, une méthode statique d’interface ou une méthode de visibilité de paquet vue depuis un autre paquet n’est pas héritée : un import statique de même nom s’applique alors. Une méthode redéfinit ou masque celle d’un supertype quand leurs types de paramètres, effacés et lus chacun dans son propre fichier, sont les mêmes, un paramètre `int...` comptant comme `int[]` ; deux types `Arg` de paquets différents restent deux surcharges. Une méthode concrète héritée de la superclasse masque une méthode `default` d’interface de même signature ; si cette méthode de la superclasse est abstraite, les deux restent possibles et l’appel reste sans arête. Un type membre privé d’un supertype, ou de visibilité de paquet vu depuis un autre paquet, n’est pas hérité non plus : dans la sous-classe, le même nom désigne le type importé ou celui du paquet. L’arête est conservée comme candidate, à la confiance 0,5, quand un supertype extérieur au dépôt (JDK, bibliothèque) pourrait aussi porter la méthode ou donner un autre sens à un type de paramètre ; les autres arêtes Java sont à 0,85.

Limites connues pour Java :

- les surcharges d’un même fichier forment un seul nœud : `impact` sur l’une compte les appelants de toutes ; des méthodes homonymes de plusieurs types d’un même fichier partagent aussi ce nœud ;
- aucune arête n’est créée quand la classe et un de ses supertypes déclarent chacun une méthode de ce nom qui accepte le même nombre d’arguments sans la redéfinir (surcharge répartie entre plusieurs fichiers) ;
- la redéfinition d’une méthode d’une superclasse générique après substitution de son argument de type n’est pas reconnue : avec `class App extends Base<String>`, `total(String)` redéfinit `total(T)` pour javac, mais Code Explorer y voit deux surcharges et l’appel `total("article")` reste sans arête ;
- aucune arête n’est créée pour un receveur `var`, `new X().m()`, un appel chaîné (`get().m()`), un receveur de type générique, une variable de motif, de `catch` ou de ressource, un paramètre de lambda, un accesseur implicite de record, ni une méthode portant le nom d’une méthode d’`Object` ou d’`Enum` appelée avec des arguments ;
- un appel qualifié (`Classe.m()`, `champ.m()`, `paramètre.m()`) n’a d’arête que dans une classe de premier niveau, éventuellement dans une de ses lambdas, qui n’implémente aucune interface et dont la superclasse éventuelle est une classe du dépôt sans parent ; il reste sans arête dans une classe imbriquée ou anonyme, un enum, un record, une interface, ou dans un fichier qui contient un import étoile.

Un résultat nul ne garantit donc pas l’absence d’appelants.

Par rapport à la 0.2.2, la résolution Java est plus stricte et des appels que la 0.2.2 reliait restent sans arête. Sur trois dépôts mesurés le 30 novembre 2026, le nombre d’arêtes d’appel passe de 97 à 163 (Spring Petclinic), de 5 231 à 3 924 (Gson) et de 5 079 à 6 914 (Apache Commons Lang 3.14.0) ; parmi les arêtes de la 0.2.2 qui disparaissent, 13, 894 et 298 visaient la méthode que javac appelle réellement. Sur ces trois dépôts, aucune arête de la résolution Java ne pointe vers un autre fichier que celui de la méthode appelée selon javac.

Sur Linux, l’indexation complète d’Apache Commons Lang 3.14.0, historique Git exclu, atteint un pic de mémoire résidente de 184 à 188 Mio avec quatre threads et de 256 à 260 Mio avec vingt-quatre, contre 180 et 228 à 229 Mio pour la 0.2.2 (médianes de deux séries de cinq indexations alternées). Le temps processeur augmente de 27 % dans une série et de 51 à 52 % dans l’autre, avec quatre comme avec vingt-quatre threads. Ces mesures viennent d’un poste partagé à 24 cœurs, chargé pendant les séries ; seuls les rapports entre versions, mesurés en alternance, sont comparables, et ils varient d’une série à l’autre.

Le binaire Linux examiné lors de la recette exige GLIBC 2.39 ou plus ; le binaire produit par la CI doit être vérifié séparément.

Razor : la page est indexée, mais un appel d’une vue `.cshtml` vers une méthode
C# n’est pas encore relié. Pour ASP.NET, Code Explorer relève aussi contrôleurs,
vues, routes, `Web.config` et modèles EDMX. VB6, Fortran et COBOL ne font pas
partie de cette version.

## Installer la CLI

**Windows PowerShell** : suivre le [parcours Windows](INSTALLATION.md#windows-x64--archive-précompilée)
pour vérifier/extracter le ZIP, construire la CLI seule et lancer la démonstration.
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
[INSTALLATION.md](INSTALLATION.md). Ne pas remplacer un binaire pendant qu’un serveur l’utilise.

Pour construire depuis les sources, Rust ≥ 1.88 et une chaîne C/C++ sont nécessaires :

```bash
cargo build --locked --release -p code-explorer-cli
./target/release/code-explorer --version
```

Une compilation n’est pas promise en cinq minutes. Pour une cible initialement vide,
les dépendances Node et les variantes desktop, suivre [la recette à froid](docs/BUILDING-COLD.md).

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

## Connecter un agent

Indexer le dépôt puis exécuter :

```bash
code-explorer mcp-install --scope project
```

Ou configurer son client MCP pour lancer `code-explorer mcp` en stdio. Le catalogue
par défaut contient `list_repos`, `query`, `context`, `impact`, `cypher`, `search_code`
et `read_file`. `mcp --all-tools` active les outils d’analyse supplémentaires.
L’intégration installée appartient au dépôt et doit être relue avant commit.
Voir [le guide d’intégration](docs/agent-install.md).

## Ce que l’on peut vérifier

Pour les tests Rust depuis des sources neuves, voir [Tester le projet](docs/testing.md).

- Définitions et relations : `query`, `context`, `impact`, `cypher`.
- Santé de l’index : `status` et `doctor . --json`.
- Historique Git : `hotspots`, `coupling`, `ownership`, avec un vrai dépôt Git.
- Rapports et documentation : `report`, `generate docs`, `generate html`.
- Pertinence des symboles : [banc reproductible](docs/symbol-relevance.md).

`status` compare les sources au manifeste de la dernière indexation, y compris
les modifications non commitées, ajouts et suppressions. Il indique `STALE` et
le nombre de fichiers sources différents (`changed_source_files` en JSON).
Un manifeste absent/illisible ou une lecture impossible donne un état périmé
avec un compte inconnu (`null`), jamais une preuve de fraîcheur. Les sources
non suivies sont incluses ; les fichiers ignorés/exclus restent hors périmètre,
comme lors de l'indexation. Un arbre Git sale peut être frais après
`analyze --incremental`. Les fichiers hors périmètre ne sont pas comptés.

`query` recherche les noms et descriptions des symboles : le nom exact passe
en tête, les parties d'identifiant permettent `createDraft` → `handleCreateDraft`.
Ce n'est pas une recherche garantie de sous-chaînes arbitraires ni de texte
littéral. Pour les relations (`createDossier` → méthode `create`), utiliser
`context createDossier`. L'outil MCP `search_code` recherche les symboles puis,
en l'absence de résultat, le texte littéral (sensible à la casse) dans les fichiers
indexés lisibles de 1 Mio au plus. Il renvoie fichier, ligne et extrait ; les
fichiers non indexés et sensibles ne sont pas parcourus.

Le [banc des appelants Go](docs/bench/ollama-callers.md) fournit un corpus épinglé,
un oracle et les commandes de comptage. Le [résultat versionné](docs/bench/ollama-callers-results.json)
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

[Contribuer](CONTRIBUTING.md) ·
[Construction à froid](docs/BUILDING-COLD.md) · [Changelog](CHANGELOG.md) ·
[Installation](INSTALLATION.md).

## Licence

Business Source License 1.1 : usage en production autorisé pour ses propres
besoins commerciaux internes et pour les usages personnels ou non commerciaux.
L’Additional Use Grant exclut le service commercial d’intelligence de code à des
tiers et les produits ou services commerciaux dont la valeur provient
principalement de Code Explorer. Les usages hors de ce périmètre demandent une
licence commerciale. Lire [LICENSE](LICENSE) pour les conditions complètes et
la date de passage à Apache-2.0.
