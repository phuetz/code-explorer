# Code Explorer 0.2.3

[Français](#en-français)

The first downloads since 0.2.1. Version 0.2.2 was never published.

## What is new

- **More languages:** Bash, Scala, SQL and Terraform are indexed by default, along with Rattle.
- **Java:** calls are followed to parent classes, interfaces and explicit imports. The new rules are stricter: some links that earlier versions guessed are gone.
- **Your agents connect in one command:** `code-explorer mcp-install --detect` finds the ones on your computer, among ten.
- **The map stays up to date:** `code-explorer hook install` updates it after every commit.
- **Read-only repositories:** `--storage-dir` keeps the index outside the project.
- **Search:** long result lists can be read page by page, without repeats.

The [changelog](https://github.com/phuetz/code-explorer/blob/v0.2.3/CHANGELOG.md) has every change, and the [guide](https://github.com/phuetz/code-explorer/blob/v0.2.3/docs/GUIDE.md) has the measurements and the limits.

## Which file to download

| Computer | File |
|---|---|
| Windows (x64) | `code-explorer-windows-x86_64.zip` |
| Mac with an Apple chip | `code-explorer-macos-aarch64.tar.gz` |
| Linux (x64) with glibc 2.39 or newer, such as Ubuntu 24.04 | `code-explorer-linux-x86_64.tar.gz` |

Each file comes with its SHA-256 checksum. You can also check where it was built with `gh attestation verify <file> --repo phuetz/code-explorer`. The Windows and macOS programs are not signed, so the system may show a warning the first time.

## En français

Ce sont les premiers téléchargements depuis la 0.2.1. La 0.2.2 n’a jamais été publiée.

- **Plus de langages :** Bash, Scala, SQL et Terraform sont indexés par défaut, ainsi que Rattle.
- **Java :** les appels sont suivis vers les classes parentes, les interfaces et les imports explicites. Les règles sont plus strictes : certains liens que les versions précédentes devinaient ont disparu.
- **Vos agents se connectent en une commande :** `code-explorer mcp-install --detect` repère ceux de votre ordinateur, parmi dix.
- **La carte reste à jour :** `code-explorer hook install` l’actualise après chaque commit.
- **Dépôts en lecture seule :** `--storage-dir` garde l’index hors du projet.
- **Recherche :** les longues listes se lisent page par page, sans doublon.

Le tableau ci-dessus indique le fichier à prendre. Sous Linux, il faut glibc 2.39 ou plus récent, comme sur Ubuntu 24.04. Les programmes Windows et macOS ne sont pas signés : le système peut afficher un avertissement au premier lancement. Les mesures et les limites sont dans le [guide](https://github.com/phuetz/code-explorer/blob/v0.2.3/docs/GUIDE.fr.md).
