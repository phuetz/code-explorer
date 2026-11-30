# Code Explorer 0.2.3

Cette version élargit l’analyse des dépôts et rend ses limites plus visibles.

## Ce qui change

- Résolution Java des appels selon la recherche du compilateur : classe courante, classes englobantes et supertypes indexés, classes du même paquet, imports explicites et statiques, receveurs de type déclaré, règles d’héritage de javac (méthodes privées, statiques d’interface et de visibilité de paquet hors de leur paquet non héritées ; paramètres comparés après effacement, chacun lu dans son fichier, `T...` comptant comme `T[]` ; méthode concrète de la superclasse prioritaire sur une méthode `default` d’interface ; types membres privés, ou de visibilité de paquet hors de leur paquet, non hérités). Quand un supertype extérieur au dépôt pourrait porter la méthode ou changer le sens d’un type de paramètre, l’arête est une candidate à 0,5 ; les autres cas ambigus restent sans arête (liste dans le README, dont la redéfinition après substitution d’un argument de type de la superclasse, comme `total(String)` dans `class App extends Base<String>`) et `impact` indique que des relations peuvent manquer.
- Des appels que la 0.2.2 reliait restent sans arête : sur Spring Petclinic, Gson et Apache Commons Lang 3.14.0, 13, 894 et 298 arêtes de la 0.2.2 qui visaient la méthode appelée selon javac disparaissent, pour 97 → 163, 5 231 → 3 924 et 5 079 → 6 914 arêtes d’appel au total. Aucune arête de la résolution Java ne pointe vers un autre fichier que celui de la méthode appelée selon javac sur ces trois dépôts.
- Avertissements d’impact affichés dans la CLI et dans les réponses MCP ; diagnostics d’export et outils de vérification corrigés.
- Dépendances de lecture DOCX et de connexions TLS mises à jour ; notices tierces actualisées.
- Archives accompagnées d’un guide, contrôle des versions du greffon et chemins de construction mieux vérifiés.

## Distribution et vérifications

Le workflow prépare des archives Linux x86_64, macOS Apple Silicon et Windows x86_64. Vérifiez les fichiers et attestations effectivement disponibles avant téléchargement. Le binaire Linux examiné exige GLIBC 2.39 ; celui construit par la CI doit être vérifié séparément.

## Limites

La vérification native des archives Windows et macOS reste à faire pour cette version. Les candidats au code mort demandent une revue humaine. L’indexation d’un dépôt Java demande plus de temps processeur qu’en 0.2.2 (de +27 à +52 % selon la série sur Apache Commons Lang 3.14.0, avec quatre comme avec vingt-quatre threads, sur un poste partagé chargé), pour une mémoire de pointe en hausse de 2 à 4 % avec quatre threads et de 12 à 14 % avec vingt-quatre. Voir `docs/AUDIT-REPORT.md` et `docs/windows-export.md`.
