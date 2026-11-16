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

`--workspace` seul sélectionne aussi l'application Tauri, même en présence de
`default-members`. Cette application demande les SDK graphiques de la plateforme
et un vrai sidecar CLI dans `crates/code-explorer-desktop/binaries/`, ignoré par
Git. La préparation normale du paquet lance
`crates/code-explorer-desktop/scripts/prepare-sidecar.mjs` via le
`beforeBuildCommand` Tauri ; pour préparer le sidecar séparément :

```sh
node crates/code-explorer-desktop/scripts/prepare-sidecar.mjs
```

L'exclusion est limitée à la sélection des membres par défaut : le build et le
paquet desktop gardent leur sidecar réel. Aucun binaire factice n'est créé et la
CI conserve ses commandes existantes.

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
