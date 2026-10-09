# Changelog

All notable changes to Code Explorer are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- **`code-explorer report --audit` / `--format html|md|pdf|json`** — rapport d'audit autonome pour consultant : périmètre,
  synthèse, points chauds, cycles, couplage, propriété agrégée (aucun nom d'auteur), code mort « à confirmer »,
  complexité, plan d'action, section confirmés / à confirmer pilotée par un fichier d'annotations JSON. Un seul fichier
  HTML imprimable, sans script ni ressource externe, produit par le gabarit de `generate pdf`. Voir
  [docs/AUDIT-REPORT.md](docs/AUDIT-REPORT.md).
- `--include-third-party` sur `analyze`, `report`, `coverage`, `hotspots`, `coupling`, `ownership` ; `coupling --since`.

### Changed
- Un fichier écarté automatiquement du périmètre n'« évapore » plus ses symboles : il porte le statut « exclu, à valider »
  (JSON `scope.excluded_to_validate_total` / `_symbols`, statut et nombre de symboles par fichier), avec son nombre et sa
  liste dans la synthèse, le périmètre et l'annexe B, et une action de plan pour les valider.
- Cycles : la mention « appels retrouvés dans le code » est **restreinte aux appels directs** `Nom(…)` entre deux
  méthodes d'une même classe C#, dans un même fichier, dont la classe et toutes les classes de base sont lues dans le
  dépôt. Un appel par récepteur (`this`, variable, champ, propriété, nom de classe comme `Base.Calculator`, expression),
  une classe qui hérite d'un type hors du dépôt (`System.Random`) ou d'un type du dépôt déclaré dans un autre espace de
  noms, une classe partielle, une surcharge de la cible, un `#if`, `[Conditional]`, un identifiant écrit avec un
  échappement Unicode, ou un autre langage que le C# laissent le cycle « suspect », hors de l'action de décision du
  plan. Les chaînes C# interpolées dont les trous contiennent des chaînes, et les chaînes brutes, ne masquent plus le
  code qui les suit. La lecture reste lexicale : elle ne résout aucun type, elle refuse ce qui en dépend.
- Le contrat du rapport d'audit est **restreint à ce qu'un test nommé exécute** : `docs/AUDIT-REPORT.md`, § Contrat (garanties `G`, cas non couverts `N`), vérifié par `tests/audit_contract.rs`. « Existence prouvée » devient « appels retrouvés dans le code », et la colonne « Preuve » de l'annexe B « Indice constaté ».
- Les bibliothèques embarquées, le code minifié et le code généré sont écartés par défaut des analyses de code mort,
  de points chauds, de couplage, de propriété et de complexité lorsqu'un **indice lexical** est constaté (bannière de
  bibliothèque, manifeste `packages.config` / `libman.json` / `package.json`, déclaration en tête de fichier, forme
  minifiée d'une bibliothèque reconnue, dossier d'un gestionnaire de paquets). La liste des fichiers écartés et
  l'indice de chacun sont dans le rapport ; `--include-file` / `--exclude-file` / `.codeexplorer/third-party.json`
  corrigent le périmètre. Sur ContosoUniversity (MVC 5), 548 des 573 candidats au code mort étaient du jQuery embarqué.
- Un nom, une longue ligne, un en-tête de licence maison ou un commentaire du corps n'écartent pas un fichier (exemples
  exécutés listés dans `docs/AUDIT-REPORT.md`, § Contrat, G6) ; **cas connus non couverts** : un commentaire
  d'adaptation versionné et licencié qui commence par le nom d'une bibliothèque est écarté par défaut, mais listé « exclu, à valider » (N1).
- LibMan : seuls les fichiers que `libman.json` déclare (`files`) sont reconnus, pas leurs voisins d'une destination
  partagée. Un fichier ajouté depuis l'indexation suspend les indices forts et les cycles « retrouvés » ; `report --redact-notes` retire les adresses des notes.
- Bannière de bibliothèque : annonce du nom + version + licence, jamais une phrase de remarque, et la version doit suivre
  **immédiatement** le nom (`Lodash 4.17.21`, `jQuery v3.7.1`) : « Lodash compatibility layer for Acme release 1.2.3 »
  porte la version d'Acme.
- Le plan d'action respecte les annotations (`false_positive` retire le constat), ne présente plus un cycle « retrouvé »
  comme un défaut, et ne s'appuie que sur des fichiers à jour : l'index est comparé aux empreintes de l'indexation et
  les appels sont cherchés hors commentaires et chaînes.
- Le rapport d'audit classe les candidats au code mort par indice (privé et nom cité nulle part ailleurs : fort) et ne
  recommande que les cycles dont chaque arête est retrouvée dans le code.

### Fixed
- `analyze` écrit `meta.json` (commit, date) en dernier : une analyse morte sur l'état global en lecture seule
  laissait `status` dire « up-to-date » sur l'ancien graphe.
- `status` annonçait « INDEXED » pour un index sans instantané du graphe (analyse interrompue) ; il dit maintenant
  « INCOMPLETE ».
- `report` sans historique git donnait la note A (100/100) ; il indique maintenant « N/A ».
- Le script mermaid du PDF/HTML autonome utilisait `window.__code-explorerMermaidReady`, un identifiant JavaScript
  invalide (reste d'un renommage) qui faisait échouer tout le bloc ; renommé `__codeExplorerMermaidReady`.

## [0.2.1] - 2026-09-16

### Added
- Skill Grok « code-explorer » (`skills/grok/`, copie dans le crate `code-explorer-cli`) et installateur idempotent `scripts/install-grok-skill.sh` (`--target grok|codex`, préserve les fichiers personnalisés, `--force` avec sauvegarde) avec ses tests (`scripts/test-install-grok-skill.sh`). Auteur : Grok 4.6.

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
