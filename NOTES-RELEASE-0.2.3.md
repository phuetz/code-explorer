# Code Explorer 0.2.3

Cette version élargit l’analyse des dépôts et rend ses limites plus visibles.

## Ce qui change

- Les appels Java non qualifiés peuvent être reliés à la classe courante, à une classe englobante ou à un supertype indexé. Le résolveur reconnaît aussi les classes du même paquet, les imports explicites et statiques et certains receveurs de type déclaré. Il tient compte de la visibilité des méthodes et des types membres.
- Dans la comparaison des signatures effacées, `int... parts`, `int @Mark ... parts`, `int @Mark [] parts`, `int /* commentaire */ [] parts` et `int parts[]` désignent tous un paramètre de rang un. La méthode concrète héritée `Grand.cost` l’emporte sur la méthode d’interface par défaut `Discount.cost` de même signature. Les rangs différents restent distincts. Un supertype extérieur peut laisser une arête candidate à 0,5. Des surcharges compatibles réparties entre fichiers ou la substitution de `String` à `T` dans `extends Base<String>` peuvent conduire à une abstention. La liste des limites figure dans le README.
- Des appels que la 0.2.2 reliait restent sans arête : sur Spring Petclinic, Gson et Apache Commons Lang 3.14.0, 13, 894 et 298 arêtes de la 0.2.2 qui visaient la méthode appelée selon javac disparaissent, pour 97 → 163, 5 231 → 3 924 et 5 079 → 6 914 arêtes d’appel au total. Aucune arête de la résolution Java ne pointe vers un autre fichier que celui de la méthode appelée selon javac sur ces trois dépôts.
- Avertissements d’impact affichés dans la CLI et dans les réponses MCP ; diagnostics d’export et outils de vérification corrigés.
- Dépendances de lecture DOCX et de connexions TLS mises à jour ; notices tierces actualisées.
- Archives accompagnées d’un guide, contrôle des versions du greffon et chemins de construction mieux vérifiés.

## Distribution et vérifications

Le workflow prépare des archives Linux x86_64, macOS Apple Silicon et Windows x86_64. Vérifiez les fichiers et attestations effectivement disponibles avant téléchargement. Le binaire Linux examiné exige GLIBC 2.39 ; celui construit par la CI doit être vérifié séparément.

## Limites

La vérification native des archives Windows et macOS reste à faire pour cette version. Les candidats au code mort demandent une revue humaine. Sur le banc Linux du 1er décembre, cinq tours alternés avec la 0.2.2 donnent 0,23 → 0,25 s de CPU utilisateur médian pour une classe de 4 000 méthodes à quatre threads (+8,7 %). Sur Commons Lang 3.14.0, les médianes passent de 3,19 à 1,38 s à quatre threads et de 7,51 à 2,87 s à vingt-quatre threads. Le README donne également les pics de mémoire résidente. Voir `docs/AUDIT-REPORT.md` et `docs/windows-export.md`.
