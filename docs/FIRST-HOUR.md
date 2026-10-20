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
masquent sont pris en compte. Un receveur de méthode explicitement déclaré est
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
