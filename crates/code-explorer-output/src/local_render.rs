//! Local rendering engine shared by `generate pdf` and the DOCX export.
//!
//! Node + Playwright/Chromium render the pages; the Mermaid bundle is embedded
//! in this binary (pinned version, see `assets/mermaid/README.md`). Each run
//! works in a private temporary directory, and the browser scripts abort every
//! request that is not a local file: no diagram, page or asset leaves the
//! machine, and nothing is downloaded.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{bail, Context, Result};

/// Mermaid bundle (MIT), embedded so diagrams render without network access.
pub const MERMAID_JS: &str = crate::assets::MERMAID_JS;
/// Pinned Mermaid version, checked against the npm integrity hash on update.
pub const MERMAID_VERSION: &str = crate::assets::MERMAID_VERSION;
/// File name of the bundle next to the HTML page that loads it.
pub const MERMAID_FILE: &str = "mermaid.min.js";

/// Mermaid settings shared by the PDF and the DOCX images, so a diagram looks
/// the same in both deliverables.
pub const MERMAID_INIT_JS: &str = r#"window.mermaid.initialize({
        theme: 'base',
        startOnLoad: false,
        securityLevel: 'strict',
        themeVariables: {
          primaryColor: '#e0f2fe',
          primaryBorderColor: '#0284c7',
          primaryTextColor: '#0f172a',
          secondaryColor: '#ecfdf5',
          tertiaryColor: '#fff7ed',
          lineColor: '#64748b',
          fontFamily: 'Segoe UI, Arial, sans-serif'
        }
      });"#;

const RENDER_MERMAID_JS: &str = include_str!("render-mermaid.js");

/// A private working directory (mode 0700 on Unix), removed on drop.
///
/// Every generation gets its own directory, so two runs never share an
/// intermediate file and other users of the machine cannot read the client's
/// pages.
pub struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    pub fn new(prefix: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .with_context(|| format!("Cannot create work directory {}", path.display()))?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> Result<PathBuf> {
        let path = self.path.join(name);
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&path)?.write_all(contents.as_ref())?;
        Ok(path)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Write one of the embedded Node scripts into `work` and run it.
pub fn run_node_script(
    work: &WorkDir,
    name: &str,
    source: &str,
    args: &[&OsStr],
) -> Result<Output> {
    work.write("browser-runtime.cjs", include_str!("browser-runtime.cjs"))?;
    let script = work.write(name, source)?;
    let node = find_node()?;
    let mut cmd = Command::new(&node);
    cmd.arg(&script).args(args);
    configure_node_runtime(&mut cmd)?;
    cmd.output()
        .with_context(|| format!("Failed to run: {} {}", node, name))
}

/// Turn a failed Playwright run into an actionable message.
pub fn describe_playwright_failure(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("Socket path too long") {
        format!("Le chemin de socket Chromium est trop long. Définissez TMPDIR vers un répertoire plus court, puis réessayez. Erreur originale : {}", stderr.trim())
    } else if stderr.contains("Cannot find module 'playwright'") {
        format!(
            "Playwright absent. Dans le paquet Windows, exécutez install-export.cmd. Depuis les sources, définissez CODE_EXPLORER_EXPORT_RUNTIME sur le chemin absolu de export-runtime et PLAYWRIGHT_BROWSERS_PATH=<runtime>/browsers, puis exécutez :\n  npm ci --prefix export-runtime\n  npm exec --prefix export-runtime -- playwright install chromium\n\nOriginal error: {}",
            stderr.trim()
        )
    } else if stderr.contains("Executable doesn't exist") {
        format!(
            "Chromium absent pour cette version de Playwright. Relancez install-export.cmd dans le paquet. Depuis les sources, définissez PLAYWRIGHT_BROWSERS_PATH=<runtime>/browsers puis exécutez :\n  npm exec --prefix export-runtime -- playwright install chromium\n\nOriginal error: {}",
            stderr.trim()
        )
    } else if stderr.contains("browserType.launch") || stderr.contains("No usable sandbox") {
        format!("Chromium présent mais lancement refusé. Vérifiez les droits de la session, le bac à sable et la politique de sécurité avec l'administrateur ; aucune protection n'a été désactivée. Erreur originale : {}", stderr.trim())
    } else {
        format!(
            "Playwright failed (exit {}): {}",
            output.status,
            stderr.trim()
        )
    }
}

/// Render Mermaid sources to PNG images with a single browser launch.
///
/// Returns one entry per source, in order: `Some(png)` when the diagram was
/// rendered, `None` when Mermaid rejected it. An `Err` means the engine itself
/// is unavailable (no Node, no Playwright, no Chromium).
pub fn render_mermaid_pngs(sources: &[String]) -> Result<Vec<Option<Vec<u8>>>> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    eprintln!(
        ">> Rendering {} Mermaid diagram(s) locally (embedded Mermaid {}, offline)...",
        sources.len(),
        MERMAID_VERSION
    );
    let work = WorkDir::new("code-explorer-mermaid")?;
    work.write(MERMAID_FILE, MERMAID_JS)?;
    work.write("render.html", mermaid_render_page())?;
    work.write("diagrams.json", serde_json::to_vec(sources)?)?;

    let output = run_node_script(
        &work,
        "render-mermaid.js",
        RENDER_MERMAID_JS,
        &[work.path().as_os_str()],
    )?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !stdout.trim().is_empty() {
        eprintln!("   {}", stdout.trim());
    }
    if !output.status.success() {
        bail!("{}", describe_playwright_failure(&output));
    }

    Ok((0..sources.len())
        .map(|i| std::fs::read(work.path().join(format!("diagram-{i}.png"))).ok())
        .collect())
}

/// The page `render-mermaid.js` loads: the embedded bundle, the shared
/// settings and an empty stage that receives one diagram at a time.
fn mermaid_render_page() -> String {
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <meta charset="UTF-8">
  <script src="{MERMAID_FILE}"></script>
  <style>
    body {{ margin: 0; background: #ffffff; }}
    #stage {{ display: inline-block; padding: 16px; background: #ffffff; }}
  </style>
</head>
<body>
  <div id="stage"></div>
  <script>
      {MERMAID_INIT_JS}
      window.__codeExplorerMermaidReady = true;
  </script>
</body>
</html>"#
    )
}

pub fn find_node() -> Result<String> {
    // Try 'node' in PATH
    let check = if cfg!(windows) {
        Command::new("where").arg("node").output()
    } else {
        Command::new("which").arg("node").output()
    };

    match check {
        Ok(output) if output.status.success() => Ok("node".to_string()),
        _ => {
            // On Windows, try common paths
            if cfg!(windows) {
                let common_paths = [
                    r"C:\Program Files\nodejs\node.exe",
                    r"C:\Program Files (x86)\nodejs\node.exe",
                ];
                for path in &common_paths {
                    if Path::new(path).exists() {
                        return Ok(path.to_string());
                    }
                }
            }
            bail!(
                "Node.js not found. PDF generation and DOCX diagrams require Node.js.\n\
                 Install from: https://nodejs.org/\n\
                 Open a new terminal after installing Node.js, then run install-export.cmd from the Windows package."
            )
        }
    }
}

/// A packaged runtime is next to the executable. An explicit override must
/// be valid: silently falling back would hide an incomplete installation.
fn export_runtime() -> Result<Option<PathBuf>> {
    if let Some(path) = std::env::var_os("CODE_EXPLORER_EXPORT_RUNTIME") {
        let path = PathBuf::from(path);
        if !path.join("node_modules/playwright/package.json").is_file() {
            bail!("Runtime d'export incomplet : {}. Exécutez install-export.cmd dans le paquet, ou corrigez CODE_EXPLORER_EXPORT_RUNTIME (dossier contenant node_modules/playwright).", path.display());
        }
        return Ok(Some(path));
    }
    let path = std::env::current_exe()?
        .parent()
        .context("Executable has no parent")?
        .join("export-runtime");
    Ok(path.is_dir().then_some(path))
}

/// Configure PDF and DOCX identically. The package wins over global packages;
/// NODE_PATH remains supported for source builds. No download during export.
pub fn configure_node_runtime(cmd: &mut Command) -> Result<()> {
    let mut paths = Vec::new();
    let runtime = export_runtime()?;
    let packaged = runtime.is_some();
    if let Some(runtime) = runtime {
        if !runtime
            .join("node_modules/playwright/package.json")
            .is_file()
        {
            bail!(
                "Playwright absent du paquet : exécutez install-export.cmd dans {} avant l'export.",
                runtime.parent().unwrap_or(&runtime).display()
            );
        }
        paths.push(runtime.join("node_modules"));
        if std::env::var_os("PLAYWRIGHT_BROWSERS_PATH").is_none() {
            cmd.env("PLAYWRIGHT_BROWSERS_PATH", runtime.join("browsers"));
        }
    }
    if let Some(existing) = std::env::var_os("NODE_PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    if !packaged {
        if let Some(global) = find_global_node_modules() {
            paths.push(PathBuf::from(global));
        }
    }
    if !paths.is_empty() {
        cmd.env("NODE_PATH", std::env::join_paths(paths)?);
    }
    Ok(())
}

/// Discover the global node_modules directory for NODE_PATH.
fn find_global_node_modules() -> Option<String> {
    let npm_cmd = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let output = Command::new(npm_cmd).args(["root", "-g"]).output().ok()?;
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !path.is_empty() && Path::new(&path).exists() {
            return Some(path);
        }
    }
    None
}

pub fn render_many_mermaid(codes: &[String]) -> Result<Vec<Vec<u8>>> {
    render_mermaid_pngs(codes)?
        .into_iter()
        .enumerate()
        .map(|(i, png)| png.with_context(|| format!("Mermaid diagram {i} could not be rendered")))
        .collect()
}
pub fn render_mermaid_png(code: &str) -> Result<Vec<u8>> {
    Ok(render_many_mermaid(&[code.to_string()])?.remove(0))
}
pub fn document_time() -> chrono::DateTime<chrono::Utc> {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .unwrap_or_else(chrono::Utc::now)
}
pub fn document_date() -> String {
    if std::env::var_os("SOURCE_DATE_EPOCH").is_some() {
        document_time().format("%d/%m/%Y").to_string()
    } else {
        String::new()
    }
}
pub const BROWSER_RUNTIME_JS: &str = include_str!("browser-runtime.cjs");

pub use crate::assets::MERMAID_LICENSE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prerequisite_errors_distinguish_missing_browser_from_launch_denial() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        let failure = |message: &str| {
            describe_playwright_failure(&Output {
                status: std::process::ExitStatus::from_raw(1),
                stdout: Vec::new(),
                stderr: message.as_bytes().to_vec(),
            })
        };
        let socket = failure("browserType.launch: Socket path too long");
        assert!(socket.starts_with("Le chemin de socket Chromium est trop long"));
        assert!(socket.contains("TMPDIR"));
        assert!(!socket.contains("lancement refusé"));
        assert!(failure("Cannot find module 'playwright'").contains("install-export.cmd"));
        assert!(failure("browserType.launch: Executable doesn't exist").contains("Chromium absent"));
        let denied = failure("browserType.launch: Access denied");
        assert!(denied.contains("lancement refusé"));
        assert!(!denied.contains("Chromium absent"));
        assert!(!denied.contains("--no-sandbox"));
    }

    #[test]
    fn embedded_mermaid_is_the_pinned_bundle() {
        assert!(MERMAID_JS.len() > 1_000_000, "bundle looks truncated");
        assert!(
            MERMAID_JS.contains(&format!("\"{MERMAID_VERSION}\"")),
            "embedded bundle does not carry version {MERMAID_VERSION}"
        );
        // The bundle is loaded by a <script src>, never inlined, but keep it
        // safe to inline too.
        assert!(!MERMAID_JS.contains("</script"));
    }

    #[test]
    fn render_page_loads_only_the_local_bundle() {
        let page = mermaid_render_page();
        assert!(page.contains("<script src=\"mermaid.min.js\"></script>"));
        assert!(!page.contains("http://") && !page.contains("https://"));
        assert!(page.contains("securityLevel: 'strict'"));
    }

    #[test]
    fn work_dirs_are_private_and_removed() {
        let first = WorkDir::new("code-explorer-test").unwrap();
        let second = WorkDir::new("code-explorer-test").unwrap();
        assert_ne!(first.path(), second.path());
        let kept = first.path().to_path_buf();
        first.write("a.txt", "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        drop(first);
        assert!(!kept.exists());
    }
}
