# Corrections de première utilisation

## Compilation

`cargo build --release -p code-explorer-cli` utilise le bundle Mermaid versionné
sous `crates/code-explorer-output/assets/mermaid`. Node/npm ne sont pas nécessaires
pour compiler. Le rendu local des exports PDF/DOCX conserve ses dépendances à
l’exécution (voir [OFFLINE-EXPORTS.md](OFFLINE-EXPORTS.md)).

## Résolution des appels Go

Relancer `code-explorer analyze . --force` après mise à jour pour reconstruire les
arêtes des index existants. La capture conserve maintenant le receveur de `x.M()`.
Les appels libres sont cherchés dans le même paquet (répertoire et déclaration
`package`), les appels qualifiés dans le paquet importé ; les imports externes ne
retombent pas sur un homonyme local. Les alias et les paramètres/variables qui les
masquent sont pris en compte, y compris les clés/valeurs déclarées par `for ... := range`. Leur portée reste bornée au corps de la boucle ; le paquet importé demeure visible dans l’expression `range` et après la boucle. Un receveur de méthode explicitement déclaré est
résolu dans son type ; la vraie récursion est conservée.

Sans type concret, une méthode unique est un **candidat à confiance 0,35**, jamais
une preuve de récursion. Plusieurs candidats sont signalés sans choisir une cible.
Cette analyse syntaxique n’est pas le vérificateur de types Go : imports par point,
workspaces/remplacements de modules et inférence complète des types restent des
limites. Les appels externes sont également signalés comme non résolus.

Banc public du 20 octobre : Hugo `87bf5858e6`, `New` de `tpl/transform/transform.go`
retrouve `init.go:27` et 12 appels des tests, sans les trois faux appels via
`errors.New`. `AddLeadingSlash` garde ses 15 appelants. Les 307 tests existants
d’ingestion et le test `go_first_hour` passent.

## Recherche en phrase

Les mots vides anglais et français sont retirés de la requête seulement. Les noms
indexés restent intacts, et une requête d’un seul mot (`Where`, `Is`, `To`, etc.)
reste cherchable. Les questions ne contenant que des mots vides ne produisent pas
de faux résultats. Aucun réindexage n’est nécessaire pour ce filtre.

Le moteur reste lexical : le filtre ne réalise ni traduction, ni synonymie, ni
lemmatisation. Sur le banc, Q1 retrouve `getRetryTimingHeader` au rang 6 au lieu
des fonctions de `is.ts` ; Q9 cesse de remonter `Where`/`Is`/`To`, mais ne retrouve
pas `goldmarkConverter.Convert` dans les dix premiers résultats. La requête
`goldmark convert` reste adaptée à ce cas. Ce correctif ne suffit donc pas à
qualifier Q9 de réponse juste en langage naturel.

## Serveur MCP

Le serveur stdio prend le dépôt indexé du répertoire de lancement (ou son parent
indexé le plus proche) quand l’appel omet `repo`, même si plusieurs dépôts sont
inscrits au registre. `mcp --repo <nom-ou-chemin>` fixe un défaut explicite ; le
`repo` de chaque appel reste prioritaire. Hors dépôt, le repli sur un unique dépôt
inscrit est conservé. Le chat web garde son périmètre de dépôt unique.

Le catalogue par défaut contient 7 outils essentiels ; `mcp --all-tools` active le catalogue complet. `mcp --sfd-tools` rétablit les trois
outils SFD (`list_sfd_pages`, `write_sfd_draft`, `validate_sfd`) et leur exécution.
L’API HTTP accepte la même activation explicite : `code-explorer serve --sfd-tools`.
L’authentification et l’écoute locale gardent leurs réglages existants.
Pour le desktop, lancer `CODE_EXPLORER_SFD_TOOLS=1 code-explorer-desktop` :
ce réglage de démarrage active les trois outils sur le backend partagé avec le
chat. Sans la variable (ou avec `0`), ils sont désactivés et absents du catalogue
des outils du chat. Pour revenir au mode de base, retirer la variable et relancer.
Les accès SFD déjà présents dans l’interface doivent utiliser une session ainsi activée.

Dans `.mcp.json`, ajouter `--sfd-tools` dans `args` si cette rédaction est voulue.
Les configurations projet existantes avec `args: ["mcp"]` bénéficient du défaut
de répertoire sans réinstallation.

## Impact amont : option sans expansion du propriétaire

```bash
code-explorer impact 'Function:src/flask/app.py:make_response' --direction upstream --no-owner-expansion
code-explorer impact TrimShortHTML --direction upstream --no-owner-expansion
```

L’expansion des propriétaires est désactivée par défaut ; `--expand-owners` l’active (en MCP : `"expand_owners": true`). `--depth` limite la profondeur et `--exclude-tests` exclut les tests.
Seules les arêtes d’appartenance (`HasMethod`, `HasProperty`, `HasAction`) vers
l’amont sont retirées du parcours. Le parcours aval et les méthodes utilisées
comme points de départ d’une requête de classe restent identiques.

La suppression systématique a fait échouer le test existant
`impact_walks_membership_edges_in_both_directions`. Le banc réel montre aussi une
perte : Q3, `mergeHeaders`, passe de six symboles utiles à son seul constructeur.
Le chemin constructeur → classe Ky → create est nécessaire à ce cas. La correction
est donc livrée uniquement comme option.

Mesures sur les mêmes graphes, après correction Go, profondeur 5 :

| Cas | Mode | Résultats | Témoins retrouvés | Rappel sur témoins | Précision confirmée minimale |
|---|---|---:|---:|---:|---:|
| Q6 Flask | défaut | 81 | 5/5 | 100 % | ≥ 6,17 % |
| Q6 Flask | sans propriétaire | 5 | 5/5 | 100 % | 100 % |
| Q10 Hugo | défaut | 55 | 22/30 | 73,33 % | ≥ 40 % |
| Q10 Hugo | sans propriétaire | 19 | 19/30 | 63,33 % | 100 % |
| Q3 ky | défaut | 6 | 6/6 | 100 % | 100 % |
| Q3 ky | sans propriétaire | 1 | 1/6 | 16,67 % | 100 % |

Le rappel est mesuré sur un oracle figé de témoins lus dans le code, **pas sur
l’ensemble des appels dynamiques possibles**. La précision minimale est le nombre
de témoins confirmés divisé par tous les résultats : les résultats hors oracle ne
sont pas déclarés faux. Q10 inclut explicitement onze wrappers de
`page__per_output.go` pour rendre visible la perte de rappel liée aux interfaces.
Les cinq appelants directs de `TrimShortHTML` restent présents dans les deux modes.
Le mode sans propriétaire perd trois wrappers vrais trouvés par le défaut.

Oracle et preuves de lecture : [public-oracle.json](../tests/first-hour/public-oracle.json).
Rejeu sans clone, téléchargement ni LLM, sur les clones publics déjà présents :

```bash
python3 scripts/first-hour-bench.py \
  --binary target/release/code-explorer \
  --repos-root /chemin/vers/les/clones-existants \
  --output /chemin/vers/les/preuves \
  --reindex
```

Le script vérifie les révisions du banc, rejoue les dix questions CLI/MCP, compare
les deux modes d’impact, contrôle la parité CLI/MCP, le dépôt par défaut et les
catalogues avec/sans SFD. Il écrit les réponses brutes et `summary.json` ; Q9 reste
une limite observée, pas un test annoncé vert.
