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
