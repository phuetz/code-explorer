# Gestes de Patrice — candidate 0.2.2

## État des contrôles locaux du 18 novembre

| Contrôle | Résultat ou preuve à obtenir |
|---|---|
| Linux x86_64, workspace Rust complet avec le sidecar Tauri | La suite inclut le test de réutilisation du cache après retrait du nom de la CLI en cours d’exécution. Conserver le journal complet du commit candidat. |
| Linux, découverte Python | 59 tests, dont 8 ignorés, aucun échec. |
| Archive locale Linux x86_64 | CLI 0.2.2, quatre documents légaux, empreinte dans `code-explorer-linux-x86_64.tar.gz.sha256` à côté de l’archive du lot. La CLI extraite passe les onze opérations de la recette CLI/MCP. |
| Gitleaks, historique depuis la racine avec les fusions | Aucune fuite détectée après qualification d’une empreinte de fixture historique. Vérifier le nombre de commits avec `git rev-list --count HEAD`. Avant publication, Patrice doit ratifier pour la 0.2.2 la seule ligne de `.gitleaksignore` (commit racine, règle `generic-api-key`, ligne 147 du test). |
| Clippy strict sur le workspace | Les 106 diagnostics relevés avec Rust 1.95 ont été corrigés. La commande de contrôle est `cargo clippy --workspace --locked -- -D warnings`. |
| Windows x86_64 | Obtenir une sonde DPAPI et un workspace entièrement verts dans le contexte final. Construire et recetter le ZIP et ses exports sur la même tête. |
| macOS Apple Silicon et CI de release | Obtenir le binaire lié sur macOS, les trois jobs et les attestations du commit retenu. |

Le pilote remet les journaux avec le lot. Rejouer ces contrôles si le commit de publication change. Les limites destinées aux utilisateurs figurent dans les [notes de version](NOTES-RELEASE-0.2.2.md).

### Diagnostiquer les deux échecs DPAPI sous Windows

Le 17 novembre, les deux tests de `crates/code-explorer-core/src/secret_store.rs` ont reçu le code Windows 5 à l’encodage (lignes 358 et 380). La ligne 38 appelle `protect`. Les lignes 234–242 appellent `CryptProtectData` sur les octets en mémoire avec `CRYPTPROTECT_UI_FORBIDDEN`, dans la portée de l’utilisateur courant. Les lignes 282–285 relèvent l’erreur système. Le refus précède l’ajout du préfixe (lignes 39–42), la lecture et le déchiffrement. Ces tests ne lisent aucun fichier et ne désérialisent aucun JSON. [Contrat de CryptProtectData](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)

L’accès du processus aux clés du profil utilisateur est l’hypothèse à vérifier. Le code 5 seul ne départage pas profil non chargé, contexte de connexion et droits. Dans la session du lanceur puis dans une session interactive du même compte sur la même machine, utiliser la CLI de la tête à valider. Comparer le type de session et l’état chargé du profil. Conserver seulement les états, les codes et les résultats sur la sonde synthétique.

```powershell
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
(Get-CimInstance Win32_UserProfile -Filter "SID='$sid'").Loaded
Add-Type -AssemblyName System.Security
$bytes = [byte[]](67, 69, 34)
$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser
$sealed = [System.Security.Cryptography.ProtectedData]::Protect($bytes, $null, $scope)
[Convert]::ToBase64String([System.Security.Cryptography.ProtectedData]::Unprotect($sealed, $null, $scope)) -eq [Convert]::ToBase64String($bytes)
.\target\debug\code-explorer.exe doctor --secrets --json
cargo test --locked -p code-explorer-core secret_store -- --nocapture
```

Si la sonde Windows et Code Explorer échouent uniquement dans le lanceur, examiner le chargement et les droits du profil de ce processus. Si la sonde Windows réussit mais que la CLI de la même session échoue, contrôler les arguments FFI et le code Win32 au retour de l’appel. Consigner le résultat des deux tests, puis rejouer le workspace Windows entier avec son vrai sidecar.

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
