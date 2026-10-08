# Rapport d'audit (`code-explorer report --audit`)

Le rapport d'audit est une extension de la commande `report`, pas une commande à part : il réutilise le gabarit de
`generate pdf` (couverture, sommaire, feuille de style d'impression) pour produire **un seul fichier HTML imprimable**,
sans script ni ressource externe. Le même contenu sort en Markdown, en JSON ou en PDF.

```bash
code-explorer analyze .                                   # une fois
code-explorer report --format html --output audit.html    # rapport autonome
code-explorer report --format pdf  --output audit.pdf     # PDF (Node + Playwright, comme `generate pdf`)
code-explorer report --format md   --output audit.md
code-explorer report --audit --format json                # toutes les données, y compris tous les candidats au code mort
```

| Option | Effet |
|---|---|
| `--since <jours>` | fenêtre de l'historique git pour points chauds et couplage (365 par défaut pour l'audit) |
| `--annotations <fichier>` | verdicts du consultant, relus à la génération (voir plus bas) |
| `--include-third-party`, `--include-file`, `--exclude-file` | corrigent le périmètre des fichiers tiers (voir plus bas) |
| `--output <fichier>` | fichier de sortie (par défaut `rapport-audit-<dépôt>.<ext>`) |

`report` sans `--audit` ni `--format html|md|pdf` garde son comportement de synthèse (texte ou `--json`).

## Rubriques

Périmètre (commit, langages, fichiers tiers exclus, profondeur d'historique) · synthèse (sans note globale) · points
chauds · cycles · couplage temporel · propriété agrégée · code mort « à confirmer » · complexité · plan d'action ·
confirmés / à confirmer · annexes (méthode et limites, fichiers tiers, annotations).

Chaque constat porte un identifiant stable (`HOT-`, `CYC-`, `CPL-`, `OWN-`, `DED-`, `CPX-` + 8 caractères
hexadécimaux), un `fichier:ligne` (le fichier seul pour un fait qui porte sur tout le fichier) et la commande, à lancer
depuis la racine du dépôt, qui le reproduit. Les cycles n'ont pas de commande par constat : le CLI n'a pas de
sous-commande `cycles` (voir l'outil MCP `find_cycles` ou l'export JSON).

## Ce que les données générées ne contiennent jamais

* aucun nom ni courriel d'auteur : la propriété est agrégée en comptes et répartitions ;
* aucun chemin absolu de la machine qui l'a produit ;
* aucun lien ni image externe : même une note d'annotation qui contient un lien Markdown est aplatie en texte, et le
  HTML final est contrôlé avant écriture.

`--redact-notes` remplace par « (adresse retirée) » toute adresse web ou e-mail écrite dans une note : le document final
n'en porte alors aucune (un nom écrit en clair n'est pas détectable). Sans l'option, le rapport signale « Notes à
relire avant remise » et la génération avertit sur stderr.

Un test de bout en bout (`crates/code-explorer-cli/tests/audit_report.rs`) vérifie ces points contre `git log` du dépôt
de test. Ce que le consultant écrit lui-même dans une note est son texte : relire le rapport annoté avant de le remettre.

## Fichiers tiers, minifiés et générés : exclus sur preuve seulement

Un fichier n'est écarté des analyses (code mort, points chauds, couplage, propriété, complexité, cycles) que s'il porte
la **preuve de sa provenance**. Les cas ambigus sont conservés : **un nom qui ressemble à une bibliothèque, une longue
ligne, un en-tête de licence (même versionné, même `/*! … */`), un commentaire dans le corps du fichier ou une phrase
comme « do not edit » ne prouvent rien** (`Scripts/bootstrap-customer.js`, `// The Foo class is generated…` restent
dans l'analyse). Le rapport affiche en annexe B la liste complète des fichiers écartés, avec la preuve de chacun.
Règles (`crates/code-explorer-core/src/config/third_party.rs`) :

* **gestionnaire de paquets** : `node_modules/`, `bower_components/`, `.nuget/`, `packages/Nom.1.2.3/`, fichiers
  verrous (`package-lock.json`, `packages.lock.json`, `Cargo.lock`…) ;
* **bibliothèque embarquée** : un dossier conventionnel (`Scripts/`, `wwwroot/lib/`, `vendor/`, `lib/`…) **et** une
  signature : bannière NuGet (« NUGET: BEGIN LICENSE TEXT »), ligne d'en-tête qui **commence** par l'annonce d'une
  bibliothèque connue **suivie aussitôt de sa version** (« jQuery v1.10.2… », « Bootstrap v3.0.0… »), dans un bloc qui
  indique une licence, et qui n'est pas une remarque (« Lodash is not used in this module » n'est pas une bannière ;
  « Lodash compatibility layer for Acme release 1.2.3 » non plus : la version n'est pas celle de Lodash), entrée de `libman.json` (les fichiers qu'elle liste dans
  `files`, jamais leurs voisins d'une destination partagée ; sans `files`, un dossier dédié à la bibliothèque comme
  `wwwroot/lib/jquery`), identifiant de `packages.config`
  égal au nom du fichier, dossier portant le nom d'une dépendance de `package.json` / `bower.json`, ou `vendor/` d'un
  projet composer / Go ;
* **minifié** : seulement la forme minifiée (`.min.`, ligne de 1 000 caractères ou plus) d'une bibliothèque prouvée comme
  ci-dessus. Une longue ligne seule ne prouve rien : un fichier métier peut porter un tableau de 300 tarifs sur une
  ligne ;
* **généré** : le commentaire **en tête de fichier** (avant tout code) commence une ligne par une déclaration :
  `<auto-generated>`, `Generated by…`, `This code was generated by…`, `Code generated…`, `@generated`.

Corriger une erreur (dans les deux sens) : `--include-file <chemin>` remet un fichier (chemin, dossier terminé par `/`,
ou motif avec `*`), `--exclude-file <chemin>` en écarte un (listé comme « décision du consultant »), ou le fichier
`.codeexplorer/third-party.json` (`{"keep": [], "drop": []}`, lu automatiquement). `--include-third-party` remet tout.
Ces options existent sur `analyze`, `report`, `coverage`, `hotspots`, `coupling` et `ownership`.

Limites : la preuve est lexicale. Un texte écrit à la main qui imite exactement la bannière d'une bibliothèque connue
(nom, version aussitôt après, licence dans le bloc) dans un dossier conventionnel est écarté : le rapport le liste avec sa
preuve et `--include-file` le remet. Seuls les fichiers de code que l'indexeur lit portent l'étiquette ; un outil tiers sans bannière ni manifeste
(par exemple les scripts d'un rapport dotCover) n'est pas reconnu : le décider avec `--exclude-file`.

## Ce que valent les suspicions

Le graphe est syntaxique : il ne voit pas une méthode passée comme délégué, ni laquelle de sept méthodes `Execute` reçoit
un appel. Le rapport relit donc le code avant de recommander quoi que ce soit :

* **actualité de l'index** : les empreintes des fichiers enregistrées à l'indexation sont comparées au code sur disque ;
  un fichier modifié depuis ne prouve rien (cycle jamais « vérifié », preuve du code mort « non vérifiée ») et le rapport
  liste les fichiers périmés. Un fichier **ajouté** depuis (présent sur disque, absent de l'index) rend l'index
  incomplet : le graphe d'appels et les comptes de noms l'ignorent, donc plus aucune preuve forte ni cycle prouvé tant
  que l'index n'est pas reconstruit. Les exclusions données à `analyze` en ligne de commande ne sont pas enregistrées :
  les persister dans `.codeexplorer/config`, sinon les fichiers exclus apparaissent comme ajoutés. Relancer
  `code-explorer analyze` avant de remettre un rapport ;
* **appels** : la recherche d'un appel ignore les commentaires et les chaînes (un appel retiré mais cité dans un
  commentaire n'est pas un appel) ;
* **code mort** : preuve *forte* = méthode privée, sans attribut ni redéfinition, dont le nom n'apparaît nulle part ailleurs
  dans le code (chaînes et commentaires compris) ; *moyenne* = nom cité nulle part mais publique, redéfinie ou annotée ;
  *faible* = nom cité ailleurs. Les candidats sont listés dans cet ordre ; le plan d'action ne recommande d'examiner que
  les forts ;
* **cycles** : « existence prouvée » seulement si chaque arête est retrouvée dans le corps de l'appelant (hors
  commentaire), porte un nom unique, dans des fichiers à jour, **et si le récepteur est prouvé** : appel non qualifié ou
  `this` dans la même classe (même espace de noms), appel statique par nom de classe, ou variable déclarée du type de la
  cible. Un type écrit avec son espace de noms (`System.Random`) n'est la classe locale `Random` que si c'est son nom
  qualifié complet ; un type nu se résout par l'espace de noms commun, ou par un `using` de l'espace de noms de la cible si
  aucune autre classe ne porte ce nom. Un appel non qualifié n'est pas prouvé si une variable, un paramètre ou un
  paramètre de lambda du même nom est dans la portée (le délégué masque la méthode). Un appel via une
  variable d'un autre type (`service.Next(n)` avec `service` de type `System.Random`), une interface, une expression ou
  `base` n'est pas prouvé. Un nom déclaré dans le fichier de l'appelant est une variable, même s'il s'écrit comme la
  classe : `System.Random Calculator; Calculator.Next(n)` n'appelle pas la classe locale `Calculator` ; sinon la cellule dit ce qui n'est pas prouvé. Un cycle
  prouvé n'est pas un défaut en soi (récursion voulue) ; le plan demande de décider, pas de « casser » ;
* **annotations** : un constat annoté `false_positive` ne figure plus au plan d'action.

La résolution des appels elle-même n'a pas été modifiée.

## Annotations : confirmés / à confirmer

Au premier passage, un squelette « tout à confirmer » est écrit dans `.codeexplorer/audit-annotations.json` (jamais
écrasé ensuite). Le consultant y note ses verdicts :

```json
{
  "version": 1,
  "annotations": [
    { "id": "DED-2effc8b9", "status": "false_positive", "note": "passée comme délégué à SSLOptions" },
    { "id": "DED-b857a838", "status": "confirmed", "note": "vérifié avec l'équipe, supprimable" }
  ]
}
```

Statuts : `confirmed`, `to_confirm`, `false_positive`. Un identifiant désigne ce que le constat *est* (fichier + symbole,
paire de fichiers, membres du cycle), pas sa position dans la liste : le verdict survit à une régénération. Un fichier
d'annotations invalide fait échouer la commande ; les annotations qui ne correspondent plus à aucun constat sont
comptées comme obsolètes.
