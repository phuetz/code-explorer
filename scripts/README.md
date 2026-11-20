# Code Explorer launcher scripts

Scripts Windows pour lancer Code Explorer sans retenir les longues commandes Cargo/npm.

Voir aussi le guide complet: [INSTALLATION.md](../INSTALLATION.md).

## Lancer le client chat React

Depuis la racine du projet :

```powershell
.\start-chat-react.cmd
```

Ce lanceur :

- demarre le backend HTTP Code Explorer sur `http://127.0.0.1:3010`,
- configure `chat-ui/.env.local` avec `VITE_MCP_URL=http://127.0.0.1:3010`,
- demarre le client React sur `http://127.0.0.1:5176`,
- affiche un resume avec les URLs, le diagnostic et le LLM actif,
- ouvre le navigateur.

Le client chat indique le LLM actif, horodate les questions/reponses, rend le
Markdown, le code colore et les diagrammes Mermaid, puis exporte les conversations
en Markdown ou PDF imprimable. L'export PDF conserve les diagrammes rendus,
les blocs de code, les tables et les citations source; si Mermaid echoue, la
source du diagramme reste visible dans le document. Le bouton `Explorer` et le
raccourci `Ctrl+K` ouvrent la navigation read-only dans les
sources indexees et dans le voisinage graphe d'un symbole. En cas de `502` sur la liste des projets, le panneau d'erreur
propose un diagnostic copiable avec les commandes de reprise.

Si le backend ou le client React repond deja sur le port demande, le script le
reutilise au lieu d'ouvrir une deuxieme instance. Si le port est occupe par un
service qui ne repond pas comme Code Explorer, le script s'arrete avec un message
clair indiquant le processus qui occupe le port, au lieu de basculer
silencieusement vers un autre port.
Le lanceur nettoie aussi les anciens processus Vite Code Explorer du meme `chat-ui`
et du meme port lorsqu'ils ecoutent sur un autre host, afin d'eviter les
conflits `localhost` / `127.0.0.1`.

Variante sans backend si le serveur tourne deja :

```powershell
.\code-explorer.cmd chat -NoBackend
```

Changer les ports :

```powershell
.\code-explorer.cmd chat -BackendPort 3001 -ChatPort 5175
```

Compatibilite avec l'ancien onglet `localhost:5174` :

```powershell
.\code-explorer.cmd chat -ChatPort 5174
```

Redemarrer explicitement apres une modification backend ou UI :

```powershell
.\code-explorer.cmd chat -RestartBackend
.\code-explorer.cmd chat -RestartChat
.\code-explorer.cmd chat -RestartBackend -RestartChat
```

`-RestartBackend` n'arrete que le processus `code-explorer` qui ecoute sur le port
backend choisi. Si le port est occupe par une autre application, le script
refuse de l'arreter.

## Lancer l'application desktop

```powershell
.\start-desktop.cmd
```

Ce lanceur demarre l'UI Vite desktop sur `http://localhost:1421`, puis lance Tauri.

## ChatGPT OAuth

Configurer Code Explorer pour utiliser l'abonnement ChatGPT avec `gpt-5.5` :

```powershell
.\config-chatgpt.cmd
```

Se connecter a ChatGPT :

```powershell
.\login-chatgpt.cmd
```

Tester la connexion :

```powershell
.\test-chatgpt.cmd
```

Diagnostiquer la configuration, les ports et le login sans afficher de secret :

```powershell
.\doctor-code-explorer.cmd
```

Equivalent :

```powershell
.\code-explorer.cmd doctor
```

Le diagnostic verifie aussi que `chat-ui/.env.local` pointe vers le backend
attendu pour le port choisi et que les endpoints Explorer (`files` / `graph`)
sont disponibles. C'est utile apres des essais avec `-BackendPort` ou
`-ChatPort`, quand le client React peut demarrer correctement mais interroger
un ancien serveur.

## CLI rapide

```powershell
.\code-explorer.cmd ask -Question "Resume ce projet en 5 lignes"
.\code-explorer.cmd analyze -Repo C:\repos\code-explorer-from-c
.\code-explorer.cmd docs -Repo C:\repos\code-explorer-from-c
.\code-explorer.cmd docs -Repo C:\repos\code-explorer-from-c -Enrich
.\code-explorer.cmd doctor
```

La commande `docs` ouvre automatiquement le site HTML genere. Ajoutez
`-NoBrowser` pour produire les fichiers sans ouvrir de fenetre.
Le chat integre du site HTML genere peut copier ou telecharger le transcript
Markdown, et ouvrir une version imprimable pour produire un PDF.
Pour un PDF de documentation complet depuis Markdown, utilisez aussi:

```powershell
.\code-explorer.cmd generate pdf --input D:\chemin\vers\docs
```

## Tout verifier

```powershell
.\check-code-explorer.cmd
```

Equivalent :

```powershell
.\code-explorer.cmd check
```

Cette commande relance les validations principales : `chat-ui` lint/tests/build,
UI desktop lint/build, puis `cargo fmt --check` et les tests Rust CLI/MCP/Desktop.
## Banc de pertinence des symboles

`symbol-relevance-bench.py` mesure Hit@5, rappel macro/micro@5 et MRR@5 sur
21 cas factices, avec six cas karts facultatifs. Le protocole, les limites et
les commandes de reproduction figurent dans [le guide](../docs/symbol-relevance.md).

## Publication privacy checks

`python3 scripts/check-publication.py --self-test` checks tracked content,
including gzip and binary payloads, for private network details. To add private
project names or workstation paths, copy `scripts/private-markers.example.json`
to the ignored `private-markers.local.json`, edit it locally, then set
`CODE_EXPLORER_PRIVATE_MARKERS_FILE` to its absolute path. Never commit the local
policy. Diagnostics report only file and line.

To scan release files as well as the tracked sources, pass `--artifact PATH`
for each ZIP, tar, gzip or binary. Archive members are inspected without being
extracted. Supply the external marker policy for private names and paths; the
explicit --network-only mode is not a complete privacy policy. Scan each final package
on every target platform, including any separately distributed installers.
Add `--reject-user-paths` to inspect artifact payloads for generic user profile
paths (ASCII and UTF-16LE). Add `--require-notices` to reject packages missing root `LICENSE` or
`THIRD-PARTY-NOTICES`. Presence alone does not establish notice completeness.

The privacy guard also scans tracked source files, including compressed members,
for generic profile paths. The release helper maps both logical and resolved
source, cache, toolchain, temporary and target paths. Native Windows compiler
flags and the resulting Windows packages still require native verification.
The Unix and Windows CLI packagers include the product license and third-party
notices and refuse to assemble if either file is missing or empty. The optional
Windows runtime and adjacent DLLs require their own license qualification.

On Linux, `prepare-onnx-release.py --binary INPUT --output OUTPUT` prepares a
separate 64-bit ELF before packaging and signing. It only remaps the pinned
ONNX Runtime source-path prefix when every match is a NUL-terminated source
filename entirely inside a non-writable, non-executable section and load
segment. It rejects any remaining detected profile path or configured private
marker; the publication guard must still inspect the final archive. The input
is never changed and an existing output is never overwritten. Other platforms
remain subject to their own native build and privacy verification.

The publication guard also scans archive member names, comments, GZIP headers,
TAR ownership and PAX metadata. With `--require-notices`, TAR ownership must be
neutral. Configured private markers are searched in UTF-8 and UTF-16 payloads.

Use `--reject-emails` to report unqualified email-like strings in sources and
artifacts, including UTF-16. Diagnostics provide offsets rather than addresses.
Known documentation domains and the two documented asset/template false
positives are excluded. Attribution addresses in THIRD-PARTY-NOTICES are
qualified only when the full text matches the digest in the license inventory.
Other matches require individual review.
