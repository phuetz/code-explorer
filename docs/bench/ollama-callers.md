# Une question mesurée : qui appelle `ClientFromEnvironment` ?

Mesure du 19 octobre 2026, rejouée pendant les correctifs de lancement. Corpus public
[ollama](https://github.com/ollama/ollama/tree/36a6e994d2f6c4ab94b3555185154d069e5dba87),
commit `36a6e994d2f6c4ab94b3555185154d069e5dba87` ; Code Explorer **release officielle 0.2.1**.
Le candidat de lancement (base relue `eed6deb` avec les correctifs) produit **3 739 jetons MCP**
et **1 890 CLI**, contre les **2 071 / 403** de la release officielle. Les mêmes 48 appelants
sont retrouvés ; le candidat inclut les preuves de résolution. Les témoins restent **1 100 / 153 705**.
Ces versions sont mesurées séparément avec le même script ; les chiffres de l'ancienne release
ne sont pas attribués au candidat.

| Texte effectivement compté (`o200k_base`, tiktoken 0.12.0) | Jetons | Réponse fournie |
|---|---:|---|
| `grep -rn --include=*.go 'ClientFromEnvironment(' .` | 1 100 | 58 lignes, 56 sites d'appel et 2 définitions ; pas les fonctions englobantes |
| Lecture complète des 26 fichiers repérés par grep | 153 705 | Sources à interpréter pour identifier les appelants |
| Texte de la réponse MCP `context` | 2 071 | 48 fonctions appelantes avec leurs fichiers |
| Sortie CLI `context` | 403 | Noms des 48 appelants ; format différent du MCP |

Un oracle séparé, fondé sur les déclarations de fonctions Go englobant les sites d'appel,
retrouve les mêmes **48 couples fichier/fonction**, sans manque ni ajout sur cette question.
Ce contrôle ciblé ne prouve pas l'exactitude de tout le graphe.

## Rejouer

Depuis le dépôt Code Explorer, avec Python 3 et `tiktoken==0.12.0` installé dans un environnement isolé :

```bash
# Choisir un dossier de QA vide, hors du corpus ; aucun clone nécessaire.
mkdir -p _qa/ollama-callers/{home,source,release,results}
export HOME="$PWD/_qa/ollama-callers/home"
curl -fL https://codeload.github.com/ollama/ollama/tar.gz/36a6e994d2f6c4ab94b3555185154d069e5dba87 \
  -o _qa/ollama-callers/source.tar.gz
printf '%s  %s\n' 815dffd2da6837fc932a55a5214e267ee8fe80d92422098e827db186a72ae980 \
  _qa/ollama-callers/source.tar.gz | sha256sum -c -
tar -xzf _qa/ollama-callers/source.tar.gz --strip-components=1 -C _qa/ollama-callers/source
curl -fL https://github.com/phuetz/code-explorer/releases/download/v0.2.1/code-explorer-linux-x86_64.tar.gz \
  -o _qa/ollama-callers/release.tar.gz
printf '%s  %s\n' 0db48423a80ef1f9f74f4ce73c50ba9f7f4ab6beca0aadb15a848a9e9a368d05 \
  _qa/ollama-callers/release.tar.gz | sha256sum -c -
tar -xzf _qa/ollama-callers/release.tar.gz -C _qa/ollama-callers/release
python3 scripts/bench-ollama-callers.py _qa/ollama-callers/source \
  --binary _qa/ollama-callers/release/code-explorer \
  --output _qa/ollama-callers/results
```

Le script exécute `analyze`, `context`, grep et un véritable appel MCP `tools/call` à `context`.
Il conserve les quatre textes, puis compte leurs jetons avec le même encodage. Pour tester le
candidat compilé, remplacer `--binary` par son chemin et utiliser un autre dossier de résultats.
Le nom du répertoire n'entre pas dans les textes comptés : grep part de `.` et les chemins sont relatifs.

## Limites

- **Aucune session d'agent n'a été mesurée.** Le témoin « 153 705 » représente la lecture intégrale des fichiers,
  pas un coût minimal imposé à tout agent. Lire quelques extraits peut coûter beaucoup moins.
- **Grep seul est moins cher que la réponse MCP** : 1 100 contre 2 071 jetons ; il ne nomme pas les fonctions
  englobantes. Le choix dépend de la question.
- Une question, un dépôt et un langage ; aucun facteur universel de gain, aucune preuve sur les appels dynamiques.
- Le CLI et le MCP ont des formats différents. Les versions suivantes ajoutent notamment les preuves de résolution :
  leurs nombres ne doivent pas être attribués à cette release.
- Les estimations de `demo` utilisent des octets divisés par quatre, et une hypothèse de lecture de fichiers entiers.
  Elles ne remplacent pas ce comptage exact et ne mesurent pas une session d'agent.
