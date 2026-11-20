//! Git analytics pages generator (hotspots, coupling, ownership).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;
use tracing::debug;

use code_explorer_git::types::{ChangeCoupling, FileHotspot, FileOwnership};

use super::utils::count_noun;
use crate::commands::doc_lang::tr;
use crate::trf;

/// Generate hotspots, coupling, and ownership pages using code-explorer-git.
/// Returns the number of pages successfully generated (0-3).
pub(super) fn generate_git_analytics_pages(
    docs_dir: &Path,
    repo_path: &Path,
    include_authors: bool,
) -> Result<usize> {
    let mut count = 0;

    // ── Hotspots ──
    match code_explorer_git::hotspots::analyze_hotspots(repo_path, 90) {
        Ok(mut hotspots) if !hotspots.is_empty() => {
            hotspots.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.path.cmp(&b.path))
            });
            std::fs::write(docs_dir.join("hotspots.md"), render_hotspots(&hotspots))?;
            println!(
                "  {} hotspots.md ({} fichiers)",
                "OK".green(),
                hotspots.len().min(20)
            );
            count += 1;
        }
        Ok(_) => {
            debug!("No hotspots found, skipping page");
        }
        Err(e) => {
            debug!("Could not analyze hotspots: {}", e);
        }
    }

    // ── Temporal Coupling ──
    match code_explorer_git::coupling::analyze_coupling(repo_path, 3, Some(180)) {
        Ok(mut couplings) if !couplings.is_empty() => {
            couplings.sort_by(|a, b| {
                b.coupling_strength
                    .total_cmp(&a.coupling_strength)
                    .then_with(|| a.file_a.cmp(&b.file_a))
                    .then_with(|| a.file_b.cmp(&b.file_b))
            });
            std::fs::write(docs_dir.join("coupling.md"), render_coupling(&couplings))?;
            println!(
                "  {} coupling.md ({} paires)",
                "OK".green(),
                couplings.len().min(20)
            );
            count += 1;
        }
        Ok(_) => {
            debug!("No coupling data found, skipping page");
        }
        Err(e) => {
            debug!("Could not analyze coupling: {}", e);
        }
    }

    // ── Code Ownership ──
    if !include_authors {
        return Ok(count);
    }
    match code_explorer_git::ownership::analyze_ownership(repo_path) {
        Ok(mut ownerships) if !ownerships.is_empty() => {
            for o in &mut ownerships {
                o.authors
                    .sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.name.cmp(&b.name)));
            }
            ownerships.sort_by(|a, b| a.path.cmp(&b.path));
            std::fs::write(docs_dir.join("ownership.md"), render_ownership(&ownerships))?;
            println!(
                "  {} ownership.md ({} fichiers)",
                "OK".green(),
                ownerships.len().min(20)
            );
            count += 1;
        }
        Ok(_) => {
            debug!("No ownership data found, skipping page");
        }
        Err(e) => {
            debug!("Could not analyze ownership: {}", e);
        }
    }

    if count > 0 {
        println!("{} Generated {} git analytics pages", "OK".green(), count);
    }

    Ok(count)
}

/// `hotspots.md`: the most frequently changed files.
fn render_hotspots(hotspots: &[FileHotspot]) -> String {
    let mut md = String::new();
    md.push_str(tr("# Points chauds du code\n", "# Code hotspots\n"));
    md.push_str("<!-- GNX:LEAD -->\n\n");
    md.push_str(tr(
        "> Fichiers les plus fréquemment modifiés ces 90 derniers jours.\n",
        "> Files changed most often over the last 90 days.\n",
    ));
    md.push_str(tr(
        "> Un point chaud signale un fichier qui change souvent — risque de régressions, dette technique ou logique métier centrale.\n\n",
        "> A hotspot flags a file that changes often — a sign of regression risk, technical debt or core business logic.\n\n",
    ));

    md.push_str(tr(
        "## Les 20 fichiers les plus modifiés\n\n",
        "## Top 20 most changed files\n\n",
    ));
    md.push_str(tr(
        "| # | Fichier | Commits | Lignes modifiées | Auteurs | Score |\n",
        "| # | File | Commits | Churn | Authors | Score |\n",
    ));
    md.push_str("|---|---------|---------|-------|---------|-------|\n");
    for (i, h) in hotspots.iter().take(20).enumerate() {
        let short_path = h.path.replace('\\', "/");
        let bar = "\u{2588}".repeat((h.score * 10.0) as usize);
        md.push_str(&format!(
            "| {} | `{}` | {} | +{}/-{} | {} | {} {:.0}% |\n",
            i + 1,
            short_path,
            h.commit_count,
            h.lines_added,
            h.lines_removed,
            h.author_count,
            bar,
            h.score * 100.0
        ));
    }
    md.push('\n');

    // Interpretation
    md.push_str(tr("## Interprétation\n\n", "## Interpretation\n\n"));
    let top3: Vec<_> = hotspots.iter().take(3).collect();
    if !top3.is_empty() {
        md.push_str(tr(
            "Les fichiers les plus modifiés sont :\n",
            "The hottest files are:\n",
        ));
        for h in &top3 {
            md.push_str(&format!(
                "- **`{}`** — {}, {}, {}\n",
                h.path.replace('\\', "/"),
                count_noun(
                    h.commit_count as usize,
                    "commit",
                    "commits",
                    "commit",
                    "commits"
                ),
                count_noun(
                    h.churn as usize,
                    "ligne modifiée",
                    "lignes modifiées",
                    "line of churn",
                    "lines of churn"
                ),
                count_noun(
                    h.author_count as usize,
                    "auteur",
                    "auteurs",
                    "author",
                    "authors"
                )
            ));
        }
        md.push('\n');
        md.push_str(tr(
            "> **Recommandation :** les fichiers dont le score dépasse 70 % et qui ont plus de 3 auteurs sont des candidats prioritaires à un remaniement ou à de meilleurs tests.\n",
            "> **Recommendation:** files with a score above 70% and more than 3 authors are priority candidates for refactoring or better tests.\n",
        ));
    }
    md.push('\n');
    md
}

/// `coupling.md`: pairs of files that change together.
fn render_coupling(couplings: &[ChangeCoupling]) -> String {
    let mut md = String::new();
    md.push_str(tr("# Couplage temporel\n", "# Temporal coupling\n"));
    md.push_str("<!-- GNX:LEAD -->\n\n");
    md.push_str(tr(
        "> Paires de fichiers qui changent toujours ensemble.\n",
        "> Pairs of files that always change together.\n",
    ));
    md.push_str(tr(
        "> Un couplage temporel élevé peut indiquer une dépendance implicite non visible dans le code.\n\n",
        "> High temporal coupling can reveal an implicit dependency that the code does not show.\n\n",
    ));

    md.push_str(tr(
        "## Paires les plus couplées\n\n",
        "## Most coupled pairs\n\n",
    ));
    md.push_str(tr(
        "| # | Fichier A | Fichier B | Commits partagés | Force |\n",
        "| # | File A | File B | Shared commits | Strength |\n",
    ));
    md.push_str("|---|-----------|-----------|-----------------|-------|\n");
    for (i, c) in couplings.iter().take(20).enumerate() {
        let bar = "\u{2588}".repeat((c.coupling_strength * 10.0) as usize);
        md.push_str(&format!(
            "| {} | `{}` | `{}` | {} | {} {:.0}% |\n",
            i + 1,
            c.file_a.replace('\\', "/"),
            c.file_b.replace('\\', "/"),
            c.shared_commits,
            bar,
            c.coupling_strength * 100.0
        ));
    }
    md.push('\n');

    md.push_str(tr("## Interprétation\n\n", "## Interpretation\n\n"));
    let strong: Vec<_> = couplings
        .iter()
        .filter(|c| c.coupling_strength > 0.7)
        .collect();
    if !strong.is_empty() {
        md.push_str(&if strong.len() == 1 {
            tr(
                "**1 paire fortement couplée** (> 70 %) détectée :\n\n",
                "**1 strongly coupled pair** (>70%) detected:\n\n",
            )
            .to_string()
        } else {
            trf!(
                "**{} paires fortement couplées** (> 70 %) détectées :\n\n",
                "**{} strongly coupled pairs** (>70%) detected:\n\n",
                strong.len()
            )
        });
        for c in strong.iter().take(5) {
            md.push_str(&format!(
                "- `{}` \u{2194} `{}` ({:.0}%)\n",
                c.file_a.replace('\\', "/"),
                c.file_b.replace('\\', "/"),
                c.coupling_strength * 100.0
            ));
        }
        md.push('\n');
        md.push_str(tr(
            "> **Recommandation :** un couplage supérieur à 70 % suggère que ces fichiers devraient peut-être être fusionnés, ou qu'une abstraction commune manque.\n",
            "> **Recommendation:** coupling above 70% suggests that these files should perhaps be merged, or that a common abstraction is missing.\n",
        ));
    } else {
        md.push_str(tr(
            "Aucune paire n'est couplée à plus de 70 %. La base de code a un couplage temporel raisonnable.\n",
            "No pair is coupled above 70%. The codebase has a reasonable temporal coupling.\n",
        ));
    }
    md.push('\n');
    md
}

/// `ownership.md`: who wrote what (only with `--include-authors`).
fn render_ownership(ownerships: &[FileOwnership]) -> String {
    let mut md = String::new();
    md.push_str(tr(
        "# Répartition des contributions\n",
        "# Code ownership\n",
    ));
    md.push_str("<!-- GNX:LEAD -->\n\n");
    md.push_str(tr(
        "> Répartition du code par auteur principal.\n",
        "> Code ownership by primary author.\n",
    ));
    md.push_str(tr(
        "> Les fichiers dont l'auteur principal détient moins de 50 % des contributions, ou qui ont beaucoup d'auteurs, n'ont pas de responsable clair.\n\n",
        "> Files with a low ownership (<50%) or many authors lack a clear owner.\n\n",
    ));

    // Group by primary author
    let mut by_author: BTreeMap<String, Vec<&FileOwnership>> = BTreeMap::new();
    for o in ownerships {
        by_author
            .entry(o.primary_author.clone())
            .or_default()
            .push(o);
    }

    md.push_str(tr("## Synthèse par auteur\n\n", "## Summary by author\n\n"));
    md.push_str(tr(
        "| Auteur | Fichiers principaux | Part moyenne |\n",
        "| Author | Files owned | Average ownership |\n",
    ));
    md.push_str("|--------|-------------------|-----------------|\n");
    let mut author_stats: Vec<_> = by_author
        .iter()
        .map(|(author, files)| {
            let avg_pct = files.iter().map(|f| f.ownership_pct).sum::<f64>() / files.len() as f64;
            (author.clone(), files.len(), avg_pct)
        })
        .collect();
    author_stats.sort_by_key(|b| std::cmp::Reverse(b.1));
    for (author, file_count, avg_pct) in &author_stats {
        md.push_str(&format!(
            "| {} | {} | {:.0}% |\n",
            author, file_count, avg_pct
        ));
    }
    md.push('\n');

    md.push_str(tr(
        "## Fichiers à risque (part de l'auteur principal < 50 %)\n\n",
        "## Files at risk (ownership < 50%)\n\n",
    ));
    let low_ownership: Vec<_> = ownerships
        .iter()
        .filter(|o| o.ownership_pct < 50.0)
        .collect();
    if low_ownership.is_empty() {
        md.push_str(tr(
            "Tous les fichiers ont un responsable clair (> 50 %). C'est une bonne pratique.\n",
            "Every file has a clear owner (>50%). This is good practice.\n",
        ));
    } else {
        md.push_str(tr(
            "| Fichier | Auteur principal | Part | Auteurs |\n",
            "| File | Primary author | Ownership | Authors |\n",
        ));
        md.push_str("|---------|-----------------|-----------|---------|\n");
        for o in low_ownership.iter().take(20) {
            md.push_str(&format!(
                "| `{}` | {} | {:.0}% | {} |\n",
                o.path.replace('\\', "/"),
                o.primary_author,
                o.ownership_pct,
                o.author_count
            ));
        }
        md.push('\n');
        md.push_str(&if low_ownership.len() == 1 {
            tr(
                "> **Recommandation :** ce fichier n'a pas de responsable clair. Désigner un responsable réduit le risque de régressions.\n",
                "> **Recommendation:** this file has no clear owner. Assigning one reduces the risk of regressions.\n",
            )
            .to_string()
        } else {
            trf!(
                "> **Recommandation :** ces {} fichiers n'ont pas de responsable clair. Désigner un responsable réduit le risque de régressions.\n",
                "> **Recommendation:** these {} files have no clear owner. Assigning one reduces the risk of regressions.\n",
                low_ownership.len()
            )
        });
    }
    md.push('\n');

    md.push_str(tr(
        "## Les 20 fichiers aux contributions les plus dispersées\n\n",
        "## Top 20 most distributed files\n\n",
    ));
    md.push_str(tr(
        "| # | Fichier | Auteurs | Auteur principal (part) |\n",
        "| # | File | Authors | Primary owner (share) |\n",
    ));
    md.push_str("|---|---------|---------|---------------------|\n");
    // Sorted by author_count desc (most distributed first)
    let mut sorted_own = ownerships.to_vec();
    sorted_own.sort_by_key(|b| std::cmp::Reverse(b.author_count));
    for (i, o) in sorted_own.iter().take(20).enumerate() {
        md.push_str(&format!(
            "| {} | `{}` | {} | {} ({:.0}%) |\n",
            i + 1,
            o.path.replace('\\', "/"),
            o.author_count,
            o.primary_author,
            o.ownership_pct
        ));
    }
    md.push('\n');
    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::doc_lang::{set, DocLang};

    fn hotspot(path: &str, score: f64) -> FileHotspot {
        FileHotspot {
            path: path.to_string(),
            commit_count: 1,
            lines_added: 10,
            lines_removed: 2,
            churn: 12,
            score,
            last_modified: "2026-10-01".to_string(),
            author_count: 1,
        }
    }

    fn coupling(strength: f64) -> ChangeCoupling {
        ChangeCoupling {
            file_a: "src/a.cs".to_string(),
            file_b: "src/b.cs".to_string(),
            shared_commits: 4,
            coupling_strength: strength,
        }
    }

    fn ownership(pct: f64) -> FileOwnership {
        FileOwnership {
            path: "src/a.cs".to_string(),
            primary_author: "Ada".to_string(),
            ownership_pct: pct,
            author_count: 3,
            authors: Vec::new(),
        }
    }

    #[test]
    fn analytics_pages_are_french_by_default() {
        let page = render_hotspots(&[hotspot("src/a.cs", 0.9)]);
        assert!(page.starts_with("# Points chauds du code\n"));
        assert!(page.contains("- **`src/a.cs`** — 1 commit, 12 lignes modifiées, 1 auteur"));
        assert!(render_coupling(&[coupling(0.8)])
            .contains("**1 paire fortement couplée** (> 70 %) détectée :"));
        assert!(
            render_ownership(&[ownership(40.0)]).starts_with("# Répartition des contributions\n")
        );
    }

    #[test]
    fn analytics_pages_are_entirely_english_with_lang_en() {
        let _en = set(DocLang::En);
        let pages = [
            render_hotspots(&[hotspot("src/a.cs", 0.9), hotspot("src/b.cs", 0.5)]),
            render_coupling(&[coupling(0.8), coupling(0.9)]),
            render_coupling(&[coupling(0.2)]),
            render_ownership(&[ownership(40.0), ownership(60.0)]),
            render_ownership(&[ownership(80.0)]),
        ];
        for expected in [
            "# Code hotspots",
            "| # | File | Commits | Churn | Authors | Score |",
            "- **`src/a.cs`** — 1 commit, 12 lines of churn, 1 author",
            "**Recommendation:** files with a score above 70%",
        ] {
            assert!(
                pages[0].contains(expected),
                "missing {expected:?} in:\n{}",
                pages[0]
            );
        }
        assert!(pages[1].contains("# Temporal coupling"));
        assert!(pages[1].contains("**2 strongly coupled pairs** (>70%) detected:"));
        assert!(pages[2].contains("No pair is coupled above 70%."));
        assert!(pages[3].contains("# Code ownership"));
        assert!(pages[3].contains("| File | Primary author | Ownership | Authors |"));
        assert!(pages[3].contains("this file has no clear owner"));
        assert!(pages[4].contains("Every file has a clear owner (>50%)."));
        for page in &pages {
            for french in [
                "Fichier",
                "fichier",
                "Auteur",
                "auteur",
                "Interprétation",
                "Recommandation",
                "Couplage",
                "Paires",
                "Part ",
                "ligne",
                "Aucune",
            ] {
                assert!(!page.contains(french), "French {french:?} in:\n{page}");
            }
        }
    }
}
