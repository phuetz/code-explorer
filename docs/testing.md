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
