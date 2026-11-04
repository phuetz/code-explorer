# Changelog

All notable changes to Code Explorer are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.3.0] - Non publiée

Candidate préparée le 4 novembre 2026. Les limites ci-dessous font partie de
cette version ; cette préparation ne qualifie pas une distribution stable.

### Nouveautés

- Rapport d’audit autonome (`report --audit`, HTML, Markdown, PDF ou JSON) :
  périmètre explicite, cycles, points chauds, couplage, complexité et candidats
  au code mort. Les annotations permettent de marquer les faux positifs.
  La propriété est agrégée sans nom d’auteur. Les indices restent à confirmer :
  voir le [contrat testé et ses cas non couverts](docs/AUDIT-REPORT.md).
- Le périmètre des analyses distingue le code du dépôt, les bibliothèques
  embarquées et le code généré. Les exclusions restent visibles avec leur motif
  et leurs symboles ; `--include-third-party` permet de les réintégrer.
- Exports DOCX et PDF avec diagrammes Mermaid locaux. Le paquet Windows peut
  embarquer Playwright 1.59.1 et Chromium pour une installation hors ligne ;
  Node.js reste un prérequis. Voir les [instructions Windows](docs/windows-export.md).
- `doctor --secrets` vérifie un aller-retour de chiffrement synthétique en
  mémoire. Sous Windows, un refus DPAPI code 5 donne un diagnostic et un échec
  explicite ; aucun repli vers un stockage en clair n’est autorisé.

### Corrections

- Les appels non résolus ne sont plus reliés à des homonymes d’une autre
  famille de langages. `impact --depth` borne la traversée ; l’expansion par
  propriétaire est optionnelle. `context` et `impact` acceptent `--exclude-tests`.
- `search_code` indique les nombres totaux d’appelants et de fonctions appelées,
  ainsi que la troncature des listes. Les constantes sont recherchables.
- Cypher expose les métadonnées des arêtes et les parcours de longueur bornée ;
  les propriétés TodoMarker acceptent aussi `file`, `line` et `text`.
- `status` accepte un chemin de dépôt. La fermeture anticipée du lecteur de
  sortie standard termine le CLI silencieusement avec le code 0.
- Les exemples de marque emploient un domaine fictif. Le test HTTP du chat
  prépare son HOME temporaire hors du dépôt et résout le binaire depuis son
  fichier source, avec prise en compte de `CARGO_TARGET_DIR`.

- Résolution C# des appels par récepteur explicitement typé, liens de méthodes
  d’interface et conservation de l’arité des génériques. Les surcharges encore
  ambiguës conservent des candidats à faible confiance.
- Comparaisons Cypher `<`, `>`, `<=`, `>=` et nombres signés ; un entier hors
  plage est signalé au lieu de disparaître de la requête.
- Les arguments vides de `search_code` et `impact` sont rejetés avant la
  résolution du dépôt. La persistance du graphe préserve une destination
  invalide en cas d’échec ; la fraîcheur de l’index ne dépend plus du réglage
  Git `core.autocrlf` de l’utilisateur.
- Les listes ordonnées HTML/PDF conservent leurs numéros explicites, y compris
  après les questions en sous-puces du parcours de lecture. Les sous-puces sont
  imbriquées dans leur entrée. Les listes indépendantes peuvent repartir à 1.
- Les exports retirent la navigation entre pages du document imprimé. Le DOCX
  dispose de numérotations indépendantes et de cartes pour les tableaux larges.
  La pagination dépend toujours du contenu et du logiciel de lecture.

### Sécurité et compatibilité

- **Changement de comportement :** `serve` demande
  `CODE_EXPLORER_HTTP_TOKEN`, y compris sur la boucle locale. L’option
  `--insecure-no-auth` est réservée à la boucle locale. Les lanceurs fournis
  génèrent un jeton par session.
- Une clé LLM sauvegardée n’est pas réutilisée après un changement d’URL du
  fournisseur ; `config test` n’en affiche aucun caractère. Les adresses des
  auteurs Git ne sont plus sérialisées dans les résultats de propriété.
- Les accès aux brouillons et à la documentation sont bornés à leurs racines ;
  le Markdown brut et les URL sont filtrés. Les requêtes de base de données
  passent par une garde de lecture seule.
- Les exports restreignent les accès réseau et fichiers de Chromium. Son bac
  à sable est actif par défaut. Les variables de désactivation documentées
  restent des choix explicites de l’opérateur.
- La configuration est enregistrée avec des droits restreints sous Unix et
  protégée par DPAPI sous Windows. La disponibilité réelle de DPAPI reste
  soumise à la réserve suivante.

### Qualification et réserves connues

- **Windows :** les exports DOCX/PDF ont été exécutés sur un paquet candidat
  debug, avec Playwright et Chromium embarqués et le bac à sable actif.
  Cela ne qualifie ni un installeur Tauri ni les futurs binaires de release.
- **DPAPI interactif non validé :** les essais Windows en session SSH ont
  échoué avec le code OS 5. Il reste à exécuter `doctor --secrets` dans la
  session interactive du même utilisateur avec son profil chargé. Les fonctions
  de sauvegarde de secrets ne sont pas qualifiées dans cette situation.
- **macOS non exécuté :** aucune recette native ni aucun artefact macOS n’est
  qualifié par cette préparation.
- **Artefacts non signés :** le paquet candidat Windows n’est pas signé. La CI
  prévoit des sommes SHA-256, des attestations et une release en brouillon ;
  cette chaîne et les artefacts qui en sortiront restent à vérifier.
- **Dépendances npm :** le dernier audit réussi du 3 novembre compte
  12 dépendances modérées dans le chat et 12 dans l’interface bureau, liées à
  minimatch dans les outils ESLint. Les audits sans dépendances de développement
  et celui de Nexus donnaient zéro. Le rejeu du 4 novembre n’a pas pu joindre
  le registre npm (résolution DNS) : ces chiffres ne sont pas un audit actuel.
  Aucune correction forcée ni rétrogradation d’ESLint n’a été appliquée.
- La correction des listes a été vérifiée par les tests du convertisseur HTML ;
  le rendu PDF Windows de cette correction reste à rejouer sur le binaire final.
- Les contrats de graphe ont été rejoués sur le binaire Linux 0.3.0 de la
  tête de départ : huit contrats synthétiques et 21 cas de recherche passent.
  Ces témoins ne prouvent pas le classement sur tous les dépôts.
- La suite HTTP du chat, le nettoyage complet des avertissements Clippy et
  la chaîne de construction finale restent à qualifier. Le test autonome de
  préparation du serveur passe ; cela ne vaut pas exécution du serveur HTTP.
- Les tests conditionnels ignorés ou les parcours non exécutés ne sont pas des
  preuves de qualification. Le rapport d’audit reste une analyse lexicale ; ses
  [limites explicites](docs/AUDIT-REPORT.md) s’appliquent.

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
