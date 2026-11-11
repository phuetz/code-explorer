//! Deployment guide generator.

use crate::trf;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;

use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;

use crate::commands::doc_lang::tr;

pub(super) fn generate_deployment_guide(
    docs_dir: &Path,
    _repo_name: &str,
    graph: &KnowledgeGraph,
) -> Result<()> {
    let out_path = docs_dir.join("deployment.md");
    let mut f = std::fs::File::create(&out_path)?;

    writeln!(
        f,
        "{}",
        tr(
            "# Guide d'environnement et de déploiement",
            "# Environment and deployment guide"
        )
    )?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "> Informations techniques pour configurer et déployer l'application.",
            "> Technical information to configure and deploy the application."
        )
    )?;
    writeln!(f)?;

    writeln!(f, "{}", trf!("## Prérequis", "## Prerequisites"))?;
    writeln!(f, "{}", tr("Les prérequis doivent être établis à partir des déclarations et procédures présentes dans le dépôt. Aucune version de serveur ou procédure de publication n'est déduite des noms de classes.", "Prerequisites must be established from declarations and procedures in the repository. Server versions and publication procedures are not inferred from class names."))?;
    writeln!(f)?;
    // Databases from DbContext nodes
    let db_contexts: Vec<&GraphNode> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::DbContext)
        .collect();
    writeln!(f, "{}", tr("## Bases de données", "## Databases"))?;
    writeln!(f)?;
    if db_contexts.is_empty() {
        writeln!(f, "{}", trf!("Consultez les déclarations de configuration citées ci-dessous pour établir les bases de données utilisées.", "Consult the configuration declarations cited below to establish which databases are used."))?;
    } else {
        for ctx in &db_contexts {
            writeln!(
                f,
                "- **{}** (`{}`)",
                ctx.properties.name, ctx.properties.file_path
            )?;
        }
    }
    writeln!(f)?;

    // External services
    let ext_services: Vec<&GraphNode> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::ExternalService)
        .collect();
    writeln!(f, "{}", tr("## Services externes", "## External services"))?;
    writeln!(f)?;
    if ext_services.is_empty() {
        writeln!(
            f,
            "{}",
            tr(
                "Aucun service externe détecté.",
                "No external service detected."
            )
        )?;
    } else {
        for svc in &ext_services {
            writeln!(
                f,
                "- **{}** — source : `{}`",
                svc.properties.name, svc.properties.file_path
            )?;
        }
    }
    writeln!(f)?;

    writeln!(f, "## Configuration")?;
    writeln!(f, "{}", trf!("Les fichiers présents et leurs déclarations sont inventoriés ci-dessous ; leurs valeurs sensibles ne sont pas reproduites.", "Existing files and their declarations are listed below; sensitive values are omitted."))?;
    writeln!(f)?;
    // List config files detected
    let config_files: Vec<&GraphNode> = graph
        .iter_nodes()
        .filter(|n| {
            n.label == NodeLabel::File
                && (n.properties.file_path.ends_with(".config")
                    || n.properties.file_path.ends_with(".Config"))
                && !n.properties.file_path.contains("PackageTmp")
                && !n.properties.file_path.contains("/obj/")
                && !n.properties.file_path.contains("\\obj\\")
        })
        .collect();

    if !config_files.is_empty() {
        writeln!(
            f,
            "{}",
            tr(
                "### Fichiers de configuration détectés",
                "### Configuration files detected"
            )
        )?;
        writeln!(f)?;
        writeln!(f, "{}", tr("| Fichier | Rôle |", "| File | Role |"))?;
        writeln!(f, "|---------|------|")?;
        for cf in &config_files {
            let path = cf.properties.file_path.replace('\\', "/");
            let role = if path.contains("Web.config")
                && !path.contains(".Release")
                && !path.contains(".Debug")
            {
                tr("Configuration principale", "Main configuration")
            } else if path.contains("Release") {
                tr(
                    "Transformation pour la production",
                    "Production transformation",
                )
            } else if path.contains("Debug") {
                tr(
                    "Transformation pour le développement",
                    "Development transformation",
                )
            } else if path.contains("Qualification") {
                tr("Transformation pour la qualification", "QA transformation")
            } else if path.contains("packages.config") {
                tr("Dépendances NuGet", "NuGet dependencies")
            } else {
                tr("Configuration", "Configuration")
            };
            writeln!(f, "| `{}` | {} |", path, role)?;
        }
        writeln!(f)?;
    }

    println!("  {} deployment.md", "OK".green());
    Ok(())
}

// ─── Service Description Helper ───────────────────────────────────────

/// Purpose of a service guessed from its name. The specific branches
/// describe one client's business (product catalog, price grids, EXTLEDGER,
/// Hangfire…) without reading it from the analyzed code: invented content
/// (B6), left in French. Only the neutral fallback follows the document
/// language. The `_fr` suffix is kept because docs.rs imports this name.
pub(super) fn describe_service_fr(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("product") {
        "Gestion du catalogue produits et paramétrage"
    } else if lower.contains("price") {
        "Calcul des grilles tarifaires et tranches"
    } else if lower.contains("case") {
        "Création et suivi des commandes"
    } else if lower.contains("invoice") {
        "Facturation fournisseurs et paiements"
    } else if lower.contains("customer") {
        "Recherche et gestion des clients"
    } else if lower.contains("letter") {
        "Génération et envoi de lettres"
    } else if lower.contains("profil") {
        "Gestion des profils et habilitations"
    } else if lower.contains("utilisateur") {
        "Administration des comptes utilisateurs"
    } else if lower.contains("statistique") {
        "Tableaux de bord et restitutions"
    } else if lower.contains("parametr") {
        "Configuration et paramètres système"
    } else if lower.contains("message") {
        "Gestion des messages d'erreur et d'accueil"
    } else if lower.contains("grpprod") {
        "Gestion des groupes de produits"
    } else if lower.contains("appconfig") {
        "Données et paramètres applicatifs"
    } else if lower.contains("background") {
        "Traitement asynchrone (Hangfire)"
    } else if lower.contains("extledger") {
        "Export comptable vers EXTLEDGER"
    } else if lower.contains("numbering") {
        "Numérotation des séquences"
    } else if lower.contains("unitofwork") {
        "Gestion transactionnelle des données"
    } else {
        tr("Service métier", "Business service")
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
        let dir = std::env::temp_dir().join(format!("ce-deploy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(node(
            "Controller:Home",
            NodeLabel::Controller,
            "HomeController",
            "Web/HomeController.cs",
        ));
        graph.add_node(node(
            "File:Web/Web.config",
            NodeLabel::File,
            "Web.config",
            "Web/Web.config",
        ));
        graph.add_node(node(
            "File:Web/Web.Release.config",
            NodeLabel::File,
            "Web.Release.config",
            "Web/Web.Release.config",
        ));
        generate_deployment_guide(&dir, "shop", &graph).unwrap();
        let text = std::fs::read_to_string(dir.join("deployment.md")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        text
    }

    #[test]
    fn deployment_guide_is_french_by_default() {
        let text = guide();
        assert!(text.starts_with("# Guide d'environnement et de déploiement\n"));
        assert!(text.contains("Les prérequis doivent être établis"));
        assert!(!text.contains(".NET Framework 4.8"));
        assert!(!text.contains("Chaque environnement a sa propre transformation"));
        assert_eq!(describe_service_fr("AuditService"), "Service métier");
    }

    #[test]
    fn deployment_guide_is_entirely_english_with_lang_en() {
        let _en = set(DocLang::En);
        let text = guide();
        for expected in [
            "# Environment and deployment guide",
            "## Prerequisites",
            "Prerequisites must be established",
            "No external service detected.",
            "Consult the configuration declarations cited below",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
        for french in [
            "Guide d",
            "Prérequis",
            "Aucun",
            "Fichier",
            "Déploiement",
            "Environnement",
            "pour",
        ] {
            assert!(!text.contains(french), "French {french:?} in:\n{text}");
        }
        assert_eq!(describe_service_fr("AuditService"), "Business service");
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    #[test]
    fn regression_deployment_does_not_invent_a_stack() {
        let dir =
            std::env::temp_dir().join(format!("deployment-regression-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "entity".into(),
            label: NodeLabel::DbEntity,
            properties: NodeProperties {
                name: "Thing".into(),
                file_path: "model.py".into(),
                ..Default::default()
            },
        });
        generate_deployment_guide(&dir, "python-library", &graph).unwrap();
        let text = std::fs::read_to_string(dir.join("deployment.md")).unwrap();
        for absent in [
            ".NET Framework 4.8",
            "SQL Server",
            "IIS",
            "Web.config",
            "Visual Studio",
        ] {
            assert!(!text.contains(absent), "Invented: {absent}");
        }
        let (_, frameworks, _, _) =
            crate::commands::generate::utils::detect_technology_stack(&graph, &Default::default());
        assert!(frameworks.is_empty(), "Entity does not prove EF6");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
