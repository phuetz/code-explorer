# Changelog

All notable changes to Code Explorer are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.3.0]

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
