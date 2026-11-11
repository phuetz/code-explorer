//! Markdown (French) of the audit report.
//!
//! The Markdown is then turned into one self-contained, printable HTML file by
//! the existing PDF/HTML generator (`generate::pdf`), so the audit uses the
//! same cover page, table of contents and print stylesheet as `generate pdf`.
//!
//! Identifiers and paths go in code spans; table cells are sanitised so a `|`
//! in a symbol name cannot break a row.

use std::fmt::Write as _;

use super::annotations::AnnotationFile;
use super::audit::{Audit, Finding};

fn code(s: &str) -> String {
    format!("`{}`", s.replace('`', "'"))
}

fn cell(s: &str) -> String {
    s.replace('|', "¦").replace(['\n', '\r'], " ")
}

fn severity_fr(s: &str) -> &str {
    match s {
        "low" => "faible",
        "medium" => "moyenne",
        "high" => "élevée",
        "critical" => "critique",
        other => other,
    }
}

fn status_fr(s: &str) -> &str {
    match s {
        "excluded_to_validate" => "exclu, à valider",
        "consultant_decision" => "décision du consultant",
        "included" => "inclus",
        other => other,
    }
}

fn scope_fr(s: &str) -> &str {
    match s {
        "calls" => "appels",
        "imports" => "imports",
        other => other,
    }
}

/// Decimal comma, as French readers expect.
fn fr(x: f64) -> String {
    let s = format!("{x}");
    s.replace('.', ",")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n <= 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

/// A consultant's note as a table cell: Markdown links and images are
/// flattened to plain text, so a note cannot put an external `href` or `src`
/// in a report promised to load nothing from the network.
fn note_cell(note: &str) -> String {
    cell(&note.replace('[', "(").replace(']', ")"))
}

fn status_cell(f: &Finding) -> String {
    let mut s = format!("**{}**", f.status_fr);
    if !f.note.is_empty() {
        let _ = write!(s, " — {}", note_cell(&f.note));
    }
    s
}

fn kind_fr(kind: &str) -> &str {
    match kind {
        "vendored" => "bibliothèque embarquée",
        "minified" => "minifié",
        "generated" => "généré",
        "declared" => "décision du consultant",
        other => other,
    }
}

/// A finding's reproduction command, as the row under its table.
fn repro_list(findings: &[&Finding]) -> String {
    let mut out = String::from("\n**Reproduire chaque constat** (depuis la racine du dépôt) :\n\n");
    for f in findings {
        let _ = writeln!(out, "- {} : {}", code(&f.id), code(&f.repro));
    }
    out.push('\n');
    out
}

/// Render the audit body (the cover page and table of contents come from the
/// HTML generator). `skeleton` is the annotations skeleton, shown in the annex
/// so the consultant can copy it when no file exists yet.
pub fn to_markdown(a: &Audit, skeleton: Option<&AnnotationFile>) -> String {
    let mut m = String::new();
    let meta = &a.meta;

    // ── 1. Périmètre ─────────────────────────────────────────────────────
    let _ = writeln!(m, "## 1. Périmètre\n");
    let _ = writeln!(m, "| Élément | Valeur |");
    let _ = writeln!(m, "|---|---|");
    let _ = writeln!(m, "| Dépôt | {} |", code(&meta.repo_name));
    let _ = writeln!(
        m,
        "| Commit audité | {} (du {}) |",
        code(&meta.commit),
        cell(&meta.commit_date)
    );
    let langs = if a.scope.languages.is_empty() {
        "aucun langage analysable".to_string()
    } else {
        a.scope
            .languages
            .iter()
            .map(|(l, n)| format!("{l} ({n})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(m, "| Langages (fichiers) | {} |", cell(&langs));
    let _ = writeln!(
        m,
        "| Fichiers analysés | {} dont {} de tests |",
        a.scope.files_analyzed, a.scope.test_files
    );
    let _ = writeln!(
        m,
        "| Symboles (classes, méthodes, fonctions) | {} |",
        a.scope.symbols
    );
    if a.scope.third_party_included {
        let _ = writeln!(
            m,
            "| Fichiers tiers | **{} INCLUS** dans l'analyse (option `--include-third-party`) |",
            plural(a.scope.third_party_total, "fichier tiers", "fichiers tiers")
        );
    } else {
        let by_kind = a
            .scope
            .third_party_by_kind
            .iter()
            .map(|(k, n)| {
                let label = match k.as_str() {
                    "vendored" => "bibliothèques embarquées",
                    "minified" => "minifiés ou bundles",
                    "generated" => "générés",
                    "declared" => "écartés par décision du consultant",
                    _ => "autres",
                };
                format!("{n} {label}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let detail = if by_kind.is_empty() {
            String::new()
        } else {
            format!(" ({by_kind})")
        };
        let _ = writeln!(
            m,
            "| Fichiers tiers | **{} {}**{} — liste en annexe B |",
            a.scope.third_party_total,
            if a.scope.third_party_total == 1 {
                "fichier tiers exclu"
            } else {
                "fichiers tiers exclus"
            },
            cell(&detail)
        );
        if a.scope.excluded_to_validate_total > 0 {
            let _ = writeln!(
                m,
                "| Exclus, à valider | **{}**, soit {} absents des métriques : aucune personne n'a confirmé ces exclusions |",
                plural(
                    a.scope.excluded_to_validate_total,
                    "fichier exclu automatiquement",
                    "fichiers exclus automatiquement"
                ),
                plural(a.scope.excluded_to_validate_symbols, "symbole", "symboles")
            );
        }
    }
    let hist = &meta.history;
    if hist.available {
        let _ = writeln!(
            m,
            "| Historique git | {} commits au total, {} dans la fenêtre de {} jours (dernier commit : {}) |",
            hist.commits_total, hist.commits_in_window, meta.since_days, cell(&hist.last_commit_date)
        );
    } else {
        let _ = writeln!(m, "| Historique git | **indisponible** : points chauds, couplage et propriété ne sont pas évalués |");
    }
    let _ = writeln!(m);
    if a.scope.excluded_to_validate_total > 0 {
        let _ = writeln!(m, ":::warning Exclus, à valider");
        let _ = writeln!(
            m,
            "Ces fichiers ont été écartés automatiquement ; ils ne comptent dans aucune métrique tant que l'exclusion n'est pas confirmée (ou corrigée par `--include-file`) :"
        );
        let _ = writeln!(m);
        let pending: Vec<_> = a
            .scope
            .third_party_files
            .iter()
            .filter(|f| f.status == "excluded_to_validate")
            .collect();
        for f in pending.iter().take(15) {
            let _ = writeln!(
                m,
                "- {} ({}, {})",
                code(&f.path),
                kind_fr(&f.kind),
                plural(f.symbols, "symbole", "symboles")
            );
        }
        if pending.len() > 15 {
            let _ = writeln!(m, "- … et {} autres (annexe B)", pending.len() - 15);
        }
        let _ = writeln!(m, ":::\n");
    }
    if a.scope.files_analyzed == 0 && a.scope.third_party_total > 0 && !a.scope.third_party_included
    {
        let _ = writeln!(m, ":::warning Rien à analyser");
        let _ = writeln!(m, "Tous les fichiers de code du dépôt sont des bibliothèques embarquées, du code minifié ou du code généré : les sections ci-dessous sont vides. Ajouter `--include-third-party` pour analyser ces fichiers quand même.");
        let _ = writeln!(m, ":::\n");
    }
    if hist.shallow {
        let _ = writeln!(m, ":::warning Clone superficiel");
        let _ = writeln!(m, "Le dépôt est un clone superficiel (historique tronqué). Les commits de frontière apparaissent comme des ajouts complets de fichiers : le churn des points chauds est gonflé et la propriété est biaisée. Relancer l'audit sur un clone complet pour des chiffres fiables.");
        let _ = writeln!(m, ":::\n");
    }
    if meta.uncommitted_changes {
        let _ = writeln!(m, ":::warning Modifications non commitées");
        let _ = writeln!(m, "L'arbre de travail contient des modifications non commitées : l'index peut ne pas correspondre au commit indiqué.");
        let _ = writeln!(m, ":::\n");
    }
    if a.index.digests_available && a.index.added_total > 0 {
        let shown = a
            .index
            .added_files
            .iter()
            .take(8)
            .map(|f| code(f))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(m, ":::warning Index incomplet : fichiers ajoutés");
        let _ = writeln!(
            m,
            "{} fichier(s) existent depuis l'indexation sans y figurer ({}{}). Le graphe d'appels et les comptes de noms les ignorent : aucun cycle n'est dit « prouvé » et aucun candidat au code mort n'a de preuve tant que l'index n'est pas reconstruit. Relancer `code-explorer analyze` avant de remettre le rapport.",
            a.index.added_total,
            shown,
            if a.index.added_total > 8 { ", …" } else { "" }
        );
        let _ = writeln!(m, ":::\n");
    }
    if a.index.digests_available && a.index.modified_total > 0 {
        let shown = a
            .index
            .modified_files
            .iter()
            .take(8)
            .map(|f| code(f))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(m, ":::warning Index périmé");
        let _ = writeln!(
            m,
            "{} fichier(s) ont changé depuis l'indexation ({}{}). Les contrôles de ce rapport (cycles « vérifiés », preuves du code mort) sont désactivés sur ces fichiers ; relancer `code-explorer analyze` avant de remettre le rapport.",
            a.index.modified_total,
            shown,
            if a.index.modified_total > 8 { ", …" } else { "" }
        );
        let _ = writeln!(m, ":::\n");
    } else if !a.index.digests_available {
        let _ = writeln!(m, ":::warning Actualité de l'index inconnue");
        let _ = writeln!(m, "L'index ne contient pas les empreintes des fichiers : impossible de savoir si le code a changé depuis l'indexation. Les preuves du code mort ne sont pas évaluées et aucun cycle n'est dit « vérifié ». Relancer `code-explorer analyze --force`.");
        let _ = writeln!(m, ":::\n");
    }
    if meta.index_commit_differs {
        let _ = writeln!(m, ":::warning Index antérieur au commit");
        let _ = writeln!(m, "L'index a été construit sur un autre commit que HEAD. Relancer `code-explorer analyze` avant de générer le rapport.");
        let _ = writeln!(m, ":::\n");
    }
    if hist.available && hist.commits_in_window == 0 {
        let _ = writeln!(m, ":::warning Fenêtre vide");
        let _ = writeln!(m, "Aucun commit dans les {} derniers jours : les sections points chauds et couplage sont vides. Élargir avec `--since`.", meta.since_days);
        let _ = writeln!(m, ":::\n");
    }

    // ── 2. Synthèse ──────────────────────────────────────────────────────
    let _ = writeln!(m, "## 2. Synthèse\n");
    let _ = writeln!(m, "Ce rapport ne donne **pas de note globale** : une lettre unique dépend trop de la profondeur de l'historique pour être défendable devant un client. Il donne des constats, chacun vérifiable.\n");
    let _ = writeln!(m, "| Indicateur | Valeur |");
    let _ = writeln!(m, "|---|---|");
    if a.hotspots.available {
        let _ = writeln!(
            m,
            "| Points chauds | {} fichiers modifiés dans la fenêtre, dont {} à risque élevé (score > 0,7) |",
            a.hotspots.files_changed, a.hotspots.high_risk
        );
    } else {
        let _ = writeln!(m, "| Points chauds | non évalués (pas d'historique git) |");
    }
    let _ = writeln!(
        m,
        "| Cycles | {} cycles d'appels de 2 éléments ou plus, {} auto-appels (surcharges probables) |",
        a.cycles.call_cycles_total, a.cycles.self_calls
    );
    if a.coupling.available {
        let _ = writeln!(
            m,
            "| Couplage temporel | {} paires, dont {} fortes (> 0,7) |",
            a.coupling.pairs_total, a.coupling.strong
        );
    } else {
        let _ = writeln!(m, "| Couplage temporel | non évalué |");
    }
    let _ = writeln!(
        m,
        "| Code mort | {} candidats en code de production (+ {} dans des chemins de tests, écartés) — **à confirmer** |",
        a.dead_code.production_total, a.dead_code.in_test_paths
    );
    let _ = writeln!(
        m,
        "| Complexité | moyenne {}, médiane {}, 90e centile {}, maximum {} ; {} fonctions de complexité élevée ou critique (> 10) |",
        fr(a.complexity.avg), a.complexity.p50, a.complexity.p90, a.complexity.max, a.complexity.high_or_critical
    );
    if a.ownership.available {
        let _ = writeln!(
            m,
            "| Propriété | {} identités d'auteurs ; {} fichiers sur {} sont écrits à 80 % et plus par une seule identité |",
            a.ownership.distinct_identities, a.ownership.files_at_least_80, a.ownership.files_analyzed
        );
    } else {
        let _ = writeln!(m, "| Propriété | non évaluée |");
    }
    let _ = writeln!(m);
    let n_actions = a.actions.len();
    if n_actions > 0 {
        let _ = writeln!(m, "**À retenir** :\n");
        for act in a.actions.iter().take(3) {
            let _ = writeln!(m, "- {} — {}", act.priority, act.title);
        }
        let _ = writeln!(m, "\nLe détail est au chapitre 9 (plan d'action).\n");
    }

    // ── 3. Points chauds ─────────────────────────────────────────────────
    let _ = writeln!(m, "## 3. Points chauds\n");
    let _ = writeln!(m, "Fichiers les plus modifiés sur {} jours (score = commits × churn, normalisé). Constats au niveau du fichier : pas de numéro de ligne ; la colonne « Où lire » donne la fonction la plus complexe du fichier, avec sa ligne.\n", meta.since_days);
    if !a.hotspots.available || a.hotspots.items.is_empty() {
        let _ = writeln!(m, "Aucun point chaud à rapporter (historique indisponible ou aucun commit dans la fenêtre).\n");
    } else {
        let _ = writeln!(
            m,
            "| Id | Fichier | Commits | Churn | Auteurs | Score | Où lire | Statut |"
        );
        let _ = writeln!(m, "|---|---|---|---|---|---|---|---|");
        for h in &a.hotspots.items {
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} | {} | {} | {} | {} |",
                code(&h.f.id),
                code(&h.f.location),
                h.commits,
                h.churn,
                h.authors,
                fr(h.score),
                h.entry_point
                    .as_deref()
                    .map(|e| code(&cell(e)))
                    .unwrap_or_else(|| "—".into()),
                status_cell(&h.f)
            );
        }
        let refs: Vec<&Finding> = a.hotspots.items.iter().map(|h| &h.f).collect();
        m.push_str(&repro_list(&refs));
    }

    // ── 4. Cycles ────────────────────────────────────────────────────────
    let _ = writeln!(m, "## 4. Cycles de dépendance\n");
    let _ = writeln!(
        m,
        "{} cycles d'appels (2 éléments ou plus) et {} auto-appels. Un auto-appel est presque toujours une surcharge qui appelle sa jumelle (l'index ne distingue pas les signatures) : ils ne sont pas listés.\n",
        a.cycles.call_cycles_total, a.cycles.self_calls
    );
    if !a.cycles.imports_available {
        let _ = writeln!(m, "Aucune relation d'import n'existe dans l'index pour ce dépôt : l'analyse de cycles d'imports n'est **pas significative** ici (c'est le cas du C#, dont les `using` ne désignent pas de fichiers).\n");
    } else {
        let _ = writeln!(
            m,
            "{} cycles d'imports entre fichiers.\n",
            a.cycles.import_cycles_total
        );
    }
    if a.cycles.items.is_empty() {
        let _ = writeln!(m, "Aucun cycle de 2 éléments ou plus à rapporter.\n");
    } else {
        let _ = writeln!(m, ":::warning À vérifier sur le code");
        let _ = writeln!(m, "Des cycles d'appels peuvent être fictifs lorsque deux méthodes portent le même nom (`ToString`, `Dispose`, `Add`…) ou lorsque la cible d'un appel dépend d'un type que le rapport ne résout pas. Le rapport relit donc le code et ne marque un cycle « appels retrouvés dans le code » que si chaque arête est un appel direct `Nom(…)`, sans récepteur, entre deux méthodes d'une même classe C# d'un même fichier, dont la classe et toutes les classes de base sont lues dans le dépôt (une classe partielle, ou qui hérite d'un type hors du dépôt comme `System.Random`, ne compte pas), avec un nom de cible unique, déclaré une seule fois dans son fichier, sans `#if` ni `[Conditional]`, et des fichiers inchangés depuis l'indexation. Un appel par `this`, une variable, un champ, une propriété, un nom de classe ou une expression n'est jamais compté comme retrouvé, même quand il atteint bien la cible : la cellule dit alors ce qui n'est pas prouvé. Les autres langages que le C# ne sont pas vérifiés. Tout cycle reste **à confirmer** tant que le consultant n'a pas relu les lignes indiquées.");
        let _ = writeln!(m, ":::\n");
        let _ = writeln!(
            m,
            "| Id | Portée | Taille | Gravité | Premiers éléments (fichier:ligne) | Vérification dans le code | Statut |"
        );
        let _ = writeln!(m, "|---|---|---|---|---|---|---|");
        for c in &a.cycles.items {
            let members = c
                .members
                .iter()
                .map(|x| code(&cell(x)))
                .collect::<Vec<_>>()
                .join(" → ");
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} | {} | {} | {} |",
                code(&c.f.id),
                scope_fr(&c.scope),
                c.length,
                severity_fr(&c.severity),
                members,
                if c.verified {
                    format!(
                        "**appels retrouvés dans le code** : {} (appels directs dans une même classe C#, hiérarchie lue dans le dépôt ; un cycle n'est pas en soi un défaut)",
                        cell(&c.verification)
                    )
                } else {
                    cell(&c.verification)
                },
                status_cell(&c.f)
            );
        }
        let refs: Vec<&Finding> = a.cycles.items.iter().map(|c| &c.f).collect();
        m.push_str(&repro_list(&refs));
    }

    // ── 5. Couplage ──────────────────────────────────────────────────────
    let _ = writeln!(m, "## 5. Couplage temporel\n");
    let _ = writeln!(m, "Paires de fichiers modifiées ensemble dans au moins 3 commits sur {} jours (force = commits communs ÷ plus grand nombre de commits des deux fichiers).\n", meta.since_days);
    if !a.coupling.available || a.coupling.items.is_empty() {
        let _ = writeln!(m, "Aucune paire à rapporter.\n");
    } else {
        let _ = writeln!(
            m,
            "| Id | Paire de fichiers | Commits communs | Force | Statut |"
        );
        let _ = writeln!(m, "|---|---|---|---|---|");
        for c in &a.coupling.items {
            let _ = writeln!(
                m,
                "| {} | {} ↔ {} | {} | {} | {} |",
                code(&c.f.id),
                code(&c.file_a),
                code(&c.file_b),
                c.shared_commits,
                fr(c.strength),
                status_cell(&c.f)
            );
        }
        let refs: Vec<&Finding> = a.coupling.items.iter().map(|c| &c.f).collect();
        m.push_str(&repro_list(&refs));
    }

    // ── 6. Propriété ─────────────────────────────────────────────────────
    let _ = writeln!(m, "## 6. Propriété du code (agrégée)\n");
    let _ = writeln!(m, "Ce rapport **ne contient aucun nom ni courriel d'auteur** : la propriété est présentée sous forme de comptes et de répartitions. Une même personne commitant sous deux identités est comptée deux fois.\n");
    if !a.ownership.available || a.ownership.files_analyzed == 0 {
        let _ = writeln!(m, "Propriété non évaluée (historique indisponible).\n");
    } else {
        let _ = writeln!(
            m,
            "{} fichiers suivis, {} identités d'auteurs. {} identités détiennent la propriété principale de 80 % des fichiers.\n",
            a.ownership.files_analyzed, a.ownership.distinct_identities, a.ownership.identities_for_80pct_of_files
        );
        let _ = writeln!(m, "| Part du principal contributeur | Fichiers |");
        let _ = writeln!(m, "|---|---|");
        for (label, n) in &a.ownership.buckets {
            let _ = writeln!(m, "| {} | {} |", label, n);
        }
        let _ = writeln!(m);
        if !a.ownership.exposed.is_empty() {
            let _ = writeln!(m, "Fichiers très modifiés dont une seule identité écrit 90 % et plus (risque de dépendance à une personne) :\n");
            let _ = writeln!(m, "| Id | Fichier | Part | Auteurs | Commits | Statut |");
            let _ = writeln!(m, "|---|---|---|---|---|---|");
            for e in &a.ownership.exposed {
                let _ = writeln!(
                    m,
                    "| {} | {} | {} % | {} | {} | {} |",
                    code(&e.f.id),
                    code(&e.f.location),
                    fr(e.ownership_pct),
                    e.author_count,
                    e.commits,
                    status_cell(&e.f)
                );
            }
            let refs: Vec<&Finding> = a.ownership.exposed.iter().map(|e| &e.f).collect();
            m.push_str(&repro_list(&refs));
        }
    }

    // ── 7. Code mort ─────────────────────────────────────────────────────
    let _ = writeln!(m, "## 7. Code mort — candidats à confirmer\n");
    let _ = writeln!(m, ":::warning Candidats, pas condamnés");
    let _ = writeln!(m, "Un candidat est une méthode ou fonction sans appelant dans le graphe. Elle peut pourtant être appelée par réflexion, par un conteneur d'injection, par un framework (gestionnaires d'événements, sérialisation) ou être passée comme délégué (groupe de méthodes). Dans une bibliothèque, une méthode publique sans appelant interne est peut-être l'API offerte aux clients du paquet, et une implémentation d'interface ou une surcharge est appelée par le code qui utilise l'interface. **Ne rien supprimer sans vérification.**");
    let _ = writeln!(m, ":::\n");
    let _ = writeln!(
        m,
        "{} candidats en code de production, hors fichiers tiers et hors chemins de tests ({} candidats dans des chemins de tests ont été écartés).\n",
        a.dead_code.production_total, a.dead_code.in_test_paths
    );
    if a.dead_code.name_not_cited + a.dead_code.name_cited > 0 {
        let _ = writeln!(
            m,
            "Le rapport relit le code pour classer les candidats par preuve : **{} à preuve forte** (méthode privée, sans attribut ni redéfinition, dont le nom n'apparaît nulle part ailleurs dans le code, commentaires et chaînes compris) ; **{} à preuve moyenne** (nom cité nulle part, mais méthode publique, redéfinie ou annotée : API, implémentation d'interface ou appel par un framework possibles) ; **{} à preuve faible** (nom cité ailleurs : appel par délégué, par interface, par réflexion ou que l'index n'a pas résolu, la plupart sont de faux positifs). Les preuves sont un comptage de mots et la lecture d'une ligne de déclaration, pas une garantie.\n",
            a.dead_code.strong, a.dead_code.medium, a.dead_code.name_cited
        );
    }
    if !a.dead_code.by_module.is_empty() {
        let _ = writeln!(m, "| Module | Candidats |");
        let _ = writeln!(m, "|---|---|");
        for (module, n) in &a.dead_code.by_module {
            let _ = writeln!(m, "| {} | {} |", code(module), n);
        }
        let _ = writeln!(m);
        let _ = writeln!(
            m,
            "Extrait de {} candidats (les mieux prouvés d'abord, répartis entre les modules ; la liste complète est dans l'export JSON : `code-explorer report --audit --format json`) :\n",
            a.dead_code.items.len()
        );
        let _ = writeln!(m, "| Id | Symbole | Fichier:ligne | Preuve | Statut |");
        let _ = writeln!(m, "|---|---|---|---|---|");
        for d in &a.dead_code.items {
            let proof = match (d.evidence.as_str(), d.name_mentions) {
                ("strong", _) => "**forte** (privée, nom cité nulle part ailleurs)".to_string(),
                ("medium", _) => {
                    "moyenne (nom cité nulle part, mais publique, redéfinie ou annotée)".to_string()
                }
                ("weak", Some(n)) => format!("faible (nom cité {n} fois ailleurs)"),
                _ => "non vérifiée".to_string(),
            };
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} | {} |",
                code(&d.f.id),
                code(&cell(&d.f.label)),
                code(&d.f.location),
                proof,
                status_cell(&d.f)
            );
        }
        let refs: Vec<&Finding> = a.dead_code.items.iter().map(|d| &d.f).collect();
        m.push_str(&repro_list(&refs));
    }

    // ── 8. Complexité ────────────────────────────────────────────────────
    let _ = writeln!(m, "## 8. Complexité cyclomatique\n");
    let _ = writeln!(
        m,
        "Mesurée sur {} fonctions du code de production (hors fichiers tiers et hors tests). Les lambdas sont comptées dans la fonction englobante ; la valeur n'a pas été comparée à un autre outil.\n",
        a.complexity.measured
    );
    let _ = writeln!(
        m,
        "| Moyenne | Médiane | 90e centile | 99e centile | Maximum |"
    );
    let _ = writeln!(m, "|---|---|---|---|---|");
    let _ = writeln!(
        m,
        "| {} | {} | {} | {} | {} |\n",
        fr(a.complexity.avg),
        a.complexity.p50,
        a.complexity.p90,
        a.complexity.p99,
        a.complexity.max
    );
    if a.complexity.suspect_constructors_skipped > 0 {
        let _ = writeln!(
            m,
            "{} dont le périmètre englobe le corps de la classe (constructeurs primaires C#) {} écarté{} : leur complexité est erronée.\n",
            plural(a.complexity.suspect_constructors_skipped, "constructeur", "constructeurs"),
            if a.complexity.suspect_constructors_skipped == 1 { "a été" } else { "ont été" },
            if a.complexity.suspect_constructors_skipped == 1 { "" } else { "s" }
        );
    }
    if a.complexity.items.is_empty() {
        let _ = writeln!(m, "Aucune fonction de complexité supérieure à 10.\n");
    } else {
        let _ = writeln!(
            m,
            "| Id | Fonction | Fichier:ligne | Complexité | Gravité | Lignes | Statut |"
        );
        let _ = writeln!(m, "|---|---|---|---|---|---|---|");
        for c in &a.complexity.items {
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} | {} | {} | {} |",
                code(&c.f.id),
                code(&cell(&c.f.label)),
                code(&c.f.location),
                c.complexity,
                severity_fr(&c.severity),
                c.lines.map(|l| l.to_string()).unwrap_or_else(|| "—".into()),
                status_cell(&c.f)
            );
        }
        let refs: Vec<&Finding> = a.complexity.items.iter().map(|c| &c.f).collect();
        m.push_str(&repro_list(&refs));
    }

    // ── 9. Plan d'action ─────────────────────────────────────────────────
    let _ = writeln!(m, "## 9. Plan d'action\n");
    if a.actions.is_empty() {
        let _ = writeln!(m, "Aucune action prioritaire déduite des constats.\n");
    } else {
        let _ = writeln!(m, "| Priorité | Action | Pourquoi | Constats |");
        let _ = writeln!(m, "|---|---|---|---|");
        for act in &a.actions {
            let refs = if act.refs.is_empty() {
                "—".to_string()
            } else {
                act.refs
                    .iter()
                    .map(|r| code(r))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let _ = writeln!(
                m,
                "| {} | **{}** | {} | {} |",
                act.priority,
                cell(&act.title),
                cell(&act.why),
                refs
            );
        }
        let _ = writeln!(m);
    }
    let _ = writeln!(m, "Aucune suppression automatique n'est proposée : chaque action passe par une vérification humaine.\n");

    // ── 10. Confirmés / à confirmer ──────────────────────────────────────
    let _ = writeln!(m, "## 10. Confirmés et à confirmer\n");
    let st = &a.annotations;
    let _ = writeln!(
        m,
        "Verdicts lus dans le fichier d'annotations : **{} confirmés**, **{} faux positifs**, **{} à confirmer**.{}\n",
        st.confirmed,
        st.false_positive,
        st.to_confirm,
        if st.stale > 0 {
            format!(" {} annotations ne correspondent à aucun constat de cette version (obsolètes).", st.stale)
        } else {
            String::new()
        }
    );
    if st.notes_with_url + st.notes_with_email > 0 {
        let _ = writeln!(m, ":::warning Notes à relire avant remise");
        let _ = writeln!(
            m,
            "{} note(s) contiennent une adresse web et {} une adresse e-mail. Les notes sont le texte du consultant, reproduit tel quel : les liens y sont aplatis en texte (aucun lien actif) mais les adresses restent lisibles. Les retirer si le rapport est remis hors du cercle prévu.",
            st.notes_with_url, st.notes_with_email
        );
        let _ = writeln!(m, ":::\n");
    }
    let findings = a.all_findings();
    let with = |status: &str| -> Vec<&&Finding> {
        findings.iter().filter(|f| f.status == status).collect()
    };
    for (title, key) in [
        ("Confirmés", "confirmed"),
        ("Faux positifs", "false_positive"),
    ] {
        let list = with(key);
        let _ = writeln!(m, "### {} ({})\n", title, list.len());
        if list.is_empty() {
            let _ = writeln!(m, "Aucun.\n");
            continue;
        }
        let _ = writeln!(m, "| Id | Constat | Emplacement | Note |");
        let _ = writeln!(m, "|---|---|---|---|");
        for f in list.iter().take(60) {
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} |",
                code(&f.id),
                code(&cell(&f.label)),
                code(&f.location),
                if f.note.is_empty() {
                    "—".to_string()
                } else {
                    note_cell(&f.note)
                }
            );
        }
        if list.len() > 60 {
            let _ = writeln!(m, "\n… et {} autres (export JSON).", list.len() - 60);
        }
        let _ = writeln!(m);
    }
    let pending = with("to_confirm");
    let _ = writeln!(m, "### À confirmer ({})\n", pending.len());
    if pending.is_empty() {
        let _ = writeln!(m, "Aucun.\n");
    } else {
        let kinds = [
            ("DED", "candidats au code mort"),
            ("CYC", "cycles"),
            ("HOT", "points chauds"),
            ("CPL", "couplages"),
            ("OWN", "fichiers à propriétaire unique"),
            ("CPX", "fonctions complexes"),
        ];
        let summary = kinds
            .iter()
            .filter_map(|(p, label)| {
                let n = pending.iter().filter(|f| f.id.starts_with(p)).count();
                (n > 0).then(|| format!("{n} {label}"))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(m, "{summary}. Les candidats au code mort sont listés au chapitre 7, les cycles au chapitre 4 ; la liste complète est dans l'export JSON.\n");
        let _ = writeln!(m, "Premiers constats à confirmer :\n");
        let _ = writeln!(m, "| Id | Constat | Emplacement |");
        let _ = writeln!(m, "|---|---|---|");
        for f in pending.iter().take(20) {
            let _ = writeln!(
                m,
                "| {} | {} | {} |",
                code(&f.id),
                code(&cell(&f.label)),
                code(&f.location)
            );
        }
        let _ = writeln!(m);
    }
    let _ = writeln!(m, "Les constats « mesurés » (points chauds, couplage, complexité) sont des mesures, pas des suspicions : ils ne demandent un verdict que si le consultant les annote.\n");

    // ── Annexes ──────────────────────────────────────────────────────────
    let _ = writeln!(m, "## Annexe A. Méthode et limites\n");
    for line in [
        "Le graphe est construit par analyse syntaxique (tree-sitter) : il ne résout pas la réflexion, l'injection de dépendances ni les appels dynamiques. Les appels vers des méthodes homonymes peuvent être rattachés au mauvais receveur, et les surcharges partagent un même identifiant.",
        "Les points chauds, le couplage et la propriété viennent de `git log` sur la fenêtre indiquée ; un clone superficiel ou une fenêtre trop courte les fausse.",
        "La complexité est calculée à l'analyse ; elle n'a pas été validée contre un autre outil.",
        "Les fichiers tiers, minifiés ou générés sont écartés lorsque l'un des indices de l'annexe B est constaté ; ces indices sont lexicaux. Un commentaire manuscrit qui reproduit exactement la bannière d'une bibliothèque connue (nom, version collée au nom, licence) dans un dossier conventionnel, ou un en-tête « généré » recopié sur du code écrit à la main, fait écarter le fichier à tort : `--include-file` le remet, `--include-third-party` remet tout.",
        "Ce rapport est un support de travail pour un consultant : il ne constitue ni une garantie ni une certification, et aucune suppression de code ne doit être décidée sur sa seule lecture.",
    ] {
        let _ = writeln!(m, "- {line}");
    }
    let _ = writeln!(m);
    let _ = writeln!(m, "**Cas non couverts** : aucun test ne couvre les cas suivants, le rapport n'en dit rien de sûr. Un appel redirigé par un générateur de source, un intercepteur ou un tissage d'IL ; du code écrit dans une chaîne interpolée ; `using static` et alias `using X = …` ; un commentaire d'adaptation versionné et licencié qui commence par le nom d'une bibliothèque (« Lodash 4.17.21 adapter for Acme checkout; MIT license. ») ; un en-tête « généré » sur un fichier écrit à la main ; les fichiers que l'indexeur ne lit pas ; le format PDF et le format Markdown, non testés de bout en bout. Liste tenue à jour dans `docs/AUDIT-REPORT.md`, section « Contrat ».\n");

    let _ = writeln!(m, "## Annexe B. Fichiers tiers, minifiés et générés\n");
    if a.scope.third_party_total == 0 {
        let _ = writeln!(m, "Aucun fichier tiers détecté.\n");
    } else {
        let n = a.scope.third_party_total;
        let verb = match (a.scope.third_party_included, n == 1) {
            (true, true) => "inclus dans",
            (true, false) => "inclus dans",
            (false, true) => "exclu de",
            (false, false) => "exclus de",
        };
        let _ = writeln!(m, "{} {} l'analyse. **Un fichier n'est écarté que si l'un de ces indices est constaté** (bannière de bibliothèque, manifeste de dépendances, en-tête déclarant du code généré, forme minifiée d'une bibliothèque reconnue, dossier d'un gestionnaire de paquets) ; un nom qui ressemble à une bibliothèque ou un commentaire dans le corps du fichier ne suffit pas. Ce sont des indices lexicaux, pas une preuve de provenance : relire cette liste avant de la reprendre dans un autre outil. La colonne « Indice constaté » dit ce qui a été relevé pour chaque fichier. Pour corriger une erreur : `--include-file <chemin>` remet un fichier dans l'analyse, `--exclude-file <chemin>` en écarte un (décision du consultant, signalée comme telle), ou le fichier `.codeexplorer/third-party.json` (`{{\"keep\": [], \"drop\": []}}`).\n", plural(n, "fichier", "fichiers"), verb);
        let _ = writeln!(
            m,
            "| Fichier | Type | Statut | Symboles | Indice constaté |"
        );
        let _ = writeln!(m, "|---|---|---|---|---|");
        const MAX_ROWS: usize = 400;
        for f in a.scope.third_party_files.iter().take(MAX_ROWS) {
            let _ = writeln!(
                m,
                "| {} | {} | {} | {} | {} |",
                code(&f.path),
                kind_fr(&f.kind),
                status_fr(&f.status),
                f.symbols,
                cell(&f.reason)
            );
        }
        if a.scope.third_party_files.len() > MAX_ROWS {
            let _ = writeln!(
                m,
                "\n… et {} autres fichiers (liste complète : `code-explorer report --audit --format json`, clé `scope.third_party_files`).",
                a.scope.third_party_files.len() - MAX_ROWS
            );
        }
        let _ = writeln!(m);
    }

    let _ = writeln!(m, "## Annexe C. Annoter ce rapport\n");
    let _ = writeln!(m, "Les verdicts se notent dans un fichier JSON relu à chaque génération (`--annotations <fichier>`, par défaut `.codeexplorer/audit-annotations.json`). Un identifiant désigne un constat de façon stable : le verdict survit à une régénération. Statuts : `confirmed`, `to_confirm`, `false_positive`.\n");
    if let Some(sk) = skeleton {
        let mut shown = sk.clone();
        shown.annotations.truncate(8);
        if let Ok(json) = serde_json::to_string_pretty(&shown) {
            let _ = writeln!(m, "Squelette (les 8 premiers constats ; le fichier complet est écrit au premier passage s'il n'existe pas) :\n");
            let _ = writeln!(m, "```json\n{json}\n```\n");
        }
    }
    let _ = writeln!(m, "Régénérer : {}\n", code("code-explorer report --audit --format html --annotations audit-annotations.json --output rapport-audit.html"));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_and_code_cannot_break_a_row() {
        assert_eq!(cell("a|b\nc"), "a¦b c");
        assert_eq!(code("a`b"), "`a'b`");
    }

    #[test]
    fn numbers_use_the_french_decimal_comma() {
        assert_eq!(fr(1.9), "1,9");
        assert_eq!(fr(12.0), "12");
        assert_eq!(severity_fr("high"), "élevée");
        assert_eq!(scope_fr("calls"), "appels");
    }

    #[test]
    fn plural_forms() {
        assert_eq!(plural(0, "fichier", "fichiers"), "0 fichier");
        assert_eq!(plural(1, "fichier", "fichiers"), "1 fichier");
        assert_eq!(plural(2, "fichier", "fichiers"), "2 fichiers");
    }
}
