# Code Explorer

[English](README.md) · [Plaquette de deux pages (PDF)](docs/plaquette/code-explorer.fr.pdf)

« Qu’est-ce qui casse si je modifie cette fonction ? » Code Explorer dresse une carte de votre code (fichiers, fonctions, imports, appels) et répond avec les noms, les fichiers et les lignes à vérifier. Vous pouvez l’interroger vous-même, ou laisser votre agent de code le faire.

L’analyse, la recherche et l’impact tournent sur votre ordinateur, sans compte ni clé d’API.

![Code Explorer lit vos fichiers, construit un graphe des symboles et des appels, et répond en ligne de commande ou par MCP](docs/plaquette/code-explorer.fr.webp)

## Essayer sur deux fichiers

```bash
mkdir ce-demo && cd ce-demo
printf 'def normalize_name(name):\n    return name.strip().lower()\n' > names.py
printf 'from names import normalize_name\n\ndef find_product(name):\n    return normalize_name(name)\n' > shop.py
code-explorer analyze . --skip-git
code-explorer impact normalize_name --direction upstream
```

La réponse donne la fonction qui dépend de `normalize_name`, dans un autre fichier :

```text
Upstream (called by / potentially impacted if modified):
  Depth 1 (1 nodes):
    Function find_product (shop.py:3)
  Total potentially impacted: 1 symbols
```

Sur un vrai projet, cela évite beaucoup de tri. Dans le code Rust de Code Explorer lui-même (`crates/`), une recherche de texte sur `find_cycles` renvoie 42 lignes dans 12 fichiers. `code-explorer impact find_cycles --direction upstream` donne ses 8 appelants directs, puis les fonctions qui les appellent.

## Installer

Il faut [Rust](https://rustup.rs) 1.88 ou plus récent et un compilateur C/C++.

```bash
cargo install --locked --git https://github.com/phuetz/code-explorer code-explorer-cli
```

Certaines versions proposent aussi des archives prêtes à l’emploi sur la [page des versions](https://github.com/phuetz/code-explorer/releases). Consultez le [guide d’installation](INSTALLATION.md) pour Windows et Ubuntu.

## Utiliser

| Commande | Ce qu’elle fait |
|---|---|
| `code-explorer analyze .` | Dresse la carte du projet courant |
| `code-explorer query normalize_name` | Trouve une fonction, une classe ou un fichier par son nom |
| `code-explorer context normalize_name` | Montre qui l’appelle et ce qu’elle appelle |
| `code-explorer impact normalize_name` | Montre ce qu’une modification peut toucher |
| `code-explorer status` | Dit si la carte est à jour |

Après avoir modifié votre code, lancez `code-explorer analyze . --incremental`. Dans un dépôt Git, lancez une fois `code-explorer hook install` pour que cela se fasse après chaque commit. Un agent connecté par `code-explorer mcp --allow-update` peut le demander lui-même, avec l’outil `update_index`.

La carte est rangée dans `.codeexplorer/`, dans votre projet. Ajoutez ce dossier à votre `.gitignore`.

## Connecter votre agent

```bash
code-explorer mcp-install --detect
```

Cette commande repère les agents installés sur votre ordinateur et ajoute Code Explorer à leurs réglages MCP : Claude Code, Claude Desktop, Codex, Cursor, VS Code, Windsurf, Gemini CLI, OpenCode, Antigravity et Code Buddy. Chaque fichier modifié est d’abord sauvegardé avec le suffixe `.bak`. Ajoutez `--dry-run --json` pour voir les changements sans les faire.

Redémarrez votre agent, puis demandez-lui : « Qu’est-ce qui casse si je modifie `normalize_name` ? »

## Langages

- **Appels suivis d’un fichier à l’autre :** Python, JavaScript, TypeScript, Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby et Swift.
- **Appels suivis à l’intérieur d’un fichier :** Bash, Scala et SQL.
- **Partiel ou expérimental :** Razor, Terraform, Rattle, COBOL, VB6/VBA et Fortran.

Le [guide complet](docs/GUIDE.fr.md) donne la couverture mesurée de chaque langage.

## Limites

- **La carte est une approximation.** Certains appels ne se décident qu’à l’exécution du programme, et la carte peut les manquer. Une réponse vide ne prouve pas qu’une fonction est inutilisée.
- **La carte vieillit.** `code-explorer status` affiche `STALE` quand vos fichiers ont changé depuis la dernière analyse.
- **Les fonctions d’IA sont facultatives.** Des commandes comme `ask` peuvent envoyer du code au fournisseur que vous configurez.

## En savoir plus

[Guide complet](docs/GUIDE.fr.md) · [Connecter un agent, pas à pas (anglais)](docs/agent-install.md) · [Tests](docs/testing.md) · [Journal des versions](CHANGELOG.md) · [Contribuer (anglais)](CONTRIBUTING.md)

## Licence

Business Source License 1.1. Vous pouvez utiliser Code Explorer à titre personnel ou non commercial, et au sein de votre propre entreprise, y compris en production. Il faut une licence commerciale pour le proposer comme service à des tiers, ou pour vendre un produit dont la valeur vient principalement de lui. Le fichier [LICENSE](LICENSE) donne les conditions exactes et la date de passage à Apache-2.0.
