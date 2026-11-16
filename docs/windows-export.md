# Exports Windows de Code Explorer

Paquet candidat : sa présence ne signifie pas qu'il est prêt à diffuser.

Prérequis : Windows x64, Node.js 20 ou plus avec npm, et un dossier personnel
accessible en écriture. Aucun droit administrateur n'est nécessaire pour ce
paquet. Il ne modifie ni le PATH global ni la politique de sécurité Windows.

1. Extraire le ZIP dans un nouveau dossier (un chemin avec espaces convient).
2. Dans ce dossier, exécuter `install-export.cmd` depuis cmd ou PowerShell.
   L'installation télécharge Playwright **1.59.1**, verrouillé dans
   `export-runtime/package-lock.json`, puis le Chromium correspondant.
   Les fichiers restent dans `export-runtime/`. Si le paquet contient déjà
   le runtime Windows complet, `install-export.cmd --offline` contrôle
   l'installation sans accès réseau ni installation npm.
3. Exécuter les commandes dans un terminal, en remplaçant le chemin du dépôt :

```powershell
.\code-explorer.exe analyze "D:\Exemples\petit-depot" --skip-git
.\code-explorer.exe generate docx --path "D:\Exemples\petit-depot" --output-dir "D:\Exemples\exports"
.\code-explorer.exe generate pdf --path "D:\Exemples\petit-depot" --output-dir "D:\Exemples\exports"
```

L'export détecte `export-runtime` à côté de l'exécutable. Il ne télécharge rien
et ne demande aucune clé. Pour une compilation depuis les sources, définir
`CODE_EXPLORER_EXPORT_RUNTIME` sur le chemin absolu du runtime installé.
`PLAYWRIGHT_BROWSERS_PATH` permet de choisir un cache Chromium explicite ;
sans cette variable, le runtime utilise son dossier `browsers`.

Si Node.js est installé mais reste introuvable, vérifier le PATH du terminal.
Un PATH trop long peut être ignoré par cmd.exe ; utiliser un terminal avec
un PATH court contenant Node.js et les outils système, sans modifier la
configuration globale.

Un module Playwright absent se répare avec `install-export.cmd`. Un Chromium
absent se répare avec le même script. Un navigateur présent qui refuse de
se lancer nécessite de vérifier les droits de la session et la politique de
sécurité avec l'administrateur, sans désactiver le bac à sable.

## DPAPI et sessions non interactives

`code-explorer.exe doctor --secrets` vérifie le chiffrement et le déchiffrement
d'un texte synthétique en mémoire. Il ne lit ni n'écrit d'identifiants.
Un refus DPAPI code 5 produit un diagnostic et un code de sortie 1.
Relancer ce diagnostic depuis la session Windows interactive du même
utilisateur, avec son profil chargé. Si le refus persiste, faire vérifier
les droits du profil par l'administrateur. Les exports sans LLM n'ont pas
besoin de DPAPI ; les fonctions qui enregistrent des secrets restent bloquées
si DPAPI échoue. Aucun repli vers un stockage en clair n'est autorisé.

Pour rejouer les contrôles depuis les sources, dans la session de bureau 1 :

```powershell
.\scripts\windows-dpapi\run-session1.ps1
```

Ce banc utilise le CLI Release dans `.flotte/target`, puis les tests
`secret_store` et la suite complète, toujours avec `--release --offline`.
Les dépendances Cargo et le cache natif ONNX doivent déjà être disponibles
dans les chemins définis par `scripts/windows-dpapi/env-lot.ps1` ; le banc
n'installe rien. LM Resizer doit être accessible dans le PATH.
Le profil Windows hérité (`HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`)
est conservé. Le cache Cargo et les dépôts temporaires restent sous `_qa`,
et l'index parent est mis à l'écart puis restauré par le banc isolé.
Les captures complètes et leurs codes natifs sont écrits sous
`.flotte/preuves/reprise`. Les tests du harnais vérifient son orchestration ;
seule l'exécution réelle en session 1 peut valider DPAPI sur cette machine.
Si le banc est lancé par un pont partagé, ses écritures hors du dépôt
doivent également être autorisées par le lanceur du lot.

## Assemblage local (sans publication)

```text
python scripts/package-windows-export.py --binary target/debug/code-explorer.exe --output candidat.zip
```

Pour préparer un paquet hors ligne, ajouter `--runtime-archive runtime.zip`
et `--extra-licenses inventaire-runtime.json`. Ce dernier doit inventorier
chaque fichier ajouté (empreinte, licence, notice complète), y compris les
DLL voisines de l'exécutable. Le format et les obligations sont décrits dans
[les licences de release](RELEASE-LICENSES.md#paquets-et-compléments-windows).
Cette archive doit contenir uniquement `export-runtime/node_modules/` (issu
du verrou npm) et `export-runtime/browsers/` (Chromium pour Windows x64).
Node.js demeure un prérequis externe. Le script refuse un fichier ZIP de
sortie déjà existant.
