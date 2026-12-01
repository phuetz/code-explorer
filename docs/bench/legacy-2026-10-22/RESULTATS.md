# Résultats du banc ancien — 22 octobre 2026

Prototype : `a269836`. Référence compilée : `4cd2b3f9b3`.
Les deux versions utilisent les mêmes questions corrigées, SHA-256 :
`90cdabdd19b6963965242bda0792da7ff565467d1edc28fa9d2b509d81aa79dd`.

| Projet | Réponses exactes avant → après | TP / attendus après | Rappel | Précision | Pipeline médian (ms) avant → après | Index après (octets) |
|---|---:|---:|---:|---:|---:|---:|
| carddemo | 0/10 → 8/10 | 34/37 | 91.9 % | 64.2 % | 29 → 1408 | 21484853 |
| vb6 | 0/10 → 0/10 | 0/10 | 0.0 % | n.d. | 56 → 62 | 249952 |
| quadpack | 0/10 → 0/10 | 0/17 | 0.0 % | n.d. | 17 → 17 | 54135 |

COBOL : sur les 9 questions structurelles, 33 vrais positifs, aucun faux positif,
3 résultats manquants (DB2) : rappel 91,7 %, ratio TP/(TP+FP) de 100 %.
**Ce ratio agrégé n'est pas une mesure homogène de précision.** C01, C02 et C08
filtrent le chemin attendu et renvoient ce même chemin : ce sont des contrôles
de présence, incapables de produire un faux positif par construction. Seuls
C03–C07 évaluent ici la précision des dépendances : **30 TP, 0 FP**, soit 100 %
sur ces cinq questions seulement. C10 (DB2) ne renvoie rien : précision indéfinie.
Aucune conclusion de précision générale sur COBOL ne découle de ce banc.
La recherche documentaire C09 obtient 1 fichier pertinent et 19 autres : précision
5 %, rappel 100 %. Elle ne remplace pas une extraction READ/SELECT/ASSIGN.
Sur les 30 questions, 8 réponses exactes ; les 20 questions VB6/Fortran restent
sans réponse. Aucun support VB.NET n'est ajouté.

CardDemo : 106 candidats (44 programmes, 62 copybooks), 21 arbres partiels,
2 fichiers écartés à cause d'une tabulation en colonne 1 :
`app/cpy/CSLKPCDY.cpy:31` et `app/cpy/CUSTREC.cpy:6` ; zéro timeout observé.
Le compteur « Parsed 106 » ne signifie pas 106 analyses sémantiques complètes.
CardDemo a aussi servi à développer la grammaire amont : aucune généralisation
commerciale ne doit être déduite de ce score.

Validation finale : 647 tests réussis, 4 tests d'API live déjà ignorés ; 8 tests
COBOL inclus. Build CLI `--locked` réussi. Suite tierce de la grammaire : 30/31,
une différence de nœud attendu `exception_phrase` / obtenu `io_handler`, consignée
sans modifier la grammaire. Le cas est aussi vérifié sans erreur de syntaxe par
un test d'intégration COBOL. Le formatage global du dépôt préexistant ne passe pas ;
les nouveaux fichiers et les petits fichiers de registre modifiés sont formatés.

Les mesures détaillées, sorties, licences et annotations sont dans le rapport :
rapport auteur du lot du 22 octobre 2026.
Les corpus de QA sont retirés après mesure. `fetch.py` les récupère par commit et
vérifie l'archive et les fichiers ; `run.py` rejoue trois indexations et dix questions.

## Reprise après revue indépendante

Les chiffres ci-dessus restent ceux de la première livraison. La reprise corrige
les séquences alphanumériques, la hiérarchie DEFINES, le balayage du graphe pour
chaque CALL et la présentation de la vivacité. Les 30 questions et leurs attendus
restent inchangés : CardDemo 8/10, VB6 0/10, Fortran 0/10, mêmes TP/FP/FN.
652 tests passent, dont 12 tests d'intégration COBOL et un test unitaire de
diagnostic de disposition ; quatre tests d'API live restent ignorés. Build CLI
et `cargo check --locked --workspace --all-targets --exclude code-explorer-desktop`
réussis. Aucun test graphique Desktop.

CBACT01C avec `CR0001` en colonnes 1–6 de la ligne 170 : 1 → 91 nœuds,
0 → 34 CALLS. Les 34 appels sont exactement ceux du fichier intact.
Sur CardDemo, 848 → 0 arêtes DEFINES ont un paragraphe comme parent ; les 726 CALLS
restent identiques. Les tabulations refusées ont désormais un diagnostic localisé.

Mesure de charge, une passe par taille, binaire debug identique pour tous les
résultats finaux. Les copies gardent leurs noms PROGRAM-ID : les homonymes restent
ambigus. Ce banc mesure un coût algorithmique, pas une capacité de production.

| Copies CardDemo | Phase calls avant (ms) | Finale (ms) | Temps total avant → final (s, wrapper inclus) |
|---:|---:|---:|---:|
| 1 | 76 | 8 | 3.383 → 1.363 |
| 5 | 1809 | 50 | 10.122 → 6.389 |
| 10 | 6066 | 134 | 23.093 → 14.642 |
| 20 | 28830 | 206 | 63.719 → 44.790 |

`recheck.py` reproduit ces mesures et les cas `--single` / `--mutant`, avec les
commandes et empreintes binaires dans les résultats JSON. Les temps varient avec
la charge de la machine ; aucune répétition statistique n'est revendiquée ici.
Le banc initial, lui, garde trois indexations par projet.

Rapport de reprise et preuves :
rapport auteur de la reprise du lot du 22 octobre 2026.
