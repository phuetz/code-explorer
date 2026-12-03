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

## Appels JavaScript et TypeScript

Dans une classe, `this.m()` suit le propriétaire lexical, y compris depuis une
fonction fléchée. Une classe abstraite expose ses signatures. Un appel peut
pointer vers le contrat abstrait lorsque le corps exécuté reste indéterminé.
Les méthodes homonymes de classes distinctes ont des identifiants distincts.
Relancer `code-explorer analyze . --force` pour mettre à jour les index existants.

`code-explorer path début arrivée --rel CALLS --max-depth 8` affiche un plus
court chemin dirigé et les éléments qui justifient chaque arête. On peut
utiliser aussi les identifiants exacts affichés par `context`. `path` est disponible
dans le profil MCP par défaut.

## Contexte d’un symbole

`context` affiche la signature des fonctions et méthodes Rust, JavaScript,
TypeScript et Python. Pour ces langages, le nom indexé sert de repli quand la
déclaration ne peut pas être relue. `context <symbole> --with-source` en CLI et
`include_source: true` en MCP ajoutent un extrait de 120 lignes et 4 096 octets
UTF-8 au maximum, après vérification de l’empreinte du fichier. `n.source_truncated`
signale une coupe. `n.source_unavailable` donne la raison d’un extrait indisponible.
Un index créé sans empreintes de fichier peut être régénéré avec
`code-explorer analyze --force`. `outgoing_total` et
`incoming_total` comptent les arêtes distinctes après filtrage.
`outgoing_truncated` et `incoming_truncated` signalent une liste limitée à
1 000 arêtes.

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

Le catalogue par défaut contient 8 outils essentiels. `mcp --all-tools` active
le catalogue complet de 28 outils d’analyse. `mcp --sfd-tools` ajoute trois
outils SFD (`list_sfd_pages`, `write_sfd_draft`, `validate_sfd`) au catalogue choisi
et active leur exécution.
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

## Impact amont : sans expansion du propriétaire par défaut

La CLI et le MCP désactivent l’expansion vers les classes/structures propriétaires
par défaut. Les commandes suivantes utilisent donc déjà le mode sans expansion :

```bash
code-explorer impact 'Function:src/flask/app.py:make_response' --direction upstream
code-explorer impact TrimShortHTML --direction upstream
```

En MCP, omettre `expand_owners` ou passer `"expand_owners": false` conserve ce
défaut. Pour élargir le parcours amont aux consommateurs du type propriétaire,
ajouter `--expand-owners` dans la CLI ou passer `"expand_owners": true` en MCP.
L’option CLI `--no-owner-expansion` est conservée pour compatibilité et reproduit
le défaut ; elle ne réduit pas davantage le résultat. `--depth` limite la profondeur et `--exclude-tests` exclut les tests.

Sans expansion, seules les arêtes d’appartenance (`HasMethod`, `HasProperty`,
`HasAction`) vers l’amont sont retirées du parcours. Le parcours aval et les
méthodes utilisées comme points de départ d’une requête de classe restent
identiques. Le défaut interne historique de `ImpactOptions` reste `true`, mais
la CLI et le MCP transmettent explicitement leur propre valeur, `false`.

Lors du banc historique, la suppression systématique dans le moteur partagé
avait fait échouer `impact_walks_membership_edges_in_both_directions`. Q3,
`mergeHeaders`, passait de six symboles utiles à son seul constructeur : le
chemin constructeur → classe Ky → create était nécessaire à ce cas. L’expansion
reste donc disponible explicitement dans la CLI et le MCP pour retrouver ces
appelants, au risque d’ajouter des consommateurs sans lien direct avec l’appel.

Les mesures ci-dessous sont celles du banc historique après correction Go,
à profondeur 5, **pas une nouvelle mesure du défaut actuel**. Le mode alors
appelé « défaut » correspond à **avec expansion** ; les lignes sont renommées
pour comparer les deux modes sans ambiguïté :

| Cas | Mode | Résultats | Témoins retrouvés | Rappel sur témoins | Précision confirmée minimale |
|---|---|---:|---:|---:|---:|
| Q6 Flask | avec expansion | 81 | 5/5 | 100 % | ≥ 6,17 % |
| Q6 Flask | sans expansion (défaut actuel) | 5 | 5/5 | 100 % | 100 % |
| Q10 Hugo | avec expansion | 55 | 22/30 | 73,33 % | ≥ 40 % |
| Q10 Hugo | sans expansion (défaut actuel) | 19 | 19/30 | 63,33 % | 100 % |
| Q3 ky | avec expansion | 6 | 6/6 | 100 % | 100 % |
| Q3 ky | sans expansion (défaut actuel) | 1 | 1/6 | 16,67 % | 100 % |

Le rappel est mesuré sur un oracle figé de témoins lus dans le code, **pas sur
l’ensemble des appels dynamiques possibles**. La précision minimale est le nombre
de témoins confirmés divisé par tous les résultats : les résultats hors oracle ne
sont pas déclarés faux. Q10 inclut explicitement onze wrappers de
`page__per_output.go` pour rendre visible la perte de rappel liée aux interfaces.
Les cinq appelants directs de `TrimShortHTML` restent présents dans les deux modes.
Le mode sans expansion perd trois wrappers vrais trouvés avec expansion.

Oracle et preuves de lecture : [public-oracle.json](../tests/first-hour/public-oracle.json).
Le [script du banc](../scripts/first-hour-bench.py) passe explicitement
`--expand-owners` pour son mode `legacy` (MCP : `"expand_owners": true`) et
`--no-owner-expansion` pour `no-owner` (MCP : `"expand_owners": false`).
Sa parité CLI/MCP a été rejouée sur une fixture synthétique ; le banc complet
Flask/Hugo/ky n’a pas été rejoué ici : il nécessite les dépôts aux révisions
figées dans l’oracle. Les chiffres ci-dessus restent historiques.
Pour comparer les modes sur un index existant,
choisir explicitement le mode avec expansion, puis le défaut sans expansion :

```bash
code-explorer impact TrimShortHTML --direction upstream --depth 5 --expand-owners
code-explorer impact TrimShortHTML --direction upstream --depth 5
```

En MCP, les deux appels correspondants utilisent `"expand_owners": true` puis
`"expand_owners": false`, avec `"direction": "upstream"` et `"max_depth": 5`.
Les chiffres historiques ne garantissent pas les résultats d’un index reconstruit
avec une autre révision du moteur ou des dépôts. Q9 reste une limite observée,
pas un test annoncé vert.
