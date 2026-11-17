# Gestes de Patrice — candidate 0.2.2

Aucune commande de publication ci-dessous n’a été exécutée par l’auteur. Ne publier qu’après levée des réserves suivantes : suites Rust complètes Windows et Linux, DPAPI dans le contexte Windows final, contrôle gitleaks sur la tête finale et recette des trois plateformes. Le rapport de validation est remis séparément par le pilote avec le lot ; il ne fait pas partie du dépôt. Les limites publiables sont dans [les notes de version](NOTES-RELEASE-0.2.2.md) ; les actualiser avec les résultats réellement obtenus.

## 1. Vérifier puis pousser les correctifs

Relire les commits depuis `1c248d7`, notamment les trois commits déjà présents dans la base de reprise et les notes ajoutées. Intégrer la branche de reprise dans la branche de publication selon la procédure habituelle, puis pousser uniquement cette branche après validation. Vérifier que les workflows et les notes se trouvent au commit choisi. Ne pas pousser les fichiers de travail `.flotte/`.

## 2. Choisir le numéro

**Recommandation : 0.2.3.** Le tag public `v0.2.2` existe déjà et peut avoir été consommé même si aucune release publiée ne s’en sert. Un nouveau numéro préserve la correspondance entre nom de version et code téléchargé.

- Pour 0.2.3 : harmoniser les manifestes, verrous, configuration Tauri et changelog avec les scripts du dépôt ; vérifier `python scripts/check-versions.py`. Renommer et actualiser les notes, leur lien dans ce document et leur `body_path` dans `.github/workflows/release.yml`. Mettre aussi à jour le nom attendu dans `scripts/test_release_license_review.py`, test `test_release_draft_uses_nonempty_versioned_notes`, puis exécuter `python -m unittest discover -s scripts -p 'test_*.py'`. Créer le tag `v0.2.3` au commit validé puis pousser ce tag. Conserver le brouillon 0.2.2 non publié ou le retirer explicitement après décision.
- Pour conserver 0.2.2 : confirmer que personne ne dépend de l’ancien tag, relever son SHA distant, puis déplacer explicitement ce seul tag vers le commit validé. Une mise à jour forcée doit être protégée par un bail sur le SHA attendu. Informer les consommateurs du déplacement et remplacer les anciens assets du brouillon. Ne pas publier le Linux de l’ancien commit avec les nouveaux Windows/macOS.

Le déplacement est une décision de Patrice : cette reprise ne modifie aucun tag.

## 3. Construire depuis le bon commit

Un nouveau push de tag déclenche `Release`. Si le tag a déjà été poussé au bon commit, lancer explicitement le workflow sur ce tag :

```powershell
gh workflow run release.yml --ref v0.2.3 --repo phuetz/code-explorer
```

Adapter à `v0.2.2` uniquement si cette option est retenue. **Ne pas simplement relancer l’ancien run rouge** : il garde l’ancien commit. Vérifier le `headSha` du nouveau run et les trois jobs. Le workflow crée un brouillon, avec le contenu du fichier de notes.

## 4. Recetter les archives puis publier

Attendre trois jobs verts et contrôler, pour un même commit :

- `code-explorer-linux-x86_64.tar.gz` ;
- `code-explorer-macos-aarch64.tar.gz` ;
- `code-explorer-windows-x86_64.zip` ;
- les trois fichiers `.sha256`, les notices et les attestations correspondantes.

Télécharger et extraire chaque archive sur son OS, vérifier sa somme et `gh attestation verify <archive> --repo phuetz/code-explorer`. Lancer `code-explorer --version` puis une indexation et une requête sur un petit dépôt sans données privées. Sur macOS, vérifier le binaire réellement lié, le passage de la garde de chemins et le lancement sur Apple Silicon. Sous Windows, vérifier DPAPI dans un profil utilisable et les exports annoncés.

Relire les notes du brouillon : aucun résultat local ne vaut validation des trois archives. Après seulement, publier le brouillon depuis GitHub ou avec `gh release edit <tag> --draft=false --repo phuetz/code-explorer`, puis vérifier la page publique, les notes et les liens des trois téléchargements.
