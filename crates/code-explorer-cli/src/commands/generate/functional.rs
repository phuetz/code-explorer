//! Functional guide generator (business-oriented documentation).

use std::io::Write;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;

use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;

use super::utils::*;
use crate::commands::doc_lang::tr;
use crate::trf;

pub(super) fn generate_functional_guide(
    docs_dir: &Path,
    repo_name: &str,
    graph: &KnowledgeGraph,
) -> Result<()> {
    let label_counts = count_nodes_by_label(graph);
    let has_controllers = label_counts
        .get(&NodeLabel::Controller)
        .copied()
        .unwrap_or(0)
        > 0;

    // Only generate for ASP.NET MVC projects with controllers
    if !has_controllers {
        return Ok(());
    }

    let out_path = docs_dir.join("functional-guide.md");
    let mut f = std::fs::File::create(&out_path)?;

    let ctrl_count = label_counts
        .get(&NodeLabel::Controller)
        .copied()
        .unwrap_or(0);
    let view_count = label_counts.get(&NodeLabel::View).copied().unwrap_or(0);
    let action_count = label_counts
        .get(&NodeLabel::ControllerAction)
        .copied()
        .unwrap_or(0);
    let entity_count = label_counts.get(&NodeLabel::DbEntity).copied().unwrap_or(0);
    let svc_count = label_counts.get(&NodeLabel::Service).copied().unwrap_or(0);
    let ui_count = label_counts
        .get(&NodeLabel::UiComponent)
        .copied()
        .unwrap_or(0);
    let ext_count = label_counts
        .get(&NodeLabel::ExternalService)
        .copied()
        .unwrap_or(0);

    // Collect controllers and group actions by controller
    let controllers: Vec<&GraphNode> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::Controller)
        .collect();

    writeln!(
        f,
        "{}",
        trf!(
            "# Guide fonctionnel — {}",
            "# Functional guide — {}",
            repo_name
        )
    )?;
    writeln!(f, "<!-- GNX:LEAD -->")?;
    writeln!(f)?;

    // Source files
    let ctrl_files: Vec<&str> = controllers
        .iter()
        .map(|c| c.properties.file_path.as_str())
        .take(10)
        .collect();
    write!(f, "{}", source_files_section(&ctrl_files))?;

    writeln!(
        f,
        "{}",
        tr(
            "> Ce guide décrit les modules fonctionnels de l'application du point de vue métier.",
            "> This guide describes the functional modules of the application from a business point of view."
        )
    )?;
    writeln!(
        f,
        "{}",
        tr(
            "> Il est destiné aux responsables de service et aux personnes reprenant l'application.",
            "> It is intended for business owners and for anyone taking over the application."
        )
    )?;
    writeln!(f)?;

    // Structural counts and their source labels, without assigning a runtime stack.
    writeln!(f, "{}", tr("| Indicateur | Valeur |", "| Signal | Value |"))?;
    writeln!(f, "|----------|--------|")?;
    for (label, value) in [
        (
            tr("Modules fonctionnels", "Functional modules"),
            count_noun(
                ctrl_count,
                "contrôleur",
                "contrôleurs",
                "controller",
                "controllers",
            ),
        ),
        (
            tr("Fonctionnalités", "Features"),
            count_noun(action_count, "action", "actions", "action", "actions"),
        ),
        (
            tr("Écrans", "Screens"),
            count_noun(
                view_count,
                tr("vue", "view"),
                tr("vues", "views"),
                "view",
                "views",
            ),
        ),
        (
            tr("Entités de données", "Data entities"),
            entity_count.to_string(),
        ),
        (
            tr("Services métier", "Business services"),
            svc_count.to_string(),
        ),
        (
            tr("Composants UI", "UI components"),
            trf!(
                "{} composants UI indexés",
                "{} indexed UI components",
                ui_count
            ),
        ),
        (
            tr("Intégrations externes", "External integrations"),
            ext_count.to_string(),
        ),
    ] {
        writeln!(f, "| {} | {} |", label, value)?;
    }
    writeln!(f)?;
    // Generate module documentation for each controller
    // Sort by action count descending (most important first)
    let mut ctrl_with_actions: Vec<(&GraphNode, Vec<&GraphNode>)> = controllers
        .iter()
        .map(|ctrl| {
            let actions: Vec<&GraphNode> = graph
                .iter_nodes()
                .filter(|n| {
                    n.label == NodeLabel::ControllerAction
                        && n.properties.file_path == ctrl.properties.file_path
                })
                .collect();
            (*ctrl, actions)
        })
        .collect();
    ctrl_with_actions.sort_by(|a, b| {
        b.1.len()
            .cmp(&a.1.len())
            .then_with(|| a.0.properties.file_path.cmp(&b.0.properties.file_path))
    });

    for (ctrl, actions) in &ctrl_with_actions {
        let name = ctrl
            .properties
            .name
            .strip_suffix("Controller")
            .unwrap_or(&ctrl.properties.name);

        // Skip RootController (base class, not a real module)
        if name == "Root" || name == "PdfView" || name == "Print" {
            continue;
        }

        writeln!(f, "---")?;
        writeln!(f)?;
        writeln!(f, "## {}", name)?;
        writeln!(f)?;

        // Heuristic business description
        let desc = describe_controller_fr(&ctrl.properties.name);
        writeln!(
            f,
            "{}",
            trf!(
                "**Hypothèse métier à valider (nom du controller) :** {} — source : `{}`",
                "**Business hypothesis to validate (controller name):** {} — source: `{}`",
                desc,
                ctrl.properties.file_path
            )
        )?;
        writeln!(f)?;

        // Count views for this controller. Match the conventional ASP.NET
        // MVC layout `Views/{ControllerName}/*.cshtml` so a controller like
        // `User` does not accidentally pick up unrelated directories whose
        // name merely CONTAINS "User" (e.g. `Views/PasswordUserReset/`).
        let path_segment = format!("/{}/", name);
        let ctrl_views: Vec<&GraphNode> = graph
            .iter_nodes()
            .filter(|n| {
                n.label == NodeLabel::View && n.properties.file_path.contains(&path_segment)
            })
            .collect();

        // Same segment match for UI components (Telerik grids etc.).
        let ctrl_ui: Vec<&GraphNode> = graph
            .iter_nodes()
            .filter(|n| {
                n.label == NodeLabel::UiComponent && n.properties.file_path.contains(&path_segment)
            })
            .collect();

        writeln!(f, "| | |")?;
        writeln!(f, "|---|---|")?;
        writeln!(f, "| **Actions** | {} |", actions.len())?;
        writeln!(
            f,
            "| **{}** | {} |",
            tr("Écrans", "Screens"),
            count_noun(
                ctrl_views.len(),
                tr("vue", "view"),
                tr("vues", "views"),
                "view",
                "views"
            )
        )?;
        if !ctrl_ui.is_empty() {
            writeln!(
                f,
                "{}",
                trf!(
                    "| **Composants UI indexés** | {} |",
                    "| **Indexed UI components** | {} |",
                    ctrl_ui.len()
                )
            )?;
        }
        writeln!(f)?;

        // Key actions (group by GET/POST)
        let _get_actions: Vec<&&GraphNode> = actions
            .iter()
            .filter(|a| {
                a.properties
                    .http_method
                    .as_deref()
                    .unwrap_or(tr("non précisé", "unspecified"))
                    == tr("non précisé", "unspecified")
            })
            .collect();
        let _post_actions: Vec<&&GraphNode> = actions
            .iter()
            .filter(|a| {
                a.properties
                    .http_method
                    .as_deref()
                    .unwrap_or(tr("non précisé", "unspecified"))
                    == "POST"
            })
            .collect();

        writeln!(
            f,
            "{}",
            tr("**Processus principaux :**", "**Main processes:**")
        )?;
        writeln!(f)?;

        // List top actions by name patterns
        let mut listed = 0;
        for action in actions.iter().take(15) {
            let aname = &action.properties.name;
            let method = action
                .properties
                .http_method
                .as_deref()
                .unwrap_or(tr("non précisé", "unspecified"));
            let icon = if method == "POST" {
                "\u{270f}\u{fe0f}"
            } else {
                "\u{1f4c4}"
            };
            writeln!(f, "- {} **{}** ({})", icon, aname, method)?;
            listed += 1;
        }
        if actions.len() > listed {
            writeln!(
                f,
                "{}",
                trf!(
                    "- *...et {}*",
                    "- *...and {}*",
                    count_noun(
                        actions.len() - listed,
                        "autre action",
                        "autres actions",
                        "more action",
                        "more actions"
                    )
                )
            )?;
        }
        writeln!(f)?;

        // Key grids
        if !ctrl_ui.is_empty() {
            writeln!(f, "{}", trf!("**Composants UI :**", "**UI components:**"))?;
            writeln!(f)?;
            for comp in ctrl_ui.iter().take(5) {
                let cols = comp.properties.description.as_deref().unwrap_or("");
                let model = comp.properties.bound_model.as_deref().unwrap_or("-");
                writeln!(
                    f,
                    "{}",
                    trf!(
                        "- **{}** (modèle : `{}`)",
                        "- **{}** (model: `{}`)",
                        comp.properties.name,
                        model
                    )
                )?;
                if !cols.is_empty() {
                    writeln!(f, "{}", trf!("  - Colonnes : {}", "  - Columns: {}", cols))?;
                }
            }
            writeln!(f)?;
        }

        // Criticality
        let criticality = if actions.len() > 30 {
            tr(
                "\u{1f534} **Très élevé** — Nombre élevé d’actions indexées",
                "\u{1f534} **Very high** — High indexed action count",
            )
        } else if actions.len() > 10 {
            tr(
                "\u{1f7e1} **Élevé** — Nombre intermédiaire d’actions indexées",
                "\u{1f7e1} **High** — Intermediate indexed action count",
            )
        } else {
            tr(
                "\u{1f7e2} **Moyen** — Nombre réduit d’actions indexées",
                "\u{1f7e2} **Medium** — Low indexed action count",
            )
        };
        writeln!(
            f,
            "{}",
            trf!(
                "**Volume structurel :** {}",
                "**Structural volume:** {}",
                criticality
            )
        )?;
        writeln!(f)?;
    }

    // Synthesis
    writeln!(f, "<!-- GNX:CLOSING -->")?;
    writeln!(f, "---")?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        trf!(
            "## Synthèse : Modules avec le plus d’actions",
            "## Summary: modules with most actions"
        )
    )?;
    writeln!(f)?;

    // Sort by action count, take top 3
    let top3: Vec<&(&GraphNode, Vec<&GraphNode>)> = ctrl_with_actions
        .iter()
        .filter(|(c, _)| {
            let n = c.properties.name.as_str();
            n != "RootController" && n != "PdfViewController" && n != "PrintController"
        })
        .take(3)
        .collect();

    for (i, (ctrl, actions)) in top3.iter().enumerate() {
        let name = ctrl
            .properties
            .name
            .strip_suffix("Controller")
            .unwrap_or(&ctrl.properties.name);
        writeln!(f, "### {}. {}", i + 1, name)?;
        writeln!(f)?;
        writeln!(
            f,
            "**{} actions** — {}",
            actions.len(),
            tr(
                "responsabilité métier à vérifier dans les sources",
                "business responsibility to verify in the sources"
            )
        )?;
        writeln!(f)?;
    }

    writeln!(f, "---")?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "**Voir aussi :** [Vue d'ensemble](./overview.md) · [Architecture](./architecture.md)",
            "**See also:** [Overview](./overview.md) · [Architecture](./architecture.md)"
        )
    )?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "[\u{2190} Précédent : Vue d'ensemble](./overview.md) | [Suivant : Architecture \u{2192}](./architecture.md)",
            "[\u{2190} Previous: Overview](./overview.md) | [Next: Architecture \u{2192}](./architecture.md)"
        )
    )?;

    println!("  {} {}", "OK".green(), out_path.display());

    Ok(())
}

pub(super) fn describe_controller_fr(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("administration") {
        "Configurer le référentiel produits (catégories, produits, grilles tarifaires, plafonds, majorations, tarifs, pièces jointes). C'est le socle de paramétrage dont dépend toute l'application."
    } else if lower.contains("case") {
        "Gérer le cycle de vie complet des commandes — de la création à la clôture, en passant par le calcul des prix via les grilles tarifaires et la sélection des produits."
    } else if lower.contains("invoice") {
        "Gérer la chaîne financière : facturation fournisseurs, paiement clients, régularisations, validation et export EXTLEDGER vers le grand livre comptable."
    } else if lower.contains("customer") {
        "Rechercher et consulter les profils des clients et contacts issus du WebAPI ExternalApi, puis les lier aux commandes."
    } else if lower.contains("letter") {
        "Générer des lettres personnalisées aux clients — individuellement ou en masse — à partir de modèles avec champs de fusion."
    } else if lower.contains("statistique") {
        "Produire les tableaux de bord et rapports : suivi budgétaire, comptage commandes, analyse paiements, restitutions mensuelles."
    } else if lower.contains("fournisseur") {
        "Gérer le référentiel des fournisseurs et leur association aux commandes."
    } else if lower.contains("utilisateur") {
        "Administrer les comptes utilisateurs, les profils d'habilitation et les droits d'accès par périmètre."
    } else if lower.contains("profil") {
        "Gérer les profils d'habilitation et les autorisations fonctionnelles des utilisateurs."
    } else if lower.contains("intervention") {
        "Suivre les interventions terrain liées aux commandes clients."
    } else if lower.contains("commission") {
        "Gérer les commissions de validation des commandes (nationales et locales)."
    } else if lower.contains("mco") {
        "Module de maintien en condition opérationnelle — suivi de la disponibilité et des cas particuliers."
    } else if lower.contains("archiver") {
        "Archiver les commandes clôturées pour libérer l'espace de travail courant."
    } else if lower.contains("home") {
        "Page d'accueil avec messages d'information, authentification et navigation principale."
    } else {
        tr(
            "Module fonctionnel de l'application.",
            "Functional module of the application.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::doc_lang::{set, DocLang};

    fn node(id: &str, label: NodeLabel, name: &str, file_path: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: file_path.to_string(),
                ..Default::default()
            },
        }
    }

    fn guide() -> String {
        let dir = std::env::temp_dir().join(format!("ce-functional-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph = KnowledgeGraph::new();
        let file = "Web/Controllers/OrdersController.cs";
        graph.add_node(node(
            "Controller:Orders",
            NodeLabel::Controller,
            "OrdersController",
            file,
        ));
        for name in [
            "List",
            "Details",
            "Create",
            "Edit",
            "Delete",
            "ExportCsv",
            "Totals",
        ] {
            graph.add_node(node(
                &format!("ControllerAction:{name}"),
                NodeLabel::ControllerAction,
                name,
                file,
            ));
        }
        graph.add_node(node(
            "View:Index",
            NodeLabel::View,
            "Index",
            "Web/Views/Orders/Index.cshtml",
        ));
        generate_functional_guide(&dir, "shop", &graph).unwrap();
        let text = std::fs::read_to_string(dir.join("functional-guide.md")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        text
    }

    #[test]
    fn functional_guide_is_french_by_default() {
        let text = guide();
        assert!(text.starts_with("# Guide fonctionnel — shop\n"));
        assert!(text.contains("| Modules fonctionnels | 1 contrôleur |"));
        assert!(text.contains("| **Écrans** | 1 vue |"));
        assert!(text.contains("[\u{2190} Précédent : Vue d'ensemble](./overview.md)"));
    }

    #[test]
    fn functional_guide_fixed_labels_are_english_with_lang_en() {
        let _en = set(DocLang::En);
        let text = guide();
        for expected in [
            "# Functional guide — shop",
            "<summary>Relevant source files</summary>",
            "> This guide describes the functional modules of the application",
            "| Signal | Value |",
            "| Functional modules | 1 controller |",
            "| Features | 7 actions |",
            "| Screens | 1 view |",
            "| UI components | 0 indexed UI components |",
            "**Business hypothesis to validate (controller name):** Functional module of the application.",
            "| **Screens** | 1 view |",
            "**Main processes:**",
            "**Structural volume:**", "## Summary: modules with most actions",
            "**7 actions** — business responsibility to verify in the sources",
            "**See also:** [Overview](./overview.md)",
            "[\u{2190} Previous: Overview](./overview.md) | [Next: Architecture \u{2192}](./architecture.md)",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        // Structural evidence replaces the old invented business flow.
        assert!(!text.contains("participant U as User"));
        for french in [
            "Guide fonctionnel",
            "Fichiers source",
            "Finalité",
            "Écrans",
            "Processus principaux",
            "Niveau de criticité",
            "Flux principal",
            "Flux critiques",
            "Synthèse",
            "Voir aussi",
            "Précédent",
            "Rechercher",
            "Utilisateur",
        ] {
            assert!(!text.contains(french), "French {french:?} in:\n{text}");
        }
    }
}
