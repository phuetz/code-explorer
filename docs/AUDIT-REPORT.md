# Rapport d'audit (`code-explorer report --audit`)

L'indexation exclut désormais les symboles des sources tierces, minifiées et
générées avant l'analyse AST. Leurs nœuds File restent disponibles pour expliquer
le périmètre ; `meta.json` compte les candidats exclus par motif. Pour analyser
aussi leur code, réindexer avec `code-explorer analyze . --include-generated`
(ou `--include-third-party`). Les options du rapport filtrent les symboles déjà
indexés ; elles ne recréent pas ceux qui ont été exclus à l'indexation.

Le rapport d'audit est une extension de la commande `report`, pas une commande à part : il réutilise le gabarit de
`generate pdf` (couverture, sommaire, feuille de style d'impression) pour produire **un seul fichier HTML imprimable**,
sans script ni ressource externe.

```bash
code-explorer analyze .                                   # une fois
code-explorer report --format html --output audit.html    # rapport autonome
code-explorer report --audit --format json                # toutes les données, y compris tous les candidats au code mort
code-explorer report --format md   --output audit.md      # même contenu en Markdown (non testé de bout en bout)
code-explorer report --format pdf  --output audit.pdf     # PDF (Node + Playwright) (non testé)
```

| Option | Effet |
|---|---|
| `--since <jours>` | fenêtre de l'historique git pour points chauds et couplage (365 par défaut pour l'audit) |
| `--annotations <fichier>` | verdicts du consultant, relus à la génération (voir plus bas) |
| `--redact-notes` | remplace par « (adresse retirée) » toute adresse web ou e-mail écrite dans une note |
| `--include-third-party`, `--include-file`, `--exclude-file` | corrigent le périmètre des fichiers tiers |
| `--output <fichier>` | fichier de sortie (par défaut `rapport-audit-<dépôt>.<ext>`) |

`report` sans `--audit` ni `--format html|md|pdf` garde son comportement de synthèse (texte ou `--json`).

Le rapport est un **support de travail pour un consultant**. Il liste des indices lus dans le code ; il ne démontre
ni qu'un fichier est tiers, ni qu'un cycle existe à l'exécution, ni qu'une méthode est inutilisée.

## Rubriques

Périmètre (commit, langages, fichiers tiers exclus, profondeur d'historique) · synthèse (sans note globale) · points
chauds · cycles · couplage temporel · propriété agrégée · code mort « à confirmer » · complexité · plan d'action ·
confirmés / à confirmer · annexes (méthode et limites, fichiers tiers, annotations).

Chaque constat porte un identifiant (`HOT-`, `CPL-`, `OWN-`, `DED-`, `CPX-`, `CYC-` + 8 caractères hexadécimaux), un
`fichier:ligne` et une commande de reproduction sans chemin absolu. Les cycles n'ont pas de commande par constat : le CLI
n'a pas de sous-commande `cycles` (voir l'outil MCP `find_cycles` ou l'export JSON).

## Contrat

Ce qui suit est **tout ce que le rapport garantit**. Chaque ligne `G` est une garantie *avec ses conditions* ; la
dernière colonne nomme les tests qui la couvrent, et le test `every_guarantee_of_the_contract_is_covered_by_a_named_test`
(`crates/code-explorer-cli/tests/audit_contract.rs`) échoue si une garantie n'a pas de test ou si un test cité n'existe
plus. Les lignes `N` listent les cas qu'**aucun test ne couvre** : pour eux, rien n'est garanti.

Une garantie ne vaut que pour les cas que ses tests exécutent ; elle n'est pas universelle. Un test nommé « jamais » ou
« prouve » ne prouve que son exemple.

### Périmètre : fichiers tiers, minifiés et générés

Un fichier est écarté des analyses (code mort, points chauds, couplage, propriété, complexité, cycles) quand l'un des
indices ci-dessous est constaté. Ce sont des indices **lexicaux** (chemin, texte de l'en-tête, manifeste), pas une
preuve de provenance.

| Id | Garantie, avec ses conditions | Tests |
|---|---|---|
| G1 | **Chemin d'un gestionnaire de paquets.** Un fichier sous `node_modules/` ou `packages/Nom.1.2.3/`, et les fichiers verrous `packages.lock.json`, `package-lock.json`, `Cargo.lock`, sont écartés sans lire leur contenu ; un dossier `Packages` sans version ou un `lock.json` ne le sont pas. Les autres dossiers et verrous de la même liste (`bower_components`, `jspm_packages`, `.nuget`, `yarn.lock`…) suivent la même règle de code mais ne sont pas testés un par un. | `package_manager_territory_and_lock_files_are_proven_by_path` |
| G2 | **Bannière de bibliothèque.** Un fichier d'un dossier conventionnel (testés : `Scripts/`, `static/js/`) est écarté si le bloc de commentaires de tête contient le bloc de licence NuGet (`NUGET: BEGIN LICENSE TEXT`), ou une ligne qui **commence** par le nom d'une bibliothèque connue **immédiatement suivi** d'une version pointée (`jQuery v1.10.2`, `Lodash 4.17.21`), avec un terme de licence dans le bloc et sans marqueur de remarque (« not », « replaced »…). Hors dossier conventionnel, la même bannière n'écarte rien. | `embedded_mvc5_scripts_are_proven_by_their_banner`, `a_library_banner_outside_a_conventional_folder_proves_nothing`, `a_sentence_that_starts_with_a_library_name_is_not_its_banner` |
| G3 | **Manifestes.** Un `packages.config` écarte un fichier dont le nom est celui d'un de ses identifiants (`jquery-1.10.2.js` si `jQuery` est déclaré, pas `jquery.monplugin.js`) ; un `libman.json` écarte les fichiers qu'il liste dans `files`, jamais leurs voisins d'une destination partagée ; un `package.json` écarte un dossier de bibliothèque portant le nom d'une dépendance ; un `vendor/` n'est écarté que s'il porte le marqueur composer (le marqueur Go existe dans le code, il n'est pas testé). Un manifeste illisible n'écarte rien. | `manifests_are_proofs`, `libman_declares_its_files_not_the_neighbours_of_a_shared_destination`, `broken_manifests_prove_nothing`, `libman_declares_its_files_and_not_the_clients_scripts_beside_them` |
| G4 | **Code généré.** Un fichier est écarté si le bloc de commentaires **en tête de fichier**, avant tout code, commence une ligne par une déclaration (formes testées : `<auto-generated>`, `Generated by:`, `Code generated`, `@generated`). Un nom comme `Form1.Designer.cs` ou `Api.generated.cs` sans cet en-tête, ou la même phrase dans le corps du fichier, n'écarte rien. | `generation_is_declared_in_the_leading_block_only`, `leading_block_stops_at_the_first_code`, `a_name_like_designer_proves_nothing_without_the_header` |
| G5 | **Minifié.** Seule la forme minifiée (`.min.` et ligne de 1 000 caractères ou plus) d'une bibliothèque déjà reconnue par G2 ou G3 est écartée. Une longue ligne seule (300 tarifs sur une ligne) ne l'est pas. | `the_minified_form_of_a_proven_library_is_minified`, `a_long_line_alone_never_proves_minification` |
| G6 | **Cas conservés, exemples exécutés.** Restent dans l'analyse : `Scripts/bootstrap-customer.js`, `jquery-orders.js`, `modernizr-checkout.js`, `jquery.monplugin.js` ; un en-tête de société (« Acme Billing », LGPL) ; `/*! Acme Customer Portal v1.2.3 \| MIT License */` ; une bannière inconnue (`Tiny Slider v2.3.1`) ; un commentaire qui cite jquery ou modernizr ; « Lodash is not used in this handwritten pricing module » et les autres remarques testées ; « Lodash compatibility layer for Acme checkout release 1.2.3, MIT license » ; une annonce versionnée sans licence ; « Do not edit… », « not generated code », « The foo class is generated by… » dans un commentaire du corps. **Seules ces formulations sont garanties** : voir N1 pour une formulation voisine qui est écartée. | `handwritten_code_is_never_set_aside_on_a_name_or_a_comment`, `a_name_that_looks_like_a_library_proves_nothing`, `a_company_licence_header_is_not_a_library_banner`, `handwritten_comments_never_exclude_a_file`, `a_sentence_naming_lodash_does_not_set_a_business_script_aside`, `a_version_that_belongs_to_the_product_does_not_make_a_library_banner` |
| G7 | **Liste et indice.** Le rapport affiche en annexe B chaque fichier écarté avec l'indice constaté, et le nombre de fichiers écartés est repris par `coverage` (JSON) et `hotspots` (message sur stderr) ; `coupling` et `ownership` ne sont pas testés (N8). | `the_report_lists_every_excluded_file_with_its_proof`, `summary_lists_each_file_with_its_proof`, `coverage_and_git_commands_mention_the_exclusion` |
| G8 | **Correction du périmètre.** `--include-file` remet un fichier (chemin, dossier terminé par `/`, motif avec `*`), `--exclude-file` en écarte un (listé « décision du consultant »), `.codeexplorer/third-party.json` (`{"keep": [], "drop": []}`) est lu, `--include-third-party` remet tout et le rapport le dit. | `include_file_and_exclude_file_let_the_consultant_correct_the_scope`, `include_third_party_restores_the_candidates_and_says_so`, `config_file_decisions_are_read`, `the_consultant_can_keep_a_file_or_set_one_aside`, `include_third_party_restores_every_candidate` |
| G9 | **Effet sur les constats.** Un fichier écarté ne produit aucun candidat au code mort ni aucune entrée de complexité, et les chemins écartés n'entrent pas dans la liste des points chauds. Couplage et propriété ne sont pas testés (N8). | `third_party_and_tests_stay_out_of_the_findings`, `only_proven_third_party_files_are_left_out`, `html_report_is_self_contained_and_leaves_third_party_out`, `coverage_and_git_commands_mention_the_exclusion` |
| G24 | **Exclusion visible.** Tout fichier écarté automatiquement (hors décision du consultant et hors `--include-third-party`) porte le statut « exclu, à valider » ; le rapport donne leur nombre et celui des symboles qu'ils contiennent (JSON `scope.excluded_to_validate_*`, ligne de la synthèse, encadré du périmètre, annexe B), et le plan demande de les valider. Une décision `--exclude-file` n'est pas comptée comme à valider. | `a_file_set_aside_automatically_is_listed_as_excluded_to_validate` |

### Code mort et cycles : ce que « retrouvés dans le code » veut dire

Le graphe est syntaxique. Le rapport relit le code pour classer ses suspicions ; il ne résout pas les types. Pour les cycles, il ne retient donc que l'appel direct dans une même classe C# dont toute la hiérarchie est lue dans le dépôt : sa cible ne dépend d'aucun type que la relecture ne voit pas. Tout le reste est « suspect », même quand l'appel atteint bien sa cible.

| Id | Garantie, avec ses conditions | Tests |
|---|---|---|
| G10 | **Niveaux du code mort.** Un candidat est classé *fort* si sa déclaration est privée, sans attribut ni redéfinition, et que son nom n'apparaît nulle part ailleurs dans le code (chaînes et commentaires compris) ; *moyen* si son nom n'est cité nulle part mais qu'il est public, redéfini ou annoté ; *faible* si son nom est cité ailleurs ; *non vérifié* si le fichier a changé depuis l'indexation. Ce classement ne dit pas que la méthode est supprimable. | `evidence_is_strong_only_for_a_private_unmentioned_symbol`, `declaration_reads_visibility_override_and_attribute`, `declarations_are_told_from_calls`, `dead_candidates_whose_name_is_cited_elsewhere_are_flagged`, `dead_code_candidates_are_sorted_by_the_evidence_the_sources_give` |
| G11 | **Appel retrouvé.** Une arête de cycle n'est retrouvée que si le nom de la cible apparaît comme appel dans le corps de l'appelant, commentaires et chaînes mis à part (en C#, chaînes verbatim, brutes `"""…"""` et interpolées dont les trous contiennent d'autres chaînes comprises), si ce nom n'est porté que par une méthode du graphe, et s'il n'est déclaré qu'une fois dans le fichier cible, surcharges comprises et quelle que soit la mise en forme (signature sur deux lignes, type tuple ou nullable) ; sinon le cycle est « suspect ». | `a_call_that_is_only_a_comment_or_a_string_is_not_a_call`, `comments_and_strings_are_blanked_but_lines_and_columns_stay`, `an_edge_is_proven_by_the_callers_body_and_a_unique_name`, `same_name_declared_twice_in_the_target_file_is_ambiguous`, `a_cycle_through_a_shared_method_name_is_suspect_not_verified`, `overloads_are_counted_whatever_the_layout`, `overloads_in_the_target_file_keep_the_edge_unproven`, `overloads_split_across_lines_are_not_a_unique_target` |
| G12 | **Seul l'appel direct dans une même classe C# est retrouvé.** L'arête n'est retrouvée que pour un appel direct `Nom(…)`, sans récepteur, d'une méthode C# (`.cs`) vers une méthode de la même classe dans le même fichier, quand : la classe est le seul type de ce nom dans le graphe et n'est pas `partial` ; chaque type de sa liste de bases est une interface ou une classe du dépôt, de nom unique, déclarée dans le même espace de noms que le fichier qui la nomme (un seul espace de noms par fichier), dont la propre liste de bases suit la même règle, sans `#if` ni échappement Unicode dans son fichier ; le corps de l'appelant n'emploie ce nom que comme appel direct ou membre d'un autre objet (aucune variable, paramètre, lambda, motif, déconstruction, `out var` ou fonction locale du même nom, sur une ou plusieurs lignes) ; la cible n'est pas un membre d'`object` (`ToString`, `Equals`…), ne porte pas `[Conditional]`, et son fichier n'a ni `#if` ni identifiant écrit avec un échappement Unicode (`N\u0065xt`). **Tout appel par un récepteur est refusé, quel que soit le type déclaré** : `this.`, `base.`, une variable, un champ ou une propriété (même typés de la classe cible), un nom de classe — cas `Base.Calculator` : `class Base { protected System.Random Calculator { get; } }`, accesseurs sur la même ligne ou la suivante, déclaration multiple, puis `Calculator.Next(n)` dans `class Calculator : Base` —, une expression. Sont aussi refusés : une classe qui hérite d'un type hors du dépôt (`System.Random`, `System.IDisposable`), directement ou par une base du dépôt ; une base nommée comme un type du dépôt déclaré dans un autre espace de noms (`using System;` puis `: Random` alors que le dépôt a `App.Random`) ; une variable déclarée dans une autre méthode du fichier ; tout autre langage que le C#. | `only_a_direct_call_in_the_same_class_proves_its_target`, `an_interface_typed_receiver_or_another_class_is_not_the_callee`, `a_call_through_an_external_receiver_does_not_prove_the_internal_target`, `a_namespace_qualified_type_is_not_a_local_class_of_the_same_name`, `a_local_delegate_hides_the_method_it_shares_a_name_with`, `a_variable_named_like_the_class_does_not_make_a_static_call`, `a_member_declared_in_another_file_with_an_external_type_proves_nothing`, `a_class_whose_hierarchy_leaves_the_code_base_proves_no_direct_call`, `code_the_compiler_may_drop_proves_nothing`, `only_csharp_calls_are_verified`, `a_cycle_through_an_external_receiver_is_not_proven`, `a_system_type_is_not_the_local_class_with_the_same_short_name`, `a_local_delegate_hides_the_method_it_is_named_after`, `a_variable_named_like_the_class_does_not_prove_a_static_call`, `a_member_of_a_base_class_typed_externally_never_proves_a_cycle`, `a_base_class_property_never_proves_a_cycle_whatever_its_layout`, `a_direct_call_in_a_class_that_inherits_an_external_type_proves_nothing`, `a_variable_declared_in_another_method_does_not_type_the_receiver`, `a_call_removed_by_conditional_compilation_proves_nothing`, `a_base_named_like_a_type_of_another_namespace_proves_nothing` |
| G13 | **Cycle marqué « appels retrouvés dans le code ».** Un cycle ne porte cette mention que si G11 et G12 sont remplies pour chacune de ses arêtes ; sont exécutés le cas de deux méthodes qui s'appellent dans une classe sans base et celui d'une classe qui implémente une interface du dépôt (forme de la récursion réelle de managedcode/Storage). La mention ne dit pas que le cycle existe à l'exécution ; un cycle n'est pas en soi un défaut. | `a_cycle_the_code_proves_edge_by_edge_is_marked_verified`, `a_cycle_through_a_shared_method_name_is_suspect_not_verified`, `a_direct_call_in_a_class_implementing_an_interface_of_the_code_base_is_retrieved` |
| G14 | **Index à jour.** Un fichier modifié depuis l'indexation (empreinte différente) ne produit ni cycle « retrouvé » ni indice fort ; un fichier ajouté depuis l'indexation suspend tous les indices forts et tous les cycles retrouvés tant que l'index n'est pas reconstruit ; le rapport liste les fichiers concernés. | `a_file_edited_since_the_index_proves_nothing`, `a_file_edited_after_indexing_cannot_be_verified_by_a_comment`, `dead_code_evidence_is_withheld_for_a_file_edited_since_indexing`, `a_file_added_after_indexing_suspends_every_proof` |
| G15 | **Plan d'action.** L'action « décider du sort des cycles » ne reprend que des cycles de G13 (aucun cycle dont une arête passe par un récepteur, une classe héritant d'un type hors du dépôt, une surcharge ou du code conditionnel), et le plan ne reprend aucun constat annoté `false_positive`. | `a_cycle_the_code_proves_edge_by_edge_is_marked_verified`, `a_cycle_through_an_external_receiver_is_not_proven`, `a_base_class_property_never_proves_a_cycle_whatever_its_layout`, `a_direct_call_in_a_class_that_inherits_an_external_type_proves_nothing`, `a_variable_declared_in_another_method_does_not_type_the_receiver`, `annotations_change_status_and_are_counted` |
| G16 | **État de l'index.** `status` dit `INCOMPLETE` pour un index sans instantané du graphe, et ne dit pas « à jour » après une analyse qui a échoué. | `status_does_not_call_an_index_without_a_graph_snapshot_indexed`, `a_failed_analyze_does_not_leave_a_current_looking_status` |

### Contenu du document et annotations

| Id | Garantie, avec ses conditions | Tests |
|---|---|---|
| G17 | **Document autonome.** Le HTML d'une fixture complète ne contient ni `src="http`, ni `href="http`, ni `@import`, ni `url(http`, ni `<script`, ni `<link` ; avec une note d'annotation contenant un lien ou une image Markdown, un `mailto`, une URL ou un courriel, le HTML ne contient ni `href="http`, ni `src="http`, ni `<a href="https`, ni `<img` : le texte de la note reste, aplati. | `html_report_is_self_contained_and_leaves_third_party_out`, `an_annotation_cannot_put_an_external_link_in_the_report`, `external_links_become_plain_text` |
| G18 | **Pas d'identité d'auteur, pas de chemin absolu.** Sur un dépôt de deux auteurs, ni le HTML ni le JSON ne contiennent leurs noms ou courriels extraits de `git log`, ni le chemin absolu du dossier de travail ; les commandes de reproduction n'ont pas de chemin absolu. Les notes saisies par le consultant ne sont pas couvertes (N9). | `report_never_shows_an_author_name_email_or_local_path`, `no_author_name_or_email_in_the_audit`, `reproduction_commands_use_no_absolute_path` |
| G19 | **`--redact-notes`.** Toute adresse web ou e-mail écrite dans une note est remplacée par « (adresse retirée) » dans le document final ; le reste de la note est conservé ; sans l'option, la note est reproduite telle quelle et le rapport signale « Notes à relire avant remise ». | `redact_notes_leaves_no_address_in_the_final_document`, `redaction_removes_every_address_and_keeps_the_rest`, `urls_and_emails_in_free_text_are_detected` |
| G20 | **Annotations.** Le squelette `.codeexplorer/audit-annotations.json` est écrit au premier passage et jamais écrasé ; les statuts `confirmed`, `to_confirm`, `false_positive` sont relus et comptés ; un fichier invalide fait échouer la commande. Les identifiants des constats sont identiques entre deux exécutions sur les mêmes données. | `annotations_file_is_written_once_and_read_back`, `skeleton_round_trips_and_is_never_overwritten`, `missing_file_is_none_and_invalid_file_is_an_error`, `annotations_change_status_and_are_counted`, `identifiers_are_stable_across_runs`, `ids_are_stable_and_distinct` |
| G21 | **Sans historique git.** Le rapport de synthèse ne donne pas de note globale, et l'audit déclare l'historique et les points chauds indisponibles. Le couplage et la propriété sans historique ne sont pas testés (N8). | `summary_report_without_git_history_gives_no_grade` |
| G22 | **Formats.** `--format html` et `--audit --format json` sont produits ; un format inconnu est refusé. | `html_report_is_self_contained_and_leaves_third_party_out`, `identifiers_are_stable_across_runs`, `unknown_format_is_refused` |
| G23 | **Textes générés.** Le rapport ne dit ni qu'une existence de cycle est « prouvée » ni qu'un fichier n'est écarté que « sur preuve » ; il énonce les conditions de la mention « appels retrouvés dans le code », appelle « indice constaté » ce qui écarte un fichier, et liste ses cas non couverts en annexe A. | `the_generated_report_states_its_conditions_and_its_uncovered_cases` |

### Cas non couverts : rien n'est garanti

Ces cas ne sont couverts par aucun test. Quand le comportement a été **observé**, il est dit.

| Id | Cas | État |
|---|---|---|
| N1 | Un commentaire d'adaptation qui commence par le nom d'une bibliothèque, avec sa version collée et une licence : `// Lodash 4.17.21 adapter for Acme checkout; MIT license.` en tête d'un script de `Scripts/` | **Observé : le fichier est écarté par défaut** (0 fichier analysé) ; il apparaît « exclu, à valider » avec son nombre de symboles (G24). `--include-file` le remet. Tout texte manuscrit qui imite exactement une bannière connue est dans ce cas |
| N2 | Ce que la lecture lexicale de G12 ne voit pas : un appel redirigé par un générateur de source, un intercepteur (C# 12) ou un tissage d'IL (Fody, PostSharp) ; du code écrit dans une chaîne interpolée (`$"{…}"`) ; un fichier illisible pour l'indexeur | Non testé ; la règle refuse ce qui dépend d'un type, elle ne voit pas ce qui n'est pas dans les sources |
| N3 | `using static` et alias `using X = …` (sans effet attendu sur un appel direct, les membres de la classe étant cherchés d'abord) | Non testé |
| N4 | En-tête « généré » recopié sur du code écrit à la main | Non testé ; écarté par construction (G4 ne lit que le texte) |
| N5 | Fichiers que l'indexeur ne lit pas (C++ non UTF-8 observé sur un dépôt réel, langages non pris en charge) | Hors analyse ; ni tag tiers ni candidat |
| N6 | Index ancien sans empreintes de fichiers ; exclusions passées à `analyze` en ligne de commande puis oubliées dans la configuration (les fichiers exclus paraissent alors « ajoutés ») | Décrits par le rapport, non testés |
| N7 | Réflexion, injection de dépendances, délégués, interfaces, conventions de framework | Le graphe est syntaxique : **observé** que des méthodes passées comme délégué (`EnsureDot`) ou appelées explicitement (`ReadBuildUri`) figurent en candidats ; ils sont classés *faibles* |
| N8 | Formats Markdown et PDF ; Windows et macOS ; mode `watch` ; politique de fichiers tiers en incrémental ; effet de l'exclusion sur le couplage et la propriété ; mention des fichiers écartés dans `coupling` et `ownership` | Non testés de bout en bout |
| N9 | Un nom propre écrit dans une note libre ; une adresse écrite sans `://`, sans `www.` ni `@` | Non détectés par `--redact-notes` |
| N10 | La commande de reproduction d'un constat redonne-t-elle ce constat ? Un identifiant survit-il à un changement du code ? | Non testé ; contrôlé à la main sur cinq constats d'un dépôt réel |
| N11 | Précision et rappel sur un grand dépôt de production | Non mesurés : deux dépôts réels, quelques fixtures |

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

Statuts : `confirmed`, `to_confirm`, `false_positive` (garanties G15 et G20). Un identifiant désigne ce que le constat *est*
(fichier + symbole, paire de fichiers, membres du cycle), pas sa position dans la liste. Les annotations qui ne
correspondent plus à aucun constat sont comptées comme obsolètes.

Ce que le consultant écrit dans une note est son texte, reproduit tel quel (N9) : relire le rapport annoté avant de le
remettre.
