# Plan de publication — candidate 0.3.0

**Plan préparé, aucune commande de publication exécutée.** La candidate reste
PARTIEL tant que les réserves du rapport de qualification ne sont pas levées.
Le responsable choisit le numéro définitif après contrôle des tags distants.

## Contenu et conditions d’arrêt

Le [changelog](CHANGELOG.md) décrit les changements. Le rapport du chantier donne
la tête exacte testée, les commandes, les empreintes et les réserves. Ne pas déduire
la qualification Windows/macOS ou desktop d’un succès Linux du moteur.

À lever avant publication : recette native Windows (persistance, DPAPI, fraîcheur,
Git, rendu DOCX), macOS, artefacts distribués et signatures. Rejouer le parcours
sur chacun des binaires qui seront distribués. Conserver les tests ignorés comme
non qualifiés. La disponibilité distante de 0.3.0 n’a pas été vérifiée par ce lot.

**Ne jamais pousser la branche de travail ni ses ancêtres privés.** Les anciens
lots signalent des messages de fusion privés dans l’historique local. L’intégration
publique doit ajouter un seul commit relu au dessus de l’historique public contrôlé.
Un export propre de la tête ne nettoie pas un historique Git.

## Gestes de Patrice, dans l’ordre

Toutes ces commandes sont une recette à exécuter après validation, dans le dépôt
fourni, avec l’arbre propre. Elles ne créent ni clone ni worktree supplémentaire.
Les variables sont explicites pour éviter de taguer une tête différente par erreur.

1. Identifier la candidate et actualiser **en lecture** les références distantes :

   ```bash
   candidate=$(git rev-parse astra/publier-code-explorer-2026-11-02)
   git show --no-patch --format='%H %s' "$candidate"
   # Comparer ce SHA au rapport livré avant de continuer.
   git status --short
   git fetch origin main --tags
   test -z "$(git tag --list v0.3.0)" || exit 1
   git merge-base --is-ancestor origin/main "$candidate" || exit 1
   ```

   Le dernier contrôle doit passer. Si la branche publique a divergé, arrêter et
   préparer une nouvelle candidate testée. Examiner l’historique public de départ
   avec des scanners qui masquent les valeurs sensibles ; aucun résultat non nul
   ne doit être ignoré.

2. Préparer la fusion condensée sur une branche publique locale nouvelle :

   ```bash
   git switch --detach origin/main
   git switch -c publication/code-explorer-0.3.0
   git merge --squash --no-commit "$candidate"
   # Le squash doit produire exactement l’arbre relu, sans ses parents privés.
   test "$(git write-tree)" = "$(git rev-parse "$candidate^{tree}")" || exit 1
   git diff --cached --check
   git commit -m "Prepare Code Explorer 0.3.0"
   publication=$(git rev-parse HEAD)
   test "$(git rev-list --count origin/main..HEAD)" = 1 || exit 1
   ```

   Aucun `git add -A`, aucun hook désactivé. En cas de conflit, arrêter : les
   résolutions changeraient l’arbre qualifié. Le SHA public diffère de celui de
   travail, mais l’arbre doit être identique.

3. Vérifier l’arbre public et construire les artefacts à froid :

   ```bash
   mkdir -p "_qa/publication-$publication/tree"
   git archive "$publication" | tar -x -C "_qa/publication-$publication/tree"
   python3 scripts/check-publication.py --self-test
   python3 scripts/audit-publication.py --tree "_qa/publication-$publication/tree" \
     --report "_qa/publication-$publication/ocr.json"
   gitleaks dir "_qa/publication-$publication/tree" --redact=100 --no-banner
   gitleaks git --log-opts="origin/main..$publication" --redact=100 --no-banner
   ```

   Suivre [BUILDING-COLD](docs/BUILDING-COLD.md), puis vérifier les exécutables
   et leurs sommes sur les plateformes cibles. Toute alerte ou test manquant
   interrompt la publication. Les noms de titulaire dans LICENSE et les
   attributions de droits ne doivent pas être retirés par un filtre aveugle.

4. Créer le tag signé **localement**, après choix de la clé par Patrice :

   ```bash
   git tag -s v0.3.0 "$publication" -m "Code Explorer 0.3.0"
   git verify-tag v0.3.0
   ```

5. Pousser uniquement le commit public et le tag vérifiés :

   ```bash
   git push origin HEAD:main
   git push origin refs/tags/v0.3.0
   ```

   Si la protection de branche refuse le push, suivre sa procédure normale ; ne
   jamais forcer ni désactiver les protections. Le tag déclenche la CI de release.
   Celle-ci fabrique les archives et attestations dans une **release brouillon**.

6. Contrôler le brouillon, télécharger ses artefacts et les vérifier :

   ```bash
   gh run list --workflow release.yml --limit 5
   # Choisir le run associé exactement au tag et au SHA public ci-dessus.
   gh release view v0.3.0 --json isDraft,tagName,assets
   mkdir -p "_qa/release-$publication"
   gh release download v0.3.0 --dir "_qa/release-$publication"
   gh attestation verify "_qa/release-$publication/code-explorer-linux-x86_64.tar.gz" --repo phuetz/code-explorer
   (cd "_qa/release-$publication" && sha256sum -c code-explorer-linux-x86_64.tar.gz.sha256)
   ```

   Répéter les contrôles pour les archives Windows et macOS. Si une signature
   détachée des archives est retenue, signer chaque archive avec la clé de Patrice :
   `gpg --armor --detach-sign <archive>` ; vérifier avec `gpg --verify <archive>.asc <archive>`
   puis joindre les signatures au brouillon avec `gh release upload v0.3.0 <archive>.asc`.
   Le choix de clé et la signature restent des gestes de Patrice.

7. Relire les notes de version, puis publier explicitement :

   ```bash
   gh release edit v0.3.0 --notes-file CHANGELOG.md
   gh release edit v0.3.0 --draft=false --latest
   ```

   Vérifier ensuite l’installation depuis la release publique. Le téléchargement,
   les attestations et la publication effective ne sont pas prouvés par cette préparation.
