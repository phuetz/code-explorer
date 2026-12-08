# Banc des langages anciens (22 octobre 2026)

Référence : `4cd2b3f9b3ae951c32f502f760913c8eed536693`. Les 30 questions et les ensembles attendus sont figés dans `questions.json` **avant toute indexation de ces corpus**. Les annotations viennent des sources publiques, pas du graphe ni d'un LLM. Les citations indiquent les lignes physiques des commits de `corpora.json`. Les archives sont téléchargées dans `_qa/legacy` ; aucun clone, worktree ou code tiers dans le dossier de rapport.

Le banc mesure les fonctionnalités déterministes du CLI. 29 questions sont traduites en Cypher, une question COBOL mesure la recherche documentaire par `query`. Ce n'est pas une évaluation de la compréhension du français par un modèle. Les ensembles retournés sont comparés à des faits atomiques : fichiers, noms de paragraphes ou de routines. Déduplication par ensemble, rappel = TP/(TP+FN), précision = TP/(TP+FP), précision indéfinie (null) lorsque l'outil ne retourne rien. Un code d'erreur n'est jamais une réponse exacte. Les scores agrégés sont micro-moyennés. Le détail permet aussi de séparer recherche documentaire et graphe.

Trois indexations complètes par projet, index supprimé entre répétitions, caches du système d'exploitation non purgés. Même machine, même profil Rust `dev` sans debug, même HOME isolé, pas de Git, d'embeddings ni de LLM. Durée du pipeline dans `metrics.json`, temps mur incluant LM Resizer séparé. Taille logique de tous les fichiers `.codeexplorer` et du seul `graph.bin` ; pas la taille de l'archive ou le disque alloué. Le temps d'une question inclut chargement du graphe et démarrage CLI.

Le corpus PhotoDemon est en VB6, pas en VB.NET. QUADPACK est du Fortran moderne à préprocesseur : les appels sont évalués dans le source générique avant expansion dans les trois précisions. CardDemo comprend batch, CICS, copybooks et SQL DB2. Il ne représente pas tous les dialectes COBOL d'un client.

```bash
export HOME=/data/user/DEV/_qa/ce-cobol/home
python3 docs/bench/legacy-2026-10-22/run.py \
  --binary /chemin/code-explorer --root _qa/legacy \
  --output /chemin/preuves --phase before
```

Le runner conserve sorties CLI, commandes, temps, tailles, résultats et hash SHA-256 des questions et du binaire. Les corpus de QA sont supprimés en fin de mission ; leurs URL, commits et sommes d'archive permettent de les récupérer à l'identique.

## Rectification des annotations après le premier rejeu

Le premier fichier figé au commit `ba59c19` omettait deux faits : C05 doit
inclure l'appel littéral situé dans `app/cpy/CSUTLDPY.cpy`, et C07 doit inclure
`app/cbl/CBSTM03A.CBL:57` (extension en majuscules). Vérification par lecture des
sources, sans modifier le sens des questions. Les premiers résultats sont
conservés sous `initial-before*` et `initial-after*` dans les preuves.
Les résultats finaux avant/après sont tous deux rejoués avec les annotations
corrigées et le même nouveau SHA-256 ; ne pas comparer un score initial à un
score final. La correction des annotations est distincte des corrections du
parseur et reste visible dans l'historique Git.

Précisions de citations VB6 : V06/V07 `Modules/Files.bas:311`, cible V07
`Classes/pdFSO.cls:345` ; V08 `Modules/Files.bas:260`, cible `Modules/OS.bas:1300` ;
V09 `Forms/MainWindow.frm:2122`, cible `Modules/Main.bas:131` ; V10
`Modules/Files.bas:334`, cible `Classes/pdFSO.cls:543`. Les résultats attendus VB6
restent inchangés.
