# Changelog

All notable changes to Code Explorer are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.3.0] - 2026-10-31

### Préparation de publication du 2 novembre 2026

- Report des corrections de première heure, du moteur de recherche et du banc de pertinence livré.
- Rejet des arguments vides pour `search_code` et `impact`, avant résolution du dépôt.
- Persistance du graphe : remplacement par renommage sans déplacement préalable de la destination Windows ; un répertoire reste intact en cas d’erreur.
- Test de fraîcheur indépendant du réglage Git `core.autocrlf` de l’utilisateur.
- Documentation d’entrée réécrite, démonstration CLI/MCP automatique et construction à froid isolée.
- Nettoyage des données privées dans les textes, fixtures et illustration ; contrôle OCR des médias exportés.
- Release CI créée en brouillon, avec dépendances verrouillées ; publication finale manuelle.

Qualification native Windows/macOS et distribution à terminer avant de déclarer cette version stable.

### Fixed

- Local Mermaid rendering honors `CODE_EXPLORER_PDF_NO_SANDBOX=1` and
  `CODE_EXPLORER_CHROMIUM_NO_SANDBOX=1`, matching PDF rendering. The sandbox
  remains enabled by default.
- Publication checks reject private filesystem paths, workstation names and
  non-example tailnet addresses in tracked files; benchmark paths are portable.

- C# calls through explicitly typed fields, properties, parameters and locals now
  target the declared interface method. Method-level `IMPLEMENTS` links expose
  runtime dispatch to upstream/downstream impact analysis and dead-code checks.
  Internal calls, including `this.Method()`, resolve against their owning type;
  member identities distinguish owners and overload signatures within one file.
- Generic C# types retain their arity: `IFoo` and `IFoo<T>` no longer cancel each
  other during receiver/heritage resolution. Inherited members and namespace imports
  are followed. Same-arity overloads use available argument-type evidence, retaining
  explicit low-confidence contract candidates when the choice remains ambiguous.
- The in-memory Cypher executor accepts `<`, `>`, `<=` and `>=` for numbers and
  strings, including signed numeric literals. Existing `<>`, `!=` and incoming
  relationship arrows retain their behavior. The full signed i64 range is accepted;
  an overflowing integer reports its literal instead of disappearing from the token stream.

### Security
- **`code-explorer serve` exige désormais une authentification, même sur `127.0.0.1`** (audit sécurité du 2026-10-08, B2). Sans `CODE_EXPLORER_HTTP_TOKEN`, le serveur refuse de démarrer ; `--insecure-no-auth` rétablit l'ancien comportement, sur boucle locale uniquement. La documentation générée servie en statique passe derrière le même contrôle. **Changement de comportement** : les lanceurs et scripts qui démarrent `serve` sans jeton doivent poser un jeton ou passer `--insecure-no-auth` ; l'interface web lit le jeton dans `localStorage['code-explorer.httpToken']`.
- La clé LLM enregistrée n'est plus rattachée à une `base_url` fournie par l'appelant (`POST /api/llm-config` et `/api/llm-config/test`, B1) : changer l'URL du fournisseur demande de ressaisir la clé.
- `config test` n'affiche plus aucun caractère de la clé API, seulement « present » / « absent » (I1).
- `write_sfd_draft` / `write_draft` ne suit plus les liens symboliques hors de `_drafts` ; le validateur de docs ne parcourt plus les liens (I2).
- Les courriels d'auteurs git ne sont plus sérialisés (outil MCP `ownership`, application bureau) (I3).
- Export PDF (`POST /api/export/pdf`) : le HTML est rendu hors `file://`, sans accès réseau, et le bac à sable Chromium reste actif. Si Chromium ne peut pas le démarrer sur votre hôte (conteneur, root, espaces de noms utilisateur restreints), posez `CODE_EXPLORER_PDF_NO_SANDBOX=1` (I4).
- Le workflow de release publie une somme SHA-256 par archive et une attestation de provenance Sigstore (`gh attestation verify <archive> --repo phuetz/code-explorer`) ; `INSTALLATION_UBUNTU.md` ne recommande plus `curl | sh` pour rustup et nvm (I5).
- Reprise après contre-revue (2026-10-08) : `write_sfd_draft` refuse une chaîne `.codeexplorer/docs/_drafts` qui sort du dépôt (opt-in du propriétaire : `CODE_EXPLORER_ALLOW_EXTERNAL_DOCS=1`) ; `<binaire>/web` et la documentation statique ne suivent plus les liens symboliques hors de leur arbre ; le jeton HTTP est comparé en temps constant ; les lanceurs (kit portable, `scripts/code-explorer.ps1`) génèrent un jeton par session au lieu de passer `--insecure-no-auth` (l'interface le reçoit par `#token=`) ; le HTML brut du Markdown est limité à une liste blanche de balises et d'attributs ; le script PDF du CLI n'ouvre plus `file://` et ne laisse sortir que Mermaid (cdn.jsdelivr.net), le script natif coupe aussi WebSocket et balises ; la garde Cypher voit les mots-clés après tout espace Unicode, ignore le contenu des chaînes et s'applique à `DbAdapter::execute_query` pour tous les backends.
- Reprise 2 après contre-revue (2026-10-08), refus par défaut : les brouillons (`write_sfd_draft`, `list_sfd_pages`) ouvrent `.codeexplorer/docs/_drafts` composant par composant avec `O_NOFOLLOW` (plus de course possible, et un lien dans la chaîne est refusé même s'il reste dans le dépôt ; opt-in `CODE_EXPLORER_ALLOW_EXTERNAL_DOCS=1`) ; `web/` et la doc ne servent pas un fichier à plusieurs noms (`CODE_EXPLORER_ALLOW_HARDLINKED_STATIC=1` pour l'autoriser) ; le HTML brut du Markdown n'accepte que des commentaires simples, des styles simples (liste de propriétés, pas de `url()`/`image-set()`) et des URL absolues http(s), fragments, `mailto:`, `data:image/…` ou relatives sans `/` initial ni `..` ; `chat-config.json` : le répertoire parent perd l'écriture groupe/autres et un lien symbolique n'est plus suivi (`CODE_EXPLORER_ALLOW_SYMLINKED_CONFIG=1` pour un lien voulu) ; l'adaptateur de base de données n'accepte que des requêtes dont la lecture seule est prouvée (liste blanche : MATCH, OPTIONAL, WITH, RETURN, UNWIND, CALL, EXPLAIN, PROFILE ; caractères invisibles et commentaires/chaînes non fermés refusés).
- Dépendances npm : `npm audit fix` sans `--force` sur `chat-ui` (19 → 7 avis, plus aucun « high ») et l'UI bureau (13 → 2 avis « low ») ; dompurify, mermaid, react-router-dom et vite montent dans leur plage semver (I6). `nexus-brain/` n'est pas couvert.
- `is_write_query` refuse aussi `COPY`, `LOAD`, `EXPORT`, `IMPORT`, `ATTACH`, `INSTALL` (I7).
- `~/.codeexplorer/chat-config.json` est écrit en `0600` (répertoire créé en `0700`), y compris par l'application bureau (B3) ; un fichier existant plus ouvert est resserré à la prochaine sauvegarde.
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
