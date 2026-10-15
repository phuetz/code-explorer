//! Stack facts come from declarations in the repository, never graph labels.
use crate::commands::doc_lang::tr;
use crate::trf;
use anyhow::Result;
use code_explorer_core::storage::text::read_text as read_declaration;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

pub(super) fn append_evidence(page: &Path, repo: &Path) -> Result<()> {
    let mut facts = BTreeSet::new();
    let mut configurations = BTreeSet::new();
    let mut unreadable = BTreeSet::new();
    let root = repo.canonicalize()?;
    for entry in ignore::WalkBuilder::new(repo)
        .hidden(false)
        .build()
        .flatten()
    {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(repo)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if relative.split('/').any(|p| {
            matches!(
                p,
                ".git" | ".codeexplorer" | "node_modules" | "target" | "obj" | "bin" | "_qa"
            )
        }) {
            continue;
        }
        if !path.canonicalize()?.starts_with(&root) {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".config")
            || name.starts_with("appsettings") && name.ends_with(".json")
            || name == "Dockerfile"
            || name.ends_with(".tf")
            || matches!(name, "pyproject.toml" | "Cargo.toml" | "package.json")
        {
            configurations.insert(relative.clone());
        }
        let content = if name.ends_with(".csproj")
            || name == "packages.config"
            || name.eq_ignore_ascii_case("web.config")
            || matches!(name, "package.json" | "pyproject.toml" | "Cargo.toml")
        {
            match read_declaration(path) {
                Ok(text) => Some(text),
                Err(error) => {
                    tracing::warn!(file = %relative, "Déclaration non vérifiée : lecture impossible ({:?})", error.kind());
                    unreadable.insert(relative.clone());
                    continue;
                }
            }
        } else {
            None
        };
        if name.ends_with(".csproj")
            || name == "packages.config"
            || name.eq_ignore_ascii_case("web.config")
        {
            let content = content.as_deref().unwrap_or("");
            let targets = regex::Regex::new(
                r"<(?P<tag>TargetFrameworks?|TargetFrameworkVersion)>\s*([^<]+)</[^>]+>",
            )?;
            for m in targets.captures_iter(&content) {
                let line = content[..m.get(0).unwrap().start()]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                facts.insert(format!(
                    "{}",
                    trf!(
                        "Cible déclarée : `{}` — `{}:L{}`",
                        "Declared target: `{}` — `{}:L{}`",
                        m[2].trim(),
                        relative,
                        line
                    )
                ));
            }
            let tags = regex::Regex::new(
                r"(?s)<PackageReference\b[^>]*?/>|<PackageReference\b[^>]*>.*?</PackageReference\s*>|<(?:Reference|package|add)\b[^>]*>",
            )?;
            let attrs = regex::Regex::new(r#"([\w]+)\s*=\s*["']([^"']*)["']"#)?;
            let child_version =
                regex::Regex::new(r"(?s)<Version\b[^>]*>\s*([^<]+?)\s*</Version\s*>")?;
            for tag in tags.find_iter(&content) {
                let values: std::collections::BTreeMap<_, _> = attrs
                    .captures_iter(
                        tag.as_str()
                            .split_once('>')
                            .map_or(tag.as_str(), |(opening, _)| opening),
                    )
                    .map(|m| (m[1].to_string(), m[2].to_string()))
                    .collect();
                let line = content[..tag.start()]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                if let Some(dep) = values
                    .get("Include")
                    .or_else(|| values.get("id"))
                    .filter(|_| !tag.as_str().starts_with("<add"))
                {
                    if tag.as_str().starts_with("<Reference") {
                        // Include carries assembly identity (including its Version=...),
                        // not a NuGet package version. Report that literal identity.
                        facts.insert(trf!(
                            "Référence d’assembly déclarée : `{}` — `{}:L{}`",
                            "Declared assembly reference: `{}` — `{}:L{}`",
                            dep,
                            relative,
                            line
                        ));
                    } else {
                        let child = child_version.captures(tag.as_str());
                        let version = values
                            .get("Version")
                            .or_else(|| values.get("version"))
                            .map(String::as_str)
                            .or_else(|| {
                                child
                                    .as_ref()
                                    .and_then(|m| m.get(1))
                                    .map(|m| m.as_str().trim())
                            })
                            .unwrap_or(tr("(version non précisée)", "(version unspecified)"));
                        facts.insert(trf!(
                            "Dépendance déclarée : `{}` {} — `{}:L{}`",
                            "Declared dependency: `{}` {} — `{}:L{}`",
                            dep,
                            version,
                            relative,
                            line
                        ));
                    }
                }
                if let Some(provider) = values.get("providerName") {
                    facts.insert(trf!(
                        "Fournisseur de données déclaré : `{}` — `{}:L{}`",
                        "Declared data provider: `{}` — `{}:L{}`",
                        provider,
                        relative,
                        line
                    ));
                }
            }
        } else if name == "package.json" {
            if let Ok(json) =
                serde_json::from_str::<serde_json::Value>(content.as_deref().unwrap_or(""))
            {
                for group in ["dependencies", "devDependencies"] {
                    if let Some(deps) = json[group].as_object() {
                        for (dep, version) in deps {
                            facts.insert(trf!(
                                "Dépendance {} déclarée : `{}` {} — `{}`",
                                "Declared {} dependency: `{}` {} — `{}`",
                                group,
                                dep,
                                version,
                                relative
                            ));
                        }
                    }
                }
            }
        } else if name == "pyproject.toml" || name == "Cargo.toml" {
            // Report literal declarations, without interpreting a dependency as a runtime/server requirement.
            let content = content.as_deref().unwrap_or("");
            let mut section = String::new();
            for (line, text) in content.lines().enumerate() {
                let trimmed = text.trim();
                if trimmed.starts_with('[') {
                    section = trimmed.to_string();
                }
                if (name == "pyproject.toml"
                    && (trimmed.starts_with("requires-python")
                        || section == "[project]" && trimmed.starts_with("name =")))
                    || (name == "Cargo.toml"
                        && (trimmed.starts_with("rust-version")
                            || section.ends_with("dependencies]") && trimmed.contains('=')))
                {
                    facts.insert(format!(
                        "{}",
                        trf!(
                            "Déclaration : `{}` — `{}:L{}`",
                            "Declaration: `{}` — `{}:L{}`",
                            trimmed.replace('`', ""),
                            relative,
                            line + 1
                        )
                    ));
                }
            }
        }
    }
    let mut file = std::fs::OpenOptions::new().append(true).open(page)?;
    if !facts.is_empty() {
        writeln!(
            file,
            "{}",
            tr(
                "\n## Déclarations techniques vérifiées\n",
                "\n## Verified technical declarations\n"
            )
        )?;
        for fact in facts {
            writeln!(file, "- {}", fact.replace('|', "\\|"))?;
        }
    }
    if !unreadable.is_empty() {
        writeln!(
            file,
            "{}",
            tr(
                "\n## Limites de vérification des déclarations\n",
                "\n## Declaration verification limits\n"
            )
        )?;
        for path in unreadable {
            writeln!(
                file,
                "{}",
                trf!(
                    "- `{}` : lecture impossible ; contenu et déclarations non vérifiés.",
                    "- `{}`: unreadable; content and declarations unverified.",
                    path
                )
            )?;
        }
    }
    if !configurations.is_empty() {
        writeln!(
            file,
            "{}",
            tr(
                "\n## Fichiers de configuration et de construction présents\n",
                "\n## Configuration and build files present\n"
            )
        )?;
        for path in configurations {
            writeln!(file, "- `{path}`")?;
        }
    }
    Ok(())
}
