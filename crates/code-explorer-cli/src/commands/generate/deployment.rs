//! Deployment guide generator.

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

    writeln!(f, "{}", tr("## Prérequis", "## Prerequisites"))?;
    writeln!(f, "- .NET Framework 4.8")?;
    writeln!(f, "- Visual Studio 2019/2022")?;
    writeln!(f, "- SQL Server 2012+")?;
    writeln!(f, "- IIS / IIS Express")?;
    writeln!(
        f,
        "{}",
        tr(
            "- Node.js (pour les scripts de construction du front-end)",
            "- Node.js (for the front-end build scripts)"
        )
    )?;
    writeln!(f)?;

    writeln!(f)?;

    // Databases from DbContext nodes
    let db_contexts: Vec<&GraphNode> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::DbContext)
        .collect();
    writeln!(f, "{}", tr("## Bases de données", "## Databases"))?;
    writeln!(f)?;
    if db_contexts.is_empty() {
        writeln!(
            f,
            "{}",
            tr("Aucun DbContext détecté.", "No DbContext detected.")
        )?;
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
            let stype = svc.properties.service_type.as_deref().unwrap_or("REST");
            writeln!(f, "- **{}** ({})", svc.properties.name, stype)?;
        }
    }
    writeln!(f)?;

    writeln!(f, "## Configuration")?;
    writeln!(f, "<!-- GNX:INTRO:configuration -->")?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "Les fichiers `Web.config` contiennent les paramètres par environnement.",
            "The `Web.config` files hold the settings of each environment."
        )
    )?;
    writeln!(
        f,
        "{}",
        tr(
            "Chaque environnement a sa propre transformation `Web.{env}.config`.",
            "Each environment has its own `Web.{env}.config` transformation."
        )
    )?;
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

    // ASP.NET deployment checklist
    let has_controllers = graph.iter_nodes().any(|n| n.label == NodeLabel::Controller);
    if has_controllers {
        writeln!(
            f,
            "{}",
            tr("## Déploiement ASP.NET MVC", "## ASP.NET MVC deployment")
        )?;
        writeln!(f, "<!-- GNX:INTRO:deploiement-aspnet -->")?;
        writeln!(f)?;
        writeln!(f, "{}", tr("### Liste de contrôle", "### Checklist"))?;
        writeln!(f)?;
        for step in [
            tr(
                "1. **Compiler en Release** : `msbuild /p:Configuration=Release`",
                "1. **Build in Release**: `msbuild /p:Configuration=Release`",
            ),
            tr(
                "2. **Publier** : clic droit \u{2192} Publier \u{2192} Profil de publication",
                "2. **Publish**: right-click \u{2192} Publish \u{2192} publish profile",
            ),
            tr(
                "3. **Transformations** : `Web.Release.config` appliquée automatiquement",
                "3. **Transformations**: `Web.Release.config` is applied automatically",
            ),
            tr(
                "4. **IIS** : pool d'applications .NET 4.x (pipeline intégré), pointant vers le dossier publié",
                "4. **IIS**: .NET 4.x application pool (integrated pipeline), pointing to the published folder",
            ),
            tr(
                "5. **Chaînes de connexion** : les configurer dans le `Web.config` du serveur",
                "5. **Connection strings**: configure them in the server's `Web.config`",
            ),
            tr(
                "6. **Tester** : ouvrir l'URL du site",
                "6. **Test**: open the site URL",
            ),
        ] {
            writeln!(f, "{}", step)?;
        }
        writeln!(f)?;

        writeln!(f, "{}", tr("### Environnements", "### Environments"))?;
        writeln!(f)?;
        writeln!(
            f,
            "{}",
            tr(
                "| Environnement | Transformation | Usage |",
                "| Environment | Transformation | Purpose |"
            )
        )?;
        writeln!(f, "|--------------|----------------|-------|")?;
        writeln!(
            f,
            "{}",
            tr(
                "| Développement | `Web.Debug.config` | Débogage local (IIS Express) |",
                "| Development | `Web.Debug.config` | Local debugging (IIS Express) |"
            )
        )?;
        writeln!(
            f,
            "{}",
            tr(
                "| Qualification | `Web.Qualification.config` | Tests de préproduction |",
                "| QA | `Web.Qualification.config` | Pre-production testing |"
            )
        )?;
        writeln!(
            f,
            "{}",
            tr(
                "| Production | `Web.Release.config` | Serveur de production |",
                "| Production | `Web.Release.config` | Production server |"
            )
        )?;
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
        assert!(
            text.contains("Chaque environnement a sa propre transformation `Web.{env}.config`.")
        );
        assert!(text.contains("### Liste de contrôle"));
        assert_eq!(describe_service_fr("AuditService"), "Service métier");
    }

    #[test]
    fn deployment_guide_is_entirely_english_with_lang_en() {
        let _en = set(DocLang::En);
        let text = guide();
        for expected in [
            "# Environment and deployment guide",
            "## Prerequisites",
            "No DbContext detected.",
            "No external service detected.",
            "Each environment has its own `Web.{env}.config` transformation.",
            "| `Web/Web.config` | Main configuration |",
            "| `Web/Web.Release.config` | Production transformation |",
            "## ASP.NET MVC deployment",
            "1. **Build in Release**: `msbuild /p:Configuration=Release`",
            "| Development | `Web.Debug.config` | Local debugging (IIS Express) |",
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
