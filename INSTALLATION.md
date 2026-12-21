# Installation de Code Explorer

Pour Ubuntu, suivez le [guide d’installation Ubuntu](INSTALLATION_UBUNTU.md).
Sous Windows x64, utilisez le parcours PowerShell ci-dessous. Pour les autres
plateformes, consultez les [instructions de compilation](docs/GUIDE.fr.md#installer-la-cli).

## Windows x64 : archive précompilée

Choisir une release qui propose réellement `code-explorer-windows-x86_64.zip`
et sa somme `.sha256`, et enregistrer les deux fichiers dans un même dossier.
La disponibilité d'une archive dépend de la release ; aucun téléchargement
n'est effectué par les commandes suivantes. Aucun droit administrateur,
Rust, Git Bash ou WSL n'est nécessaire pour utiliser la CLI précompilée.

Depuis ce dossier dans PowerShell :

```powershell
$archive = '.\code-explorer-windows-x86_64.zip'
$expected = ((Get-Content "$archive.sha256" -Raw).Trim() -split '\s+')[0]
$actual = (Get-FileHash $archive -Algorithm SHA256).Hash
if ($expected -notmatch '^[0-9a-fA-F]{64}$' -or $actual -ne $expected) {
    throw 'Somme SHA-256 incorrecte'
}
# Choisir un dossier inexistant pour préserver toute installation en service.
$destination = Join-Path $PWD 'ce-client'
if (Test-Path $destination) { throw 'Le dossier de destination existe déjà' }
Expand-Archive -LiteralPath $archive -DestinationPath $destination
$env:PATH = "$destination;$env:PATH"  # Cette session seulement.
code-explorer --version
```

La somme détecte une archive altérée ; elle ne remplace pas la vérification de
sa provenance. La CLI locale (`analyze`, `query`, `context`, `impact`, `report`,
MCP stdio) ne demande ni compte ni clé API. Les exports DOCX/PDF avec diagrammes
ont des prérequis supplémentaires : voir [exports Windows](docs/windows-export.md).

## Windows : construire la CLI depuis les sources

Prérequis : Rust/Cargo ≥ 1.88 pour `x86_64-pc-windows-msvc`, outils C++ MSVC et
Windows SDK (charge « Développement Desktop en C++ » des Visual Studio Build
Tools). Ces outils doivent être disponibles avant de compiler. Node/npm n'est
pas requis pour la CLI de base : le paquet Mermaid est déjà dans les sources.

Depuis la racine du dépôt fourni, dans PowerShell :

```powershell
.\build-release.bat cli
if ($LASTEXITCODE -ne 0) { throw 'Échec de la compilation Release' }
.\target\release\code-explorer.exe --version
```

Le mode `cli` évite la construction desktop. Sans argument, le script construit
aussi le desktop et peut installer `tauri-cli` et les dépendances npm. La commande
Cargo équivalente, verrouillée sur `Cargo.lock`, est :

```powershell
cargo build --locked --release -p code-explorer-cli
```

La première compilation peut télécharger des dépendances Rust et ONNX. Un cache
Cargo seul ne garantit pas une compilation hors ligne. `cargo build --locked
--offline --release -p code-explorer-cli` bloque les téléchargements Cargo,
mais les scripts natifs ONNX gèrent leur propre cache : vérifier la distribution
verrouillée dans `ORT_CACHE_DIR` avant de lancer cette recette sans réseau (voir
[la recette Windows hors ligne](scripts/test-windows-export.py)).
`CARGO_NET_OFFLINE=true` bloque aussi le téléchargement par `ort-sys`, mais
court-circuite son cache automatique et peut provoquer une erreur d'édition de
liens (symbole `OrtGetApiBase` introuvable). Dans ce cas, pointer `ORT_LIB_PATH`
vers le dossier de la distribution déjà en cache, celui qui contient
`libonnxruntime.a` : `<cache>/dfbin/<cible>/<empreinte>`, où `<cache>` vaut
`ORT_CACHE_DIR` ou, par défaut sous Linux, `~/.cache/ort.pyke.io`.
Ne pas remplacer un exécutable utilisé par un serveur.

Pour une installation locale sans élévation après compilation (avec la cible
Cargo par défaut), depuis la racine du dépôt :

```powershell
$destination = Join-Path $PWD 'ce-client'
if (Test-Path $destination) { throw 'Le dossier de destination existe déjà' }
New-Item -ItemType Directory $destination | Out-Null
Copy-Item .\target\release\code-explorer.exe $destination
$env:PATH = "$destination;$env:PATH"
code-explorer --version
```

## Première indexation sous PowerShell

Dans un dossier où `ce-demo` n'existe pas encore :

```powershell
New-Item -ItemType Directory ce-demo -ErrorAction Stop | Out-Null
Set-Location ce-demo
@'
def normalize_name(name):
    return name.strip().lower()
'@ | Set-Content names.py -Encoding utf8
@'
from names import normalize_name

def find_product(name):
    return normalize_name(name)
'@ | Set-Content shop.py -Encoding utf8
code-explorer analyze . --skip-git
code-explorer query normalize_name
code-explorer context normalize_name
code-explorer impact normalize_name --direction upstream
code-explorer report --path .
code-explorer status
```

La recherche doit retrouver `names.py` ; contexte et impact doivent citer
`find_product` dans `shop.py`. L'index est conservé dans `.codeexplorer/`.
Pour votre dépôt Git, exécuter `analyze .` depuis sa racine. Après une modification,
utiliser `analyze . --incremental`.

## MCP stdio sous Windows

Depuis le dépôt indexé : `code-explorer mcp-install --client claude --scope project`
écrit une configuration locale. Pour un autre client, suivre le
[guide d'intégration](docs/agent-install.md). Une configuration manuelle utilise
le chemin absolu du binaire et `args: ["mcp"]` ; en JSON, les antislashs Windows
doivent être doublés :

```json
{
  "mcpServers": {
    "code-explorer": {
      "command": "D:\\Outils\\ce-client\\code-explorer.exe",
      "args": ["mcp"]
    }
  }
}
```

Le client lance le processus et échange du JSON-RPC sur stdin/stdout ; ouvrir
`code-explorer mcp` seul laisse donc le serveur attendre des messages. Dans les
appels d'outils, fournir `repo` avec le chemin absolu du dépôt indexé si le client
n'utilise pas ce dépôt comme répertoire de travail. `tools/list` expose sept
outils par défaut : `list_repos`, `query`, `context`, `impact`, `cypher`,
`search_code`, `read_file`. Aucun serveur HTTP ni port réseau n'est nécessaire.

## Autres plateformes

La CLI compilée s’utilise directement :

```bash
code-explorer analyze /chemin/vers/projet
code-explorer query "authentification" --repo /chemin/vers/projet
code-explorer generate --path /chemin/vers/projet html
```

L’interface desktop nécessite Node.js 22 LTS ou plus récent.
