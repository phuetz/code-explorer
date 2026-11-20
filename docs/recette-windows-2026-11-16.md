# Recette Windows du 16 novembre 2026

Correctifs jusqu’à `af4e1b7bc6d9e5924ce888c45ffc89859899eb37` sur base `c2458ed61cbf04e358cd6f4941f29842e3801fe6`. Verdict : **PARTIEL** ; les refus DPAPI natifs en session 0 restent visibles.

| Défaut | Nature | Correctif et preuve | Commit |
|---|---|---|---|
| CE-WIN-01 — Audit : historique emprunté au dépôt parent | Produit | Commande Git bornée commune ; 36 méthodes audit passent. | `cd2c491` |
| CE-WIN-02 — Quatre paramètres inutilisés de mocks fetch | Tests / lint | Mocks typés avec typeof fetch ; 14 tests ciblés et lint passent. | `1cb5934` |
| CE-WIN-03 — Continuation Playwright prise pour un Hook React | Tests / lint | Nom providePage ; lint et 22 scénarios navigateur passent. | `ea2f7ff` |
| CE-WIN-04 — Assertion Django refusée par rustfmt | Format | Format de cette seule assertion ; fmt --check passe. | `1e5247d` |
| CE-WIN-05 — Chemins Windows non échappés dans le Rust du banc sécurité | Banc non portable | Séparateurs slash ; 2 méthodes workflow et 2 vault passent. | `28e3631` |
| CE-WIN-06 — Repli vers profil Windows Default et ZIP refusé | Produit Windows | Repli TEMP ; régression avant/après et garde de livraison passent. | `791a7cd` |
| CE-WIN-07 — Fixture externe non fournie pour les auteurs | Banc | Sources synthétiques par défaut ; 5 méthodes ExportRegressions passent. | `373c8bc` |
| CE-WIN-08 — unshare lancé sans vérifier sa présence | Banc non portable | Détection préalable ; 29 erreurs de sous-cas débloquées. | `4cb97ee` |
| CE-WIN-09 — chmod(0) supposé interdire la lecture sous Windows | Banc non portable | Verrou d’un octet du seul fichier fictif ; méthode et 3 formats passent. | `37549eb` |
| CE-WIN-10 — Normalisation CRLF comptée comme enrichissement | Produit Windows | Comparaison des lignes ; régression et 2 scénarios de statuts passent. | `2bf4c7c` |
| CE-WIN-11 — Shim Git Unix et comparaison brute de chemins Windows | Banc non portable | Lanceur local, arguments conservés, identité de dossier ; 2 × 5 appels -C vérifiés. | `248a427` |
| CE-WIN-12 — Constante 1970 de Mermaid prise pour une date produite | Banc | Asset tiers exclu du seul contrôle calendaire ; dates des 30 fichiers et métadonnées vérifiées. | `af4e1b7` |

## Vérification

| Périmètre | Avant : passés / échoués / ignorés | Après : passés / échoués / ignorés | Commande exacte |
|---|---:|---:|---|
| Rust hors desktop | 1575 / 3 / 7 | 1578 / 2 / 7, extrait du workspace final | Avant : `lm-resizer exec -- cargo test --locked --workspace --exclude code-explorer-desktop --no-fail-fast` |
| Rust workspace entier | desktop absent de la suite CI de référence | **1660 / 2 / 7**, dont 82 desktop passés | Après : `lm-resizer exec -- cargo test --locked --workspace --no-fail-fast` |
| Audit CLI | 35 / 1 / 0 | 36 / 0 / 0 | `lm-resizer exec -- cargo test --locked -p code-explorer-cli --test audit_report` |
| Python découverte | 25 / 1 erreur d’import / 4, puis 49 / 0 / 4 après PyYAML | 49 / 0 / 4 | `lm-resizer exec -- python -m unittest discover -s scripts -p 'test_*.py' -v` |
| Chat | 189 / 0 / 0 | 189 / 0 / 0 | `lm-resizer exec -- npm.cmd test --prefix chat-ui` |
| Navigateur | 18 / 0 / 4, HTML absent | 22 / 0 / 0 | Depuis `crates/code-explorer-desktop/ui` : `lm-resizer exec -- npm.cmd run test:e2e -- --workers=4`, CI=1 et CODE_EXPLORER_HTML_PATH pointant sur le HTML synthétique produit |
| ExportRegressions | 4 / 1 / 0 | 5 / 0 / 0 | `lm-resizer exec -- python scripts/test-export-regressions.py --cli '.flotte/qa/Installation été client/code-explorer.exe' -v` |
| Livraison documentaire | 12 méthodes réussies, 18 en échec ; 31 erreurs de sous-cas et 3 assertions | **30 / 0 / 0** | `lm-resizer exec -- python crates/code-explorer-cli/tests/doc_delivery.py '.flotte/qa/Installation été client/code-explorer.exe' -v` |
| Documents et réseau | non exécuté au point de départ | 8 / 0 / 4 | `lm-resizer exec -- python scripts/test-offline-documents.py --cli '.flotte/qa/Installation été client/code-explorer.exe' -v` |

Pour les bancs documentaires, `CODE_EXPLORER_EXPORT_RUNTIME` pointe sur `.flotte/qa/Installation été client/export-runtime`. Le banc `doc_delivery.py` demande aussi, comme indiqué dans son en-tête, `NODE_PATH` vers son sous-dossier `node_modules`, `PLAYWRIGHT_BROWSERS_PATH` vers le cache local et `TMPDIR=$env:TEMP`. Le premier essai de sa mesure SVG sans NODE_PATH a renvoyé un CalledProcessError Node ; après configuration de ce prérequis, cette méthode passe. Les exports du client ont aussi été vérifiés sans NODE_PATH.

Les nombres Rust avant/après ont des périmètres explicités : 82 méthodes desktop et 2 nouvelles régressions expliquent l’augmentation. Les 7 ignorés Rust existaient déjà : 2 mesures de temps, 4 appels API réels et 1 vrai modèle d’embeddings. Les 4 ignorés de découverte Python nécessitent Unix/pwd ; les 4 ignorés des documents nécessitent bwrap/strace. Aucun modèle téléchargé et aucune API distante de modèle appelée.

ZIP final : `94d628c557d6a9e6a43be35c048662dfdc52993271142e80098da52984345cb4` (23140950 octets). Exécutable installé : `d94ef4600de1936d16d29bef0c3581156f330198495073fe3f4fb17b4ea33915` (85868032 octets). Construction via `scripts/build-release.py`, préparation et paquet via les scripts officiels ; 4 fichiers légaux inchangés, aucune opération de publication ou signature.

Les tests du paquet utilisent uniquement des sources synthétiques et un profil confiné au dossier de recette. Installation avec espaces et accents, MCP stdio, documentation HTML, DOCX et PDF réels vérifiés. Chromium : sandbox actif ; 22 scénarios E2E et 30 méthodes documentaires passent. Les 2 erreurs restantes sont `secret_store::tests::storage_roundtrip_preserves_payload` et `secret_store::tests::windows_storage_is_not_plaintext`, DPAPI code 5 en session 0. Rejeu interactif requis pour les solder.

## Captures du HTML produit par le paquet final

Viewport 1440×1000 ; titre et contenu vérifiés ; thème changé ; 1 SVG visible ; aucune erreur console ou requête HTTP de page. Captures headless, aucun bureau utilisateur ouvert.

![Accueil de la documentation synthétique](recette-windows-2026-11-16/documentation-accueil.png)

![Architecture et thème clair](recette-windows-2026-11-16/documentation-architecture.png)

## Contrôle avant la candidate 0.2.2

Les deux captures ont été relues visuellement : elles ne montrent que les
sources synthétiques, sans chemin de machine ni donnée personnelle. Le texte
ne contient que des chemins relatifs de recette et le profil générique Windows
`profil Windows Default`, utilisé pour décrire le défaut corrigé. Ces trois fichiers
sont conservés. Cette relecture ne valide pas DPAPI en session interactive.
