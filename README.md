# Code Explorer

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

## Installer la CLI

**Cette branche prépare la version 0.3.0 ; elle ne constitue pas une release publiée.**
Le chemin rapide ci-dessous vise un binaire précompilé Linux x86-64, une fois
l’archive publiée. L’objectif est une installation en moins de cinq minutes,
hors téléchargement ; ce délai n’est pas une mesure du téléchargement GitHub.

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
lorsque l’attestation de cette release est disponible. Windows et macOS ont leurs
archives dédiées dans le même workflow ; leur qualification native reste à terminer
pour cette candidate. Ne pas remplacer un binaire pendant qu’un serveur l’utilise.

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
un oracle et les commandes de comptage. Résultat historique de la **release 0.2.1**,
pour une seule question sur le dépôt Ollama :

| Texte compté | Jetons (`o200k_base`) |
|---|---:|
| Réponse MCP `context` | 2 071 |
| Lecture complète des fichiers repérés | 153 705 |
| grep seul | 1 100 |

Aucune session d’agent n’a été mesurée. Ces textes apportent des informations
différentes ; lire des extraits peut coûter moins que la réponse MCP. Ces nombres
ne sont pas ceux de la candidate courante et ne démontrent aucun gain universel.
La commande de reproduction, après préparation du corpus décrite dans le document :

```bash
python3 scripts/bench-ollama-callers.py _qa/ollama-callers/source \
  --binary _qa/ollama-callers/release/code-explorer --output _qa/ollama-callers/results
```

## Limites connues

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

## Développement et publication

[Contribuer](CONTRIBUTING.md) · [Qualification](QUALITE.md) ·
[Construction à froid](docs/BUILDING-COLD.md) · [Changelog](CHANGELOG.md) ·
[Plan de publication](PLAN-PUBLICATION.md).

## Licence

Business Source License 1.1. Les conditions exactes, notamment l’Additional Use
Grant et la date de changement de licence, figurent dans [LICENSE](LICENSE).
Ce dépôt n’annonce pas une autorisation générale ni une interdiction générale
de tout usage commercial : lire la clause complète applicable à son usage.
