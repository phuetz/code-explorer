# Génération de documentation sans réseau

`generate docs`, `docx`, `pdf`, `html` et `all` utilisent par défaut le graphe local. `all` inclut le PDF. Les diagrammes sont rendus localement : aucune requête Kroki, aucun script ou style CDN. Mermaid, depuis la dépendance npm verrouillée de l’UI Desktop, est incorporé au binaire avec son attribution amont inchangée ; le site HTML reçoit cet asset attribué. Aucun fichier de licence du produit n’est modifié. Les exports Word du CLI et du bureau utilisent le même moteur.

Installez Node.js, Playwright et son Chromium avant la génération. Aucune installation ni aucun téléchargement n'est lancé pendant la génération. `NODE_PATH` peut désigner les modules d'une installation locale ; `PLAYWRIGHT_BROWSERS_PATH` peut désigner les navigateurs déjà installés. Si le moteur manque, l'export renvoie une erreur exploitable. Le HTML est autonome après génération et ne requiert pas Node.js pour sa consultation.

```sh
code-explorer analyze /chemin/projet
code-explorer generate all --path /chemin/projet --output-dir /chemin/livrable
```

Pour comparer les octets de deux exports, fixez `SOURCE_DATE_EPOCH` au même instant, exprimé en secondes depuis l'époque Unix. Les fenêtres des métriques Git sont ancrées à SOURCE_DATE_EPOCH, ou au dernier commit si la variable est absente. Sans cette variable, les couvertures et les métadonnées DOCX/PDF omettent la date ; le site HTML, les index JSON, l’audit des prompts et le journal Obsidian utilisent la date réelle de génération. Aucune date de génération n’est remplacée par 1970. Le déterminisme s'entend pour le même index, les mêmes sources, la même configuration de marque et les mêmes versions de Node, Chromium et des polices.

Sous Linux, le contrôle sans réseau peut utiliser `unshare -rn code-explorer generate ...`. Le moteur de rendu bloque également les requêtes HTTP/HTTPS des pages. Les temporaires de rendu sont créés dans un dossier privé unique, supprimé en sortie normale et en cas d'erreur ; un arrêt brutal peut laisser ce dossier privé à purger.

# Enrichissement IA explicite

Dans les commandes `generate`, sans `--enrich`, aucun fournisseur LLM n’est appelé. Cette porte ne concerne pas les autres commandes IA (`ask`, `query`, `analyze --llm-enrich`, `workdoc`, `trace-doc`). Les exports du graphe du bureau ont leur propre chemin ; ils ne sont pas inclus dans cette garantie hors réseau des documentations. Ollama n'est considéré local que lorsque son adresse est sur la boucle locale. Tout autre fournisseur nécessite le choix supplémentaire `--allow-external-ai` :

```sh
code-explorer generate html --path /chemin/projet --enrich \
  --allow-external-ai --enrich-token-budget 1000000
```

Avant le premier envoi, un avis sur stderr indique les données transmises (pages Markdown, chemins, extraits de source, preuves RAG), le fournisseur, sa destination et le modèle. Cela vaut aussi en mode JSON. La configuration LLM détermine le fournisseur ; les clauses de conservation relèvent de ce fournisseur. Vérifiez les données du projet avant d'autoriser l'enrichissement : ce choix n'est pas un filtrage exhaustif des secrets métier.

Le plafond par défaut est de 100 000 jetons réservés. Le plancher monolithique du fournisseur reste de 65 536 : cinq pages ordinaires nécessitent au minimum 327 680 jetons de sortie, auxquels s’ajoutent les entrées, reprises et revues. Le contrôle préalable refuse un budget inférieur à ce minimum avant le premier appel et affiche la borne et l’option à augmenter. Cette borne n’est pas un devis complet : le compteur partagé contrôle aussi les appels ultérieurs, les grandes pages par sections et les modèles secondaires. L’exemple de 1 000 000 doit être adapté au dossier. Chaque tentative réserve les octets UTF-8 du corps JSON en borne conservatrice d'entrée, plus le maximum de sortie demandé. Les reprises, modèles secondaires et revues partagent ce plafond. Il n'y a aucun remboursement de réservation en cas d'échec : cette borne peut arrêter plus tôt que la consommation réelle. Aucun appel qui dépasserait la borne n'est envoyé. `_meta/enrichment.json` indique le statut, les pages modifiées, les pages inchangées, le nombre d'appels et la réservation. Un refus fournisseur arrête le traitement ; une page sans apport effectif n’est pas comptée comme enrichie. L’arrêt du run n’annule pas les appels précédents : un fournisseur facturé à l’usage peut déjà les avoir facturés. Les pages déjà modifiées sont conservées ; les réservations déjà engagées ne sont pas remboursées. Les nouveaux échecs n’alimentent pas automatiquement la file de reprise : il faut relancer explicitement après correction. Une réponse structurée invalide peut déclencher un appel supplémentaire en repli libre ; si ce repli est trop court ou perd les tableaux, la page originale est gardée, la raison est journalisée et le run peut terminer avec `no_changes`, code 0. Ce statut indique l’absence d’apport, pas la validité de la réponse du modèle. Un run mixte est `applied` dès qu’au moins une page est modifiée ; l’enveloppe JSON lit le manifeste du run. Le chemin ChatGPT/Codex actuel ne transmet pas de plafond de sortie : l’enrichissement borné refuse son envoi avec une erreur explicite. Choisissez un fournisseur compatible avec `max_tokens`. Cette limite ne modifie pas les paramètres Anthropic.

`--json` change seulement la présentation du résultat et conserve les fichiers générés et le code de sortie. `validate-docs` renvoie 2 en présence de défauts rouges, avec ou sans JSON. Un lint réussi ne certifie pas la vérité métier du document : les assertions techniques automatiques viennent des déclarations citées dans les fichiers du dépôt ; l'enrichissement IA et le contenu métier demandent une relecture.

La régénération fusionne les fichiers gérés dans le dossier de sortie. Les fichiers utilisateur et les exports précédents sont conservés, y compris si le moteur PDF échoue.

# Tests reproductibles

```sh
cargo test --release -p code-explorer-cli -p code-explorer-output -p code-explorer-desktop -p code-explorer-ingest -p code-explorer-git
python3 crates/code-explorer-cli/tests/doc_delivery.py target/release/code-explorer
```

Les tests Python utilisent des fournisseurs HTTP simulés sur la boucle locale et des fixtures temporaires. Aucun modèle payant n'est appelé. Le harnais requiert Node.js, Playwright et Chromium installés : définissez `NODE_PATH` vers les modules locaux et `PLAYWRIGHT_BROWSERS_PATH` vers les navigateurs installés si nécessaire. `TMPDIR` est recommandé sur le disque de QA ; à défaut le harnais crée ses fixtures dans `_qa/doc-delivery`. Les exports utilisent `unshare -rn` si disponible. Sinon, ils exercent le contexte hors ligne et le proxy local de refus du moteur ; cela ne constitue pas un isolement de l’hôte par espace de noms réseau. Les tests conservent la sandbox Chromium. `CODE_EXPLORER_CHROMIUM_CHANNEL=chrome` permet de choisir Chrome système avec sa sandbox, sans repli vers `--no-sandbox`. Tous les fichiers sont comparés avec et sans JSON.

Les pages sans IA conservent leur contenu déterministe et omettent les ancres GNX réservées à l’enrichissement. Le contrôle de livraison continue à refuser une ancre résiduelle dans un document incomplet. Les commentaires de dette du code restent cités dans la page Santé, sous des titres français qui les distinguent des tâches de rédaction du document.

Dans les notes Obsidian de dette source, le validateur reconnaît uniquement l’identité cohérente du marqueur (type, fichier, ligne positive, nom, identifiant et titre correspondant). Ce nom peut légitimement contenir le marqueur du code. Les tâches de rédaction et les ancres restantes dans le corps de la note continuent à bloquer la remise.
