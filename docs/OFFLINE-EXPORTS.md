# Exports sans réseau

`generate docx` n'envoie plus les sources Mermaid à Kroki par défaut. Le rendu PNG local DOCX reste à implémenter : sans service explicitement choisi, l'export conserve actuellement les diagrammes sous forme de code Mermaid. `--kroki-url <URL>/mermaid/png` (ou `CODE_EXPLORER_KROKI_URL`) autorise cet envoi vers le service choisi.

`generate pdf` charge Mermaid depuis un fichier local, puis l'intègre au HTML temporaire. Il ne télécharge aucun script. Définir `CODE_EXPLORER_MERMAID_JS` vers `mermaid.min.js`, ou placer ce fichier à côté du binaire. Les dépendances Mermaid existantes des deux UI et les répertoires de `NODE_PATH` sont également reconnus en développement. L'asset n'est pas encore embarqué dans le binaire de distribution. Node, Playwright et Chromium doivent déjà être installés.

Les requêtes réseau et la lecture de fichiers locaux depuis le document sont bloquées. Les répertoires temporaires sont privés (0700 sous Unix), les fichiers HTML/JS sont créés exclusivement en 0600 et supprimés à la sortie, y compris en cas d'erreur de Node/Playwright. Chromium conserve sa sandbox par défaut. L'opt-in historique `CODE_EXPLORER_PDF_NO_SANDBOX=1` et l'alias `CODE_EXPLORER_CHROMIUM_NO_SANDBOX=1` existent ; les validations de cette mission ne les utilisent pas.

Un hôte qui interdit les espaces de noms utilisateur peut empêcher le démarrage de Chromium avec sa sandbox. Les tests avec pilote factice vérifient les droits, les options de lancement et le nettoyage ; ils ne prouvent pas le rendu visuel ni une durée d'export.

`generate all` exécute désormais le PDF après les autres exports. Une erreur du moteur PDF est propagée ; les documents déjà écrits restent disponibles.

Reprise du 15/10 : le binaire embarque désormais Mermaid et l'attribution amont inchangée depuis la dépendance npm déjà déclarée/verrouillée de l'UI Desktop. Le build Rust requiert `npm ci` dans cette UI (ou `CODE_EXPLORER_MERMAID_PACKAGE` vers le paquet installé) ; aucun téléchargement n'a lieu à l'export. Aucun fichier de licence du produit n'est modifié.

DOCX rend les diagrammes en un seul lancement de navigateur. PDF charge le même asset embarqué. Le navigateur travaille sur `about:blank`, en mode hors ligne, avec service workers et sorties réseau bloqués. La sandbox reste active. `CODE_EXPLORER_CHROMIUM_CHANNEL=chrome` permet d'utiliser Chrome installé avec sa sandbox, et `CODE_EXPLORER_CHROMIUM_EXECUTABLE` un chemin de navigateur explicite. Aucun repli automatique vers un navigateur sans sandbox.
