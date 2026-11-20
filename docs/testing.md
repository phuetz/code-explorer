# Tester depuis des sources neuves

Depuis la racine, sans copier de binaire ni préparer le desktop :

```sh
cargo test --locked --no-fail-fast
```

Les membres Cargo par défaut comprennent toutes les crates sauf
`code-explorer-desktop`. La commande équivalente, déjà utilisée en CI, est :

```sh
cargo test --workspace --exclude code-explorer-desktop --locked --no-fail-fast
```

`--workspace` seul sélectionne aussi la bibliothèque de `code-explorer-desktop` :
hors fonctionnalité `desktop-app`, `crates/code-explorer-desktop/build.rs`
désactive uniquement `bundle.externalBin` pour les tests de bibliothèque sans
créer de faux sidecar, si bien que `cargo test --workspace --locked --no-fail-fast`
passe dans un worktree neuf (avec les SDK graphiques requis par Tauri). En
revanche, la compilation de l'application réelle (`--features desktop-app`,
activée automatiquement par `tauri.conf.json`) exige un vrai sidecar CLI dans
`crates/code-explorer-desktop/binaries/`, ignoré par Git. Si ce sidecar manque,
`build.rs` émet un avertissement `Sidecar CLI absent`, avec le chemin
correspondant à la cible Cargo et les deux commandes de récupération ci-dessous,
puis laisse Tauri appliquer son contrôle normal des ressources : aucun stub ni
copie automatique n'est introduit dans les builds ou paquets publiés.

Pour les tests des sources, utiliser la commande d'exclusion ci-dessus. Pour le
desktop, la préparation normale du paquet lance
`crates/code-explorer-desktop/scripts/prepare-sidecar.mjs` via le
`beforeBuildCommand` Tauri ; pour préparer le sidecar séparément :

```sh
node crates/code-explorer-desktop/scripts/prepare-sidecar.mjs
```

L'exclusion est limitée à la sélection des membres par défaut : le build et le
paquet desktop gardent leur sidecar réel. Aucun binaire factice n'est créé et la
CI conserve ses commandes existantes.

Le diagnostic se vérifie sans compiler les dépendances GUI ou ONNX du desktop,
avec Python 3.11 ou plus et la chaîne Rust du projet :

```sh
cargo fetch --locked
python3 -m unittest discover -s scripts -p test_desktop_sidecar.py -v
```

Cette sonde temporaire sous `_qa/` compile le vrai `build.rs` avec la version
de `tauri-build` du verrou Cargo et la configuration Tauri du produit. Elle
exige l'erreur de ressource absente, les deux commandes de récupération et
l'absence de binaire factice. Elle rejoue le script hôte avec les métadonnées
de cible Linux et Windows et contrôle qu'une surcharge Tauri explicite reste
acceptée. Elle ne remplace pas un build desktop complet ni une suite Linux.

## Configuration et réseau

`cli_config_test_without_config` utilise un HOME temporaire, les variantes
Windows du HOME et des chemins XDG isolés. Le résultat attendu est explicitement
une configuration absente, pas une erreur de parsing ou de connexion.

`argon_docx_never_contacts_kroki_by_default` conserve un proxy local témoin :
zéro requête par défaut, au moins une vers l'endpoint local explicitement choisi.
Un runtime d'export volontairement absent arrête ensuite le rendu local avant
le chargement de Playwright et le lancement de Chromium. Les deux exports doivent
échouer avec ce diagnostic précis (ou celui de Node.js absent). Ce test vérifie
la décision réseau sans dépendre des namespaces Linux ni du bac à sable Chromium.

Le serveur HTTP témoin de l'enrichissement wiki reste disponible pendant l'appel
du CLI, puis est arrêté et joint même si aucune requête n'arrive. Ses connexions
acceptées passent explicitement en mode bloquant, avec un délai de lecture de
cinq secondes : sous Windows, elles héritent du mode non bloquant de l'écouteur.

## Rendu réel optionnel

Les trois tests `reprise_docx_contains_rendered_mermaid_images`,
`reprise_pdf_renders_embedded_mermaid` et
`reprise_pdf_bounds_tall_diagrams_to_one_printable_page` sont marqués `#[ignore]`
avec leur raison dans la sortie Cargo. Ils ne sont plus comptés comme réussis
après un retour silencieux quand `CODE_EXPLORER_TEST_RENDER` est absent.

Avec Node.js, Playwright, Chromium et un bac à sable fonctionnel, lancer :

```sh
cargo test -p code-explorer-cli --test cli_integration reprise_docx_contains_rendered_mermaid_images -- --ignored --exact
cargo test -p code-explorer-cli --test cli_integration reprise_pdf_ -- --ignored
```

Le test PDF des diagrammes hauts demande aussi `pdfinfo`. Si la politique du
noyau empêche Chromium de démarrer, ces tests restent ignorés dans la suite
ordinaire ; une exécution explicite échoue et expose le diagnostic. Aucune
désactivation du bac à sable n'est introduite pour les faire passer.
