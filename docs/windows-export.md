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

### Portée des contrôles Linux et Windows

Sous Linux, `python3 -m unittest discover -s scripts -p
test_windows_dpapi_harness.py -v` découvre six tests et les ignore tous : la
classe exige Windows, `powershell.exe` et LM Resizer. Son code de sortie 0
ne valide donc ni l'orchestration PowerShell ni DPAPI.

Même exécutés sous Windows, ces six tests restent des contrôles du harnais :
conservation du profil et configuration Cargo, refus d'une session 0 simulée,
capture LM Resizer d'un `cmd.exe` synthétique (sortie 37, empreinte du binaire
et copie exacte du tee), restauration d'un index après code non nul ou
exception, puis ordre des étapes et priorité des erreurs avec une session 1
simulée. Ils ne lancent ni Cargo ni Code Explorer ; les étapes du produit
sont remplacées par des fonctions de test.

Le filtre `cargo test --locked --offline -p code-explorer-core secret_store`
exécute cinq tests sous Linux : refus d'un lien symbolique, comparaison de
chaînes, aller-retour mémoire, lecture du format historique et indicateur de
migration. Sur cette plateforme, l'encodage et le décodage recopient les
octets et la migration est désactivée. Les deux tests propres à Windows
(diagnostic d'accès refusé et stockage différent du clair avec en-tête DPAPI)
ne sont pas compilés. De même, `doctor --secrets` annonce explicitement sous
Linux que son diagnostic mémoire ne valide pas DPAPI.

Une preuve DPAPI exige le vrai binaire Windows, exécuté dans la session de
bureau attendue, avec le profil du même utilisateur chargé : conserver la
tête source, l'empreinte du binaire, la session, les codes natifs et les
journaux complets de `doctor --secrets` et des tests `secret_store`.
Un succès du harnais synthétique, une compilation croisée ou une commande
distante en session de service ne remplace pas cette recette. Le banc ne
prouve pas à lui seul le refus de déchiffrement par un autre utilisateur,
une migration persistée complète ou une connexion OAuth réelle.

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
`DirectML.dll` n'est jamais jointe : c'est un composant de Windows 10 (à partir de
la version 1903) et de Windows 11, et Code Explorer ne l'utilise pas pour ses calculs.
Node.js demeure un prérequis externe. Le script refuse un fichier ZIP de
sortie déjà existant.
