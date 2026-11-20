# Code Explorer Chat — V1

Une web app React pour parler avec un dépôt indexé par le vrai moteur Code Explorer :
réponses en flux, outils visibles et citations ouvrant le fichier à la ligne citée.
Le serveur se déploie avec le bundle statique, sans Node en production.

**Licence :** l’interface `chat-ui/` est [MIT](LICENSE). Le moteur Rust reste sous
la licence déclarée par le [workspace](../Cargo.toml), **BUSL-1.1**.
Cette V1 ne constitue donc pas, à elle seule, une distribution entièrement MIT.

## Démarrage local

Prérequis : Rust/Cargo et Node 22.12+ (Node 24 et Rust 1.95 utilisés pour la validation),
Ollama lancé sur `127.0.0.1:11434`, un modèle capable d’appeler des outils.
Sous Debian/Ubuntu, installer aussi `build-essential`, `clang`, `pkg-config` et les en-têtes OpenSSL (`libssl-dev`) pour les dépendances natives.
Depuis la racine du dépôt :

```bash
cargo build --release -p code-explorer-cli
npm --prefix chat-ui ci
npm --prefix chat-ui run build
ollama pull qwen3:4b-instruct

# Choisir le dépôt dont les sources seront accessibles au chat.
./target/release/code-explorer analyze /chemin/vers/projet
# Vérifier et renouveler cet index depuis le projet :
# code-explorer status ; code-explorer analyze . --incremental

# Jeton d'accès du chat, distinct des clés de fournisseurs.
export CODE_EXPLORER_HTTP_TOKEN="$(openssl rand -hex 32)"
./target/release/code-explorer serve-chat \
  --repo /chemin/vers/projet --port 3010 --ui chat-ui/dist
```

Ouvrir **http://127.0.0.1:3010**, saisir le jeton d’accès défini dans ce terminal.
Il reste en mémoire dans l’onglet et est oublié au rechargement. Chaque nouvel
onglet, y compris une fenêtre de sources détachée, redemande ce jeton.
Le jeton n’est pas transmis dans l’URL et aucune variable `VITE_*` ne doit contenir de secret.
Sans jeton d’au moins 32 caractères ou sans index, le serveur refuse de démarrer.

Ollama local (`qwen3:4b-instruct`, 4096 tokens de sortie) est le
choix par défaut. Un modèle absent produit une erreur fournisseur, sans réponse simulée.
Le sélecteur **Modèle de langage** choisit un profil autorisé par l’administrateur.
Chaque profil fixe son modèle ; pour proposer plusieurs modèles d’un fournisseur,
ajouter des profils avec des identifiants distincts. Le choix reste dans l’onglet,
est joint à chaque requête et ne change pas le défaut des autres utilisateurs.

En développement, dans un deuxième terminal :

```bash
cd chat-ui
MCP_URL=http://127.0.0.1:3010 npm run dev
# http://localhost:5176, proxy /api /mcp /health vers Rust
```

`MCP_URL` sert uniquement à configurer le proxy Vite. Le client utilise toujours
la même origine. Le proxy conserve `Host` pour le contrôle d’origine du serveur.

## Fournisseurs et clés côté serveur

Copier [providers.example.json](providers.example.json) vers un fichier administrateur
hors des sources du projet. Vérifier les modèles disponibles dans le compte ou sur le serveur local,
et adapter les profils avant de lancer :

```bash
./target/release/code-explorer serve-chat \
  --repo /chemin/vers/projet --ui chat-ui/dist --config /etc/code-explorer/providers.json
```

Les clés proviennent **uniquement des variables d’environnement du processus Rust** :
`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `COMPATIBLE_API_KEY`, ou
le nom choisi dans `api_key_env`. Les injecter depuis le gestionnaire de secrets
ou le fichier d’environnement du service, jamais depuis Vite.
Sans `api_key_env`, aucune authentification fournisseur n’est envoyée (Ollama local).
Le JSON rejette un champ `api_key` ; les API navigateur rejettent `apiKey` et `baseUrl`.
Les réponses de configuration ne contiennent que des métadonnées et la présence d’une clé.

| Fournisseur | Adaptateur | Endpoint configuré sur le serveur |
|---|---|---|
| Ollama (défaut) | Chat Completions, SSE et outils | `http://127.0.0.1:11434/v1` |
| OpenAI | Chat Completions, SSE et outils | `https://api.openai.com/v1` |
| Anthropic | Messages natif, SSE et blocs `tool_use` / `tool_result` | `https://api.anthropic.com/v1` |
| Gemini | Compatibilité OpenAI | `https://generativelanguage.googleapis.com/v1beta/openai` |
| API compatible OpenAI | Chat Completions | URL choisie par l’administrateur |

Un endpoint compatible doit prendre en charge le streaming et les appels `tools`.
Le serveur complète la première recherche par au plus quatre lectures bornées de symboles source
identifiés dans le graphe, indépendamment du respect de `tool_choice` par le modèle.
Les modèles sans appels d’outils ne conviennent pas à ce chat. Le champ optionnel
`reasoning_effort` est transmis aux API compatibles ; l’omettre si le fournisseur
ne le prend pas en charge. `max_tokens` est configurable de 1 à 32768.
Pour un modèle OpenAI qui exige `max_completion_tokens`, utiliser `"token_parameter": "max_completion_tokens"` côté serveur.
Les paramètres `temperature` et `presence_penalty` sont optionnels ; le profil
Ollama utilise 0.1 et 0 pour limiter la dérive des réponses.

Contrats utilisés : [OpenAI, appels d’outils en flux](https://developers.openai.com/api/docs/guides/function-calling),
[Anthropic, Messages en flux](https://platform.claude.com/docs/en/build-with-claude/streaming),
[Gemini, compatibilité OpenAI](https://ai.google.dev/gemini-api/docs/openai),
[Ollama, compatibilité OpenAI](https://docs.ollama.com/api/openai-compatibility).
La validation automatisée teste les deux formats avec des serveurs de test locaux ;
la démonstration réelle utilise Ollama. Elle ne certifie pas l’accès à un compte cloud.

## Choix du pont et protocole

L’état réel du dépôt dépassait l’ancien README V0 : un transport HTTP et un client
SSE existaient déjà, mais `serve` exposait le registre global et des routes
administratives. **`serve-chat`** réutilise le même `LocalBackend` dans le crate
`code-explorer-mcp`, avec un périmètre plus petit. Aucun sous-processus stdio ni
second index en mémoire à synchroniser. `mcp` en stdio et `serve` historique restent
compatibles ; employer **`serve-chat`** pour les garanties décrites ici.

- `POST /mcp` : JSON-RPC 2.0, `initialize`, `ping`, `tools/list`, `tools/call`.
  Catalogue filtré en lecture seule. Erreurs JSON-RPC conservant l’identifiant.
- `POST /api/chat` : `{question, repo, history:[{role,content}], selection?:{provider,model}}`, puis SSE de
  deltas de texte JSON, événements `tool_call` (`pending`, `start`, `end` avec
  `success`), événement `error`, et terminaison `data: [DONE]`.
- `GET /api/repos`, `/api/repos/:id/{files,source,symbols,search,graph,stats}` :
  le seul dépôt du processus. `source?path=src/app.py&start=10&end=30` ouvre une citation.
- `GET /api/llm-config` et `POST /api/llm-config` avec `{provider,model}` :
  profils autorisés et validation d’un choix sans mutation globale. Aucune édition des URL ou des clés.
- `GET /health` : état public minimal, sans configuration ni chemins.

Il s’agit d’un **pont JSON-RPC HTTP avec API SSE de chat**, pas d’une implémentation
complète du standard MCP Streamable HTTP (pas de sessions MCP, reprise SSE ou transport GET).
Le navigateur n’accède jamais directement au fournisseur LLM.

## Sécurité et limites de V1

- Écoute **127.0.0.1** par défaut. Jeton Bearer obligatoire sur toutes les routes
  de données ; contrôle `Origin`/`Host` et absence de CORS permissif.
- Un dépôt canonique fixé au démarrage. Le registre global n’est jamais chargé ni
  suivi ; les arguments de dépôt générés par le modèle sont remplacés par ce dépôt.
  Les outils d’écriture, de mémoire et de lecture de traces arbitraires sont refusés.
- Les sources consultables doivent être indexées. Traversées et liens symboliques
  sortants refusés ; `.env*`, `.git` et `.codeexplorer` ne sont pas des sources consultables.
  Le serveur doit tourner sous un compte limité, sur un index et des sources de confiance ;
  ce contrôle applicatif n’est pas une sandbox face à un processus local qui modifie les liens simultanément.
- Les fournisseurs ne sont configurables que par l’administrateur. HTTPS obligatoire,
  sauf HTTP sur loopback. Redirections HTTP désactivées pour ne pas transférer de clé.
  Les corps d’erreur fournisseur ne sont pas renvoyés au navigateur.
- 64 Kio maximum par requête, 12 messages d’historique, deux chats simultanés,
  six tours d’outils (huit appels du modèle par tour, plus au plus quatre lectures
  de preuves tant qu’aucune source n’a pu être lue), 300 secondes maximum. Flux avec
  backpressure ; fermer ou annuler le flux interrompt l’attente fournisseur et les
  futurs appels d’outils. Un appel moteur synchrone déjà commencé finit son opération.
- Le modèle doit consulter les outils et lire au moins un fichier avant une fin
  normale. Les extraits de lecture sont numérotés. Cela ne garantit pas l’exactitude
  de ses conclusions : **un chemin présent dans l’index n’est pas une preuve que
  l’explication ou la plage citée est correcte**. Les vérifier dans le panneau sources.
- Les conversations et extraits restent dans le `localStorage` existant. Aucun
  jeton d’accès ni clé fournisseur n’y est enregistré. Effacer les conversations
  sur un poste partagé. Un fournisseur distant reçoit les questions et extraits.
- Déploiement distant : conserver Rust sur loopback derrière un reverse proxy HTTPS
  qui préserve `Host`, désactive le buffering SSE et autorise 300 s de réponse.
  Le bundle statique est public, les données restent protégées. V1 reste un service
  mono-utilisateur à jeton partagé, sans comptes, quotas par personne ou audit centralisé.

Les fonctions historiques d’écriture SFD, d’atelier Word et de diagnostics système
ne sont pas publiées par `serve-chat` et leurs boutons sont masqués en mode V1.

## Tests

```bash
cargo test -p code-explorer-mcp
cd chat-ui
npm test
npm run lint
npm run build
```

Les tests couvrent le framing SSE fragmenté (UTF-8, CRLF, données multilignes),
la fin manquante, l’annulation, les transitions d’outils, les citations, le jeton
non persisté, les erreurs JSON-RPC, le périmètre du dépôt et les adaptateurs LLM.
Le corpus de démonstration publique, les cinq questions et les captures Chromium
sont détaillés dans le rapport de livraison du 13/10/2026.

## Roadmap

### V0 — Squelette (historique)

- [x] Interface chat React et sessions persistées
- [x] Markdown GFM

### V1 — Backend réel

- [x] Client réel vers le moteur MCP par pont HTTP JSON-RPC
- [x] Streaming SSE, annulation et erreurs explicites
- [x] Configuration UI OpenAI / Anthropic / Gemini / Ollama / compatible OpenAI
- [x] Clés exclusivement côté serveur, Ollama par défaut
- [x] Outils en ligne : en attente, en cours, terminé, erreur
- [x] Citations fichier:ligne ouvrant l’explorateur de sources
- [x] Jeton obligatoire et restriction à un dépôt indexé
- [x] Tests Vitest, Rust, lint et build

### Suites

- [ ] Docker / compose et installation automatisée du service
- [ ] Authentification multi-utilisateur, permissions et quotas
- [ ] Mesure de qualité sur davantage de dépôts et de modèles
- [ ] Distribution complète sous MIT : décision de licence du moteur nécessaire

## Reproduire la démonstration Flask

Corpus public : [Flask 3.1.2](https://github.com/pallets/flask/tree/2c1b30d0503cfb064f1cb252e6614a06915a362a),
révision `2c1b30d0503cfb064f1cb252e6614a06915a362a`. Extraire l’archive de cette
révision sous `_qa/`, indexer avec `code-explorer analyze <dossier> --skip-git`, puis
lancer `serve-chat --repo <dossier> --ui chat-ui/dist` avec Ollama.
Le script [demo-flask.mjs](scripts/demo-flask.mjs) pose cinq questions via la vraie
interface et écrit les PNG, flux SSE et réponses. Il ne simule aucun appel au moteur
ni au modèle. Les résultats restent à vérifier : le script n’est pas un oracle LLM.

Avec Playwright installé pour la QA :

```bash
CHAT_URL=http://127.0.0.1:3010 \
CHAT_DEMO_OUTPUT=_qa/chat-demo \
node chat-ui/scripts/demo-flask.mjs
```

Le jeton est lu depuis `CODE_EXPLORER_HTTP_TOKEN` ou `CHAT_TOKEN_FILE`.
`PLAYWRIGHT_MODULE` et `CHROMIUM_PATH` permettent d’utiliser une installation existante.
Supprimer le corpus temporaire et les traces locales après archivage des preuves.

## Navigation et exports

L’explorateur charge au plus 500 fichiers par page. **Charger plus de fichiers**
affiche la suite ; la recherche filtre côté serveur et permet d’atteindre un fichier
sans télécharger tout l’arbre. L’API `/files` accepte `path`, `q`, `offset`, `limit`
et renvoie `nextOffset` et `total`. Le chat vérifie seulement les chemins cités.
Les extraits MCP et HTTP sont limités à 1 Mio par fichier. Les flux inactifs pendant
60 secondes sont interrompus ; les battements SSE du serveur maintiennent une
réponse en cours. Un HTTP 401 redemande le jeton.

En mode `serve-chat`, les exports Markdown et HTML imprimable sont disponibles.
Pour obtenir un PDF, ouvrir l’HTML et utiliser l’impression du navigateur.
L’export PDF natif du transport historique n’est pas proposé par cette V1.

Derrière un reverse proxy TLS, transmettre le `Host` public complet, port compris
(par exemple Nginx : `proxy_set_header Host $http_host;`). Le serveur compare ce
`Host` à l’`Origin` du navigateur et n’utilise pas les en-têtes `X-Forwarded-*` pour
assouplir cette vérification. Sur un port public non standard, supprimer le port
dans `Host` provoque volontairement un HTTP 403. Une écoute hors loopback affiche
un avertissement au démarrage. Les diagrammes utilisent des labels SVG, sans
`foreignObject`, et restent filtrés par DOMPurify.
