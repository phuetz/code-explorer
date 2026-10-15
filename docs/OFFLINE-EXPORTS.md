# Exports sans réseau

`generate docx` rend les diagrammes Mermaid en PNG dans un seul lancement de navigateur. `generate pdf` utilise le même moteur local et le même bundle embarqué. Aucun téléchargement de script ni appel à Kroki n’est effectué par défaut. `--kroki-url <URL>/mermaid/png` (ou `CODE_EXPLORER_KROKI_URL`) autorise explicitement l’envoi des diagrammes au service choisi ; si celui-ci échoue, le rendu local est tenté. Une erreur de rendu est propagée.

Le binaire embarque Mermaid avec son attribution amont inchangée depuis la dépendance npm verrouillée de l’UI Desktop. Le build Rust requiert les dépendances installées de cette UI, ou `CODE_EXPLORER_MERMAID_PACKAGE` vers le paquet installé. Aucun fichier de licence du produit n’est modifié. À l’export, Node, Playwright et un navigateur compatible doivent déjà être installés.

Le navigateur travaille sur `about:blank`, en mode hors ligne, avec service workers, accès aux fichiers et sorties réseau bloqués. Un proxy local de refus bloque également ses connexions de fond ; il est arrêté à la sortie. Cette isolation applicative ne constitue pas un espace de noms réseau du système. Les répertoires temporaires sont privés (0700 sous Unix), les fichiers créés exclusivement en 0600, puis supprimés même en cas d’erreur.

La sandbox reste active par défaut. `CODE_EXPLORER_CHROMIUM_CHANNEL=chrome` choisit Chrome installé ; `CODE_EXPLORER_CHROMIUM_EXECUTABLE` choisit un exécutable explicite. Aucun repli automatique vers un navigateur sans sandbox. Les anciens opt-in `CODE_EXPLORER_PDF_NO_SANDBOX=1` et `CODE_EXPLORER_CHROMIUM_NO_SANDBOX=1` subsistent ; les validations de cette mission ne les utilisent pas.

`generate all` exécute le PDF après les autres exports et propage ses erreurs. Les documents déjà écrits restent disponibles. `SOURCE_DATE_EPOCH` fixe les dates pour des exports reproductibles ; sans cette variable, les métadonnées datées utilisent l’heure réelle.
