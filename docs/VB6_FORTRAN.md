# VB6/VBA et Fortran : périmètre expérimental

Extensions reconnues (insensibles à la casse) : `.bas`, `.cls`, `.frm`, `.ctl` sous
l'identifiant `vb6` ; `.f`, `.for`, `.f77`, `.f90`, `.f95`, `.f03`, `.f08` sous `fortran`.
`.vb` reste exclu. Les anciens index sont régénérés par le mécanisme existant de
version du binaire ; les résultats de parsing sérialisés conservent désormais les portées.

## Extraction et liens

- VB : modules nommés par `Attribute VB_Name` (sinon nom du fichier), classes,
  formulaires, Sub, Function, Property Get/Let/Set. Les `.ctl` exigent un en-tête
  VERSION 5.00 pour ne pas confondre les fichiers de contrôle DB2/IDCAMS. Les contrôles du designer ne
  sont pas des appels. Deux grammaires amont, VB6 et VBA, partagent le contrat AST ;
  en cas d'erreur VB6, VBA est essayé et retenu s'il contient moins d'erreurs.
- VB : appels avec/sans `Call`, fonctions sans parenthèses, noms qualifiés par
  module, receveur dont le type est déclaré (`As`), masquage par paramètres et
  variables, visibilité Private, casse ignorée. Les Declare externes masquent les
  homonymes locaux. Les Property sont des symboles ; leurs lectures nues peuvent
  viser le getter, mais l'affectation à une propriété n'est pas résolue en setter.
- VB : les fichiers `.vbp` relient explicitement sources et projets ; cela évite
  de confondre les copies de classes de plusieurs applications d'un même dépôt.
  Sans VBP, seul un candidat unique dans l'ensemble sans projet est accepté.
  `IMPORTS` représente la dépendance de type ou de module qualifié, pas un mot-clé
  `Import` inexistant en VB6. Les modifications de VBP sont relues à chaque phase.
- Fortran : PROGRAM, MODULE, SUBROUTINE, FUNCTION, portées lexicales, CALL,
  expressions de fonctions, USE, ONLY, renommages, PRIVATE/PUBLIC et inclusions
  littérales Fortran/CPP vers les sources connues. Les unités externes partagent
  l'espace global : le même fichier ne gagne pas arbitrairement sur un homonyme.
- Les tableaux, arguments procédures, pointeurs de procédures et variables
  opaques empêchent les liens hasardeux. Une liste explicite d'intrinsèques
  numériques/tableaux/chaînes empêche les collisions communes avec des routines
  externes ; EXTERNAL permet de désigner une routine externe homonyme.
- Fortran fixe : labels colonnes 1–5, continuation colonne 6, source 7–72,
  identification après 72 ignorée, commentaires C/c/*/!, lignes physiques
  conservées dans le graphe. La normalisation précède le parsing libre.
- Les arêtes `DEFINES` suivent la structure ; les `CALLS` suivent le propriétaire
  lexical. Les ambiguïtés restent des diagnostics, jamais un choix du premier nom.

## Coût

Les index de modules/projets, noms globaux et membres de portée sont construits
une fois par phase. Chaque clé conserve au plus deux candidats : cela suffit à
prouver l'ambiguïté sans parcourir des milliers d'homonymes à chaque appel.
Les associations USE sont matérialisées une fois, y compris ONLY et renommages.
La résolution consulte les tables et remonte les portées lexicales ; elle ne
balaye pas tous les symboles du graphe pour chaque appel. La construction suit
les déclarations et les associations importées ; les fichiers partagés entre
plusieurs VBP impliquent plusieurs contextes explicites. Imports et appels
reconstruisent chacun leur index, pour rester cohérents en incrémental.

## Limites observées et périmètre non couvert

Prototype de graphe statique, pas compilateur ni émulation du runtime. Les arbres
partiels sont signalés et leurs sous-arbres ERROR ignorés ; un timeout est signalé.
Le délai est de deux secondes par grammaire et fichier (VB peut en essayer deux).

VB : pas de liaison COM/runtime, réflexion, With implicite, appels sur objet
retourné, graphe d'événements, instances par défaut de classes, variables objet
inférées par affectation ou projets externes référencés. Les en-têtes de procédures
conditionnels complexes ne sont pas extraits. Pas de choix de configuration CPP/VBA.
Le corpus public mesuré est VB6 ; VBA7 est couvert par tests synthétiques, pas par
un second patrimoine VBA réel. L'encodage dépend du lecteur existant ; aucune
promesse nouvelle de prise en charge de toutes les pages de codes historiques.

Fortran : pas d'expansion CPP/INCLUDE, résolution générique d'interface, réexport
transitif USE, liaison de sous-modules, dispatch de types dérivés, pointeurs ou
callbacks, COMMON/EQUIVALENCE ni analyse des données. Les fichiers inclus doivent
être déjà connus du pipeline : `.inc` n'est pas attribué arbitrairement à Fortran.
La liste d'intrinsèques est conservatrice et non exhaustive. Les routines externes
sans déclaration EXTERNAL et déclarées comme scalaires peuvent rester sans lien.
Les tabulations dans les six premières colonnes, labels fixes invalides et
continuations de littéraux caractères sont refusés avec un diagnostic de ligne.
Pas de conversion EBCDIC ni de dialectes propriétaires ; pas de format fixe à 132
colonnes. Une absence de lien ne prouve pas qu'une routine est morte.

## Licences et reproduction

Runtime tree-sitter 0.24.7 conservé. Les trois parsers C sont générés en ABI 14 par
`tree-sitter-cli 0.25.10 generate --abi 14`. Grammaires et scanners amont inchangés :

- [VB6/VBA, MIT, commit 83c5c3c3](https://github.com/harumiWeb/tree-sitter-vba/blob/83c5c3c3c7210468fb6745b585b5fb6532aa2376/LICENSE) ; [provenance locale](../vendor/tree-sitter-vb6/PROVENANCE.md).
- [Fortran, MIT, commit c5ddc470](https://github.com/stadelmanma/tree-sitter-fortran/blob/c5ddc47097a9e32af0c34885d5df615fd6ba575b/LICENSE) ; [provenance locale](../vendor/tree-sitter-fortran/PROVENANCE.md).

Les parsers générés sont volumineux (environ 153,4 Mio de C cumulés), mais la
construction ne nécessite ni Node ni téléchargement des grammaires. Les notices
MIT sont conservées, les fixtures tierces de l'amont ne sont pas incorporées.
VB.NET est volontairement exclu pour la provenance insuffisante identifiée dans
le chantier précédent. Aucune grammaire GPL n'a été ajoutée.

Banc : [vérité terrain](bench/vb6-fortran-2026-10-22/VERITE_TERRAIN.md),
[résultats](bench/vb6-fortran-2026-10-22/RESULTATS.md),
[audits et charge](bench/vb6-fortran-2026-10-22/verify.py).
