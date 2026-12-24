# Code Explorer 0.2.4

[Français](#en-français)

## What is new

- Incremental analysis reuses the parsing cache even above 64 MB of source code.
- With `mcp --allow-update`, an agent can refresh a registered index over stdio and query it without restarting the server.
- More commands share the same external index. The Git hook remembers its location.
- Call tracing now follows imports between Rattle packages and identifies anonymous Express handlers by route.

See the [changelog](https://github.com/phuetz/code-explorer/blob/v0.2.4/CHANGELOG.md) and the [guide](https://github.com/phuetz/code-explorer/blob/v0.2.4/docs/GUIDE.md) for details and limits.

## Which file to download

| Computer | File |
|---|---|
| Windows (x64) | `code-explorer-windows-x86_64.zip` |
| Mac with an Apple chip | `code-explorer-macos-aarch64.tar.gz` |
| Linux (x64) with glibc 2.39 or newer, such as Ubuntu 24.04 | `code-explorer-linux-x86_64.tar.gz` |

Each file comes with its SHA-256 checksum. You can also check where it was built with `gh attestation verify <file> --repo phuetz/code-explorer`. The Windows and macOS programs are not signed, so the system may show a warning the first time.

## En français

- L’analyse incrémentale réutilise le cache même au-delà de 64 Mo de sources.
- Avec `mcp --allow-update`, un agent peut actualiser un index enregistré en stdio et l’interroger sans redémarrer le serveur.
- Davantage de commandes partagent le même index externe. Le hook Git mémorise son emplacement.
- Le suivi des appels traverse les imports entre paquets Rattle et identifie les fonctions anonymes Express par leur route.

Le tableau ci-dessus indique le fichier à prendre. Sous Linux, il faut glibc 2.39 ou plus récent, comme sur Ubuntu 24.04. Les programmes Windows et macOS ne sont pas signés : le système peut afficher un avertissement au premier lancement. Les mesures et les limites sont dans le [guide](https://github.com/phuetz/code-explorer/blob/v0.2.4/docs/GUIDE.fr.md).
