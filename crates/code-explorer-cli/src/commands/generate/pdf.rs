//! PDF generation: Markdown → self-contained HTML → PDF via Playwright/Chromium.
//!
//! Two modes:
//! - **Standalone** (`--input`): reads Markdown file(s) directly, no knowledge graph needed.
//! - **Knowledge graph**: reads docs from `.codeexplorer/docs/`, same pipeline as `generate docx`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use code_explorer_core::documentation_dir::DocumentationDir;
use colored::Colorize;
use tracing::info;

use super::markdown::{html_escape, markdown_to_html};
use crate::commands::doc_lang::{self, tr};

// ─── Embedded print-pdf.js ────────────────────────────────────────────────
const PRINT_PDF_JS: &str = include_str!("print-pdf.js");

// ─── Public entry points ──────────────────────────────────────────────────

/// Generate PDF from knowledge graph docs (same flow as docx).
pub(super) fn generate_pdf_from_docs(
    docs_dir: &Path,
    output_path: &Path,
    project_name: &str,
) -> Result<()> {
    let mut md_files = collect_md_from_docs_dir(docs_dir)?;
    for (_, _, content) in &mut md_files {
        *content = code_explorer_output::docx::without_page_navigation(content).to_string();
    }
    if md_files.is_empty() {
        bail!("No Markdown files found in {}", docs_dir.display());
    }

    let metadata = PdfMetadata::documentation(
        project_name.to_string(),
        tr(
            "Documentation technique et fonctionnelle",
            "Technical and Functional Documentation",
        )
        .to_string(),
        String::new(),
        chrono_date(),
        String::new(),
    );

    generate_pdf(&md_files, output_path, &metadata)
}

/// Read standalone Markdown input while allowing host ancestor links (e.g.
/// macOS `/var -> /private/var`, `/tmp -> /private/tmp`), without ever
/// following a link at the target itself or inside an input directory.
fn collect_standalone_input(input_path: &Path) -> Result<Vec<(String, String, String)>> {
    if let Some(filename) = input_path.file_name() {
        let parent = input_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .with_context(|| format!("Cannot access input {}", input_path.display()))?;
        let candidate = parent.join(filename);
        let meta = std::fs::symlink_metadata(&candidate)
            .with_context(|| format!("Cannot access input {}", input_path.display()))?;
        if meta.file_type().is_symlink() {
            bail!(
                "Refusing missing, linked or non-regular input {}",
                input_path.display()
            );
        }
        if meta.is_dir() {
            return collect_md_from_directory(&candidate);
        }
        let docs = DocumentationDir::open(&parent)?;
        let content = docs.read_text(Path::new(filename))?.with_context(|| {
            format!(
                "Refusing missing, linked or non-regular input {}",
                input_path.display()
            )
        })?;
        let name = input_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        return Ok(vec![(name, input_path.display().to_string(), content)]);
    }
    let dir = input_path
        .canonicalize()
        .with_context(|| format!("Cannot access input {}", input_path.display()))?;
    collect_md_from_directory(&dir)
}

/// Generate PDF from a standalone Markdown file or directory.
pub(super) fn generate_pdf_from_input(input_path: &Path, output_path: &Path) -> Result<()> {
    let md_files = collect_standalone_input(input_path)?;

    if md_files.is_empty() {
        bail!("No Markdown files found at {}", input_path.display());
    }

    // Extract metadata from the first document
    let metadata = extract_metadata(&sanitize_pdf_markdown(&md_files[0].2));

    generate_pdf(&md_files, output_path, &metadata)
}

// ─── Standalone documents (audit report) ──────────────────────────────────

/// Cover data of a standalone document.
pub(crate) struct StandaloneDoc<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub version: &'a str,
    pub date: &'a str,
    pub author: &'a str,
    /// Small label above the title on the cover.
    pub brand: &'a str,
    /// Stylesheet appended after the corporate one.
    pub extra_css: &'a str,
}

/// Markdown → ONE self-contained, printable HTML file: cover page, table of
/// contents, the corporate print stylesheet, no external resource and no
/// script (mermaid is not loaded).
pub(crate) fn render_standalone_html(md: &str, doc: &StandaloneDoc<'_>) -> String {
    let metadata = PdfMetadata {
        title: doc.title.to_string(),
        subtitle: doc.subtitle.to_string(),
        version: doc.version.to_string(),
        date: doc.date.to_string(),
        author: doc.author.to_string(),
        brand: doc.brand.to_string(),
        diagrams: false,
        extra_css: doc.extra_css.to_string(),
    };
    let body = markdown_to_html(&sanitize_pdf_markdown(md));
    let mut counter = 0u32;
    let (body, toc_entries) = inject_heading_ids_and_collect(&body, &mut counter);
    build_full_html(&metadata, &build_toc_html(&toc_entries), &body)
}

/// Print a standalone HTML document to PDF with the same Playwright/Chromium
/// pipeline as `generate pdf`.
pub(crate) fn print_html_to_pdf(html: &str, output_path: &Path) -> Result<()> {
    // print-pdf.js waits for a mermaid-ready flag; a document without
    // diagrams sets it itself so the wait is not spent.
    let ready = "<script>window.__codeExplorerMermaidReady = true;</script>\n</body>";
    let printable = html.replacen("</body>", ready, 1);
    let work_dir = private_work_dir()?;
    let html_path = work_dir.join("audit.html");
    write_private_temp(&html_path, printable.as_bytes())?;
    run_playwright(&html_path, output_path)
}

// ─── Core pipeline ────────────────────────────────────────────────────────

struct PdfMetadata {
    title: String,
    subtitle: String,
    version: String,
    date: String,
    author: String,
    /// Small label above the title on the cover ("DOCUMENTATION", "AUDIT"…).
    brand: String,
    /// Load local mermaid and bootstrap. Off for documents that must not
    /// fetch anything, like the audit report.
    diagrams: bool,
    /// Extra stylesheet appended after the corporate one.
    extra_css: String,
}

impl PdfMetadata {
    fn documentation(
        title: String,
        subtitle: String,
        version: String,
        date: String,
        author: String,
    ) -> Self {
        Self {
            title,
            subtitle,
            version,
            date,
            author,
            brand: "DOCUMENTATION".to_string(),
            diagrams: true,
            extra_css: String::new(),
        }
    }
}

/// Main pipeline: Markdown files → HTML → Playwright → PDF.
fn generate_pdf(
    md_files: &[(String, String, String)], // (name, path, content)
    output_path: &Path,
    metadata: &PdfMetadata,
) -> Result<()> {
    println!(
        "{} Generating PDF from {} document(s)...",
        ">>".blue(),
        md_files.len()
    );

    // Step 1: Convert each markdown to HTML body fragments
    let mut body_sections = Vec::new();
    for (name, _path, content) in md_files {
        let sanitized = sanitize_pdf_markdown(content);
        let section_html = markdown_to_html(&sanitized);
        body_sections.push((name.clone(), section_html));
    }

    // Step 2: Build TOC and inject heading IDs
    let mut full_body = String::new();
    let mut toc_entries: Vec<TocEntry> = Vec::new();
    let mut heading_counter: u32 = 0;

    for (_name, section_html) in &body_sections {
        let (processed, entries) =
            inject_heading_ids_and_collect(section_html, &mut heading_counter);
        toc_entries.extend(entries);
        full_body.push_str(&processed);
    }

    // Step 3: Build the complete HTML document
    let toc_html = build_toc_html(&toc_entries);
    let mut html = build_full_html(metadata, &toc_html, &full_body);
    if metadata.diagrams {
        let script = local_mermaid_script()?;
        html = html.replacen(LOCAL_MERMAID_MARKER, &script, 1);
    }

    // Step 4: Write HTML to temp file
    let work_dir = private_work_dir()?;
    let html_path = work_dir.join("code-explorer-pdf-temp.html");
    write_private_temp(&html_path, html.as_bytes())?;

    info!("Wrote intermediate HTML to {}", html_path.display());

    // Step 5: Run Playwright to convert HTML → PDF
    let result = run_playwright(&html_path, output_path);

    result?;

    let file_size = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    let size_str = if file_size > 1_048_576 {
        format!("{:.1} Mo", file_size as f64 / 1_048_576.0)
    } else {
        format!("{} Ko", file_size / 1024)
    };

    println!(
        "{} Generated PDF: {} ({})",
        "OK".green(),
        output_path.display(),
        size_str
    );

    Ok(())
}

// ─── Markdown collection ──────────────────────────────────────────────────

/// Collect .md files from a directory, sorted by filename.
fn collect_md_from_directory(dir: &Path) -> Result<Vec<(String, String, String)>> {
    collect_directory(&DocumentationDir::open(dir)?, dir)
}

fn collect_directory(
    docs: &DocumentationDir,
    display: &Path,
) -> Result<Vec<(String, String, String)>> {
    let mut files = Vec::new();
    for filename in docs.names(Path::new("."))? {
        let path = Path::new(&filename);
        if path.extension().is_some_and(|ext| ext == "md") {
            if let Some(content) = docs.read_text(path)? {
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("doc")
                    .to_string();
                files.push((name, display.join(path).display().to_string(), content));
            }
        }
    }
    Ok(files)
}

/// One retained root for both the index and every page it names. An untrusted
/// index never gets to replace the root with an absolute or parent path.
fn collect_md_from_docs_dir(docs_dir: &Path) -> Result<Vec<(String, String, String)>> {
    let docs = DocumentationDir::open(docs_dir)?;
    if let Some(index_content) = docs.read_text(Path::new("_index.json"))? {
        let index: serde_json::Value = serde_json::from_str(&index_content)?;
        let mut files = Vec::new();
        if let Some(pages) = index.get("pages").and_then(|p| p.as_array()) {
            collect_pages_recursive(&docs, docs_dir, pages, &mut files)?;
        }
        if !files.is_empty() {
            return Ok(files);
        }
    }
    collect_directory(&docs, docs_dir)
}

fn collect_pages_recursive(
    docs: &DocumentationDir,
    display: &Path,
    pages: &[serde_json::Value],
    out: &mut Vec<(String, String, String)>,
) -> Result<()> {
    for page in pages {
        if let Some(path_str) = page.get("path").and_then(|p| p.as_str()) {
            let path = Path::new(path_str);
            if path.extension().is_some_and(|ext| ext == "md") {
                if let Some(content) = docs.read_text(path)? {
                    let id = page
                        .get("id")
                        .and_then(|i| i.as_str())
                        .unwrap_or(path_str)
                        .to_string();
                    out.push((id, display.join(path).display().to_string(), content));
                }
            }
        }
        if let Some(children) = page.get("children").and_then(|c| c.as_array()) {
            collect_pages_recursive(docs, display, children, out)?;
        }
    }
    Ok(())
}

// ─── Metadata extraction ──────────────────────────────────────────────────

fn extract_metadata(content: &str) -> PdfMetadata {
    let mut title = String::new();
    let mut subtitle = String::new();
    let mut version = String::new();
    let mut date = chrono_date();
    let mut author = String::new();
    let mut found_first_h1 = false;

    for line in content.lines().take(50) {
        let trimmed = line.trim();

        // Extract titles from # headings
        if let Some(rest) = trimmed.strip_prefix("# ") {
            if !found_first_h1 {
                title = rest.trim().to_string();
                found_first_h1 = true;
            } else if subtitle.is_empty() {
                subtitle = rest.trim().to_string();
            }
            continue;
        }

        // Extract metadata from cartouche table rows: | **Key** | Value |
        if trimmed.starts_with('|') && trimmed.contains("**") {
            let lower = trimmed.to_lowercase();
            let value = extract_table_value(trimmed);
            if lower.contains("version") && version.is_empty() {
                version = value;
            } else if lower.contains("date") {
                date = value;
            } else if lower.contains("auteur") || lower.contains("author") {
                author = value;
            }
        }
    }

    if title.is_empty() {
        title = tr("Document", "Document").to_string();
    }

    PdfMetadata::documentation(title, subtitle, version, date, author)
}

/// Extract the value cell from a table row like `| **Key** | Value |`.
fn extract_table_value(row: &str) -> String {
    let cells: Vec<&str> = row.split('|').collect();
    if cells.len() >= 3 {
        // cells[0] is empty (before first |), cells[1] is key, cells[2] is value
        cells[2]
            .trim()
            .trim_start_matches("**")
            .trim_end_matches("**")
            .trim()
            .to_string()
    } else {
        String::new()
    }
}

fn sanitize_pdf_markdown(content: &str) -> String {
    content.replace(['\u{200B}', '\u{200C}', '\u{200D}', '\u{FE0F}'], "")
}

fn chrono_date() -> String {
    crate::commands::local_render::document_date()
}

// ─── Heading IDs and TOC ──────────────────────────────────────────────────

struct TocEntry {
    level: u8,
    id: String,
    text: String,
}

/// Inject `id` attributes on heading tags and collect TOC entries.
fn inject_heading_ids_and_collect(html: &str, counter: &mut u32) -> (String, Vec<TocEntry>) {
    let mut result = String::with_capacity(html.len() + 1024);
    let mut entries = Vec::new();

    for line in html.lines() {
        let trimmed = line.trim();
        if let Some((level, tag_end)) = detect_heading(trimmed) {
            *counter += 1;
            let inner = extract_heading_text(trimmed, tag_end);
            let slug = slugify(&inner, *counter);
            entries.push(TocEntry {
                level,
                id: slug.clone(),
                text: strip_html_inline(&inner),
            });
            // Replace <hN> with <hN id="slug">
            let old_open = format!("<h{}>", level);
            let new_open = format!("<h{} id=\"{}\">", level, html_escape(&slug));
            let new_line = trimmed.replacen(&old_open, &new_open, 1);
            result.push_str(&new_line);
            result.push('\n');
        } else {
            result.push_str(line);
            result.push('\n');
        }
    }

    (result, entries)
}

fn detect_heading(line: &str) -> Option<(u8, &str)> {
    if line.starts_with("<h1>") {
        Some((1, "</h1>"))
    } else if line.starts_with("<h2>") {
        Some((2, "</h2>"))
    } else if line.starts_with("<h3>") {
        Some((3, "</h3>"))
    } else if line.starts_with("<h4>") {
        Some((4, "</h4>"))
    } else {
        None
    }
}

fn extract_heading_text(line: &str, close_tag: &str) -> String {
    if let Some(start) = line.find('>') {
        if let Some(end) = line.rfind(close_tag) {
            return line[start + 1..end].to_string();
        }
    }
    String::new()
}

fn strip_html_inline(s: &str) -> String {
    let mut out = String::new();
    let mut inside_tag = false;
    for c in s.chars() {
        if c == '<' {
            inside_tag = true;
        } else if c == '>' {
            inside_tag = false;
        } else if !inside_tag {
            out.push(c);
        }
    }
    // Unescape basic HTML entities
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
}

fn slugify(text: &str, counter: u32) -> String {
    let base: String = strip_html_inline(text)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else if c == ' ' {
                '-'
            } else {
                // Map accented chars
                match c {
                    'é' | 'è' | 'ê' | 'ë' => 'e',
                    'à' | 'â' | 'ä' => 'a',
                    'ù' | 'û' | 'ü' => 'u',
                    'î' | 'ï' => 'i',
                    'ô' | 'ö' => 'o',
                    'ç' => 'c',
                    _ => '-',
                }
            }
        })
        .collect();
    // Collapse multiple dashes and trim
    let collapsed: String = base
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if collapsed.is_empty() {
        format!("heading-{}", counter)
    } else {
        format!("{}-{}", collapsed, counter)
    }
}

fn build_toc_html(entries: &[TocEntry]) -> String {
    let mut html = format!(
        "<nav class=\"toc\">\n<h2>{}</h2>\n<ul>\n",
        tr("TABLE DES MATI\u{00C8}RES", "TABLE OF CONTENTS")
    );
    for entry in entries {
        // Only include h1, h2, h3 in TOC (not h4 — too deep)
        if entry.level > 3 {
            continue;
        }
        let indent = match entry.level {
            1 => "",
            2 => "  ",
            3 => "    ",
            _ => "      ",
        };
        let class = format!("toc-h{}", entry.level);
        html.push_str(&format!(
            "{}<li class=\"{}\"><a href=\"#{}\">{}</a></li>\n",
            indent,
            class,
            html_escape(&entry.id),
            html_escape(&entry.text)
        ));
    }
    html.push_str("</ul>\n</nav>\n");
    html
}

// ─── HTML template ────────────────────────────────────────────────────────

fn build_full_html(metadata: &PdfMetadata, toc_html: &str, body_html: &str) -> String {
    let diagrams = metadata.diagrams
        && (body_html.contains("language-mermaid") || body_html.contains("language-mmd"));
    // Only the generator's rendering scripts are allowed in printable content.
    let script_re =
        regex::Regex::new(r"(?is)<script\b[^>]*>.*?</script\s*>").expect("script filter");
    let body_html = script_re.replace_all(body_html, "");
    let version_line = if metadata.version.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"cover-meta\">Version {} | {}</div>",
            html_escape(&metadata.version),
            html_escape(&metadata.date)
        )
    };

    let author_line = if metadata.author.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"cover-author\">{}</div>",
            html_escape(&metadata.author)
        )
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{lang}">
<head>
  <meta charset="UTF-8">
  <title>{title}</title>
  {mermaid_script}
  <style>
{css}
{extra_css}
  </style>
</head>
<body data-document-profile="technical-book">

  <!-- Cover page -->
  <div class="cover-page">
    <div class="cover-brand">{brand}</div>
    <div class="cover-title">{title}</div>
    <div class="cover-subtitle">{subtitle}</div>
    {version_line}
    {author_line}
    <div class="cover-footer">{generated_by}</div>
  </div>

  <!-- Table of contents -->
  {toc_html}

  <!-- Document body -->
  <div class="document-body">
    {body_html}
  </div>

  {mermaid_bootstrap}
</body>
</html>"#,
        lang = doc_lang::current().code(),
        generated_by = html_escape(tr("Généré par Code Explorer", "Generated by Code Explorer")),
        title = html_escape(&metadata.title),
        subtitle = html_escape(&metadata.subtitle),
        css = CSS_CORPORATE.replace(
            "/*__MERMAID_ERROR_TEXT__*/",
            &serde_json::to_string(tr(
                "Diagramme Mermaid non rendu dans cet environnement. Source ci-dessous.",
                "Mermaid diagram not rendered in this environment. Source below.",
            ))
            .unwrap_or_default(),
        ),
        version_line = version_line,
        author_line = author_line,
        toc_html = toc_html,
        body_html = body_html,
        brand = html_escape(&metadata.brand),
        extra_css = metadata.extra_css,
        mermaid_script = if diagrams { LOCAL_MERMAID_MARKER } else { "" },
        mermaid_bootstrap = if diagrams {
            format!(
                "<script>\n{}\n  </script>",
                MERMAID_BOOTSTRAP_JS
                    .replace(
                        "/*__MERMAID_INIT__*/",
                        crate::commands::render_engine::MERMAID_INIT_JS
                    )
                    .replace("/*__MERMAID_LABELS__*/", &mermaid_labels_json())
            )
        } else {
            String::new()
        },
    )
}

const CSS_CORPORATE: &str = r#"
    /* ─── Page geometry ─────────────────────────────────────── */
    @page {
      size: A4;
      margin: 2.5cm 2cm 2.5cm 2.5cm;
    }
    @page :first {
      margin: 0;
    }

    /* ─── Base typography ───────────────────────────────────── */
    * {
      box-sizing: border-box;
      -webkit-print-color-adjust: exact;
      print-color-adjust: exact;
    }

    body {
      font-family: 'Segoe UI', Calibri, 'Helvetica Neue', Arial, sans-serif;
      font-size: 10.5pt;
      line-height: 1.55;
      color: #1a1a1a;
      margin: 0;
      padding: 0;
    }

    /* ─── Cover page ────────────────────────────────────────── */
    .cover-page {
      height: 100vh;
      display: flex;
      flex-direction: column;
      justify-content: center;
      align-items: center;
      text-align: center;
      background: linear-gradient(180deg, #003366 0%, #004488 60%, #0055aa 100%);
      color: white;
      padding: 4cm 3cm;
      page-break-after: always;
    }
    .cover-brand {
      font-size: 11pt;
      letter-spacing: 6px;
      text-transform: uppercase;
      opacity: 0.7;
      margin-bottom: 2cm;
    }
    .cover-title {
      font-size: 28pt;
      font-weight: 700;
      line-height: 1.2;
      margin-bottom: 0.8cm;
    }
    .cover-subtitle {
      font-size: 14pt;
      font-weight: 300;
      opacity: 0.85;
      margin-bottom: 1.5cm;
    }
    .cover-meta {
      font-size: 10pt;
      opacity: 0.7;
      margin-bottom: 0.3cm;
    }
    .cover-author {
      font-size: 10pt;
      opacity: 0.7;
      margin-bottom: 1cm;
    }
    .cover-footer {
      position: absolute;
      bottom: 2cm;
      font-size: 8pt;
      opacity: 0.4;
    }

    /* ─── Table of contents ─────────────────────────────────── */
    .toc {
      page-break-after: always;
      padding: 1cm 0;
    }
    .toc h2 {
      color: #003366;
      font-size: 18pt;
      border-bottom: 3px solid #003366;
      padding-bottom: 8px;
      margin-bottom: 16px;
    }
    .toc ul {
      list-style: none;
      padding-left: 0;
    }
    .toc li {
      padding: 3px 0;
      border-bottom: 1px dotted #ddd;
    }
    .toc li a {
      color: #003366;
      text-decoration: none;
    }
    .toc li a:hover {
      text-decoration: underline;
    }
    .toc .toc-h1 {
      font-size: 11pt;
      font-weight: 700;
      margin-top: 8px;
    }
    .toc .toc-h2 {
      font-size: 10pt;
      padding-left: 20px;
    }
    .toc .toc-h3 {
      font-size: 9pt;
      padding-left: 40px;
      color: #555;
    }

    /* ─── Headings ──────────────────────────────────────────── */
    h1 {
      font-size: 20pt;
      color: #003366;
      border-bottom: 2px solid #003366;
      padding-bottom: 6px;
      margin-top: 24px;
      margin-bottom: 16px;
      page-break-before: always;
    }
    /* First h1 in body should not force page break (already after TOC) */
    .document-body > h1:first-child {
      page-break-before: avoid;
    }

    h2 {
      font-size: 15pt;
      color: #004488;
      border-bottom: 1px solid #ccc;
      padding-bottom: 4px;
      margin-top: 20px;
      margin-bottom: 12px;
    }

    h2, h3, h4 {
      break-after: avoid;
      page-break-after: avoid;
    }

    h3 {
      font-size: 12pt;
      color: #2a5a8a;
      margin-top: 16px;
      margin-bottom: 10px;
    }

    h4 {
      font-size: 10.5pt;
      color: #3a6a9a;
      font-weight: 600;
      margin-top: 12px;
      margin-bottom: 8px;
    }

    /* ─── Tables ────────────────────────────────────────────── */
    table {
      border-collapse: collapse;
      width: 100%;
      margin: 12px 0;
      font-size: 9.5pt;
      page-break-inside: auto;
    }
    th {
      background: #003366;
      color: white;
      font-weight: 600;
      padding: 7px 7px;
      text-align: left;
      border: 1px solid #002244;
    }
    td {
      padding: 5px 7px;
      border: 1px solid #ccc;
      vertical-align: top;
    }
    tr:nth-child(even) td {
      background: #f5f8fc;
    }
    tr:hover td {
      background: #eef3f9;
    }

    /* ─── Blockquotes (Acme citations) ──────────────────────── */
    blockquote {
      border-left: 4px solid #003366;
      background: #f0f4f8;
      margin: 12px 0;
      padding: 10px 16px;
      font-style: italic;
      color: #333;
      page-break-inside: avoid;
    }
    blockquote + blockquote {
      margin-top: -4px;
    }

    /* ─── Code blocks ───────────────────────────────────────── */
    pre {
      background: #f8f8f8;
      border: 1px solid #e0e0e0;
      border-left: 3px solid #003366;
      padding: 12px 16px;
      border-radius: 3px;
      overflow-x: auto;
      font-size: 9pt;
      line-height: 1.45;
      overflow-wrap: anywhere;
      page-break-inside: auto;
      white-space: pre-wrap;
      word-break: break-word;
    }
    code {
      font-family: 'Cascadia Code', 'Consolas', 'Courier New', monospace;
      font-size: 9pt;
    }
    p code, li code, td code {
      background: #f0f0f0;
      padding: 1px 4px;
      border-radius: 2px;
      font-size: 9pt;
    }
    /* Long paths wrap inside their cell (preferably after a `/`, see
       `<wbr>` in markdown.rs) instead of pushing the table past the right
       margin, where print clips them. */
    td code {
      font-size: 8.5pt;
      overflow-wrap: anywhere;
    }

    /* ─── Mermaid diagrams ──────────────────────────────────── */
    .mermaid,
    .mermaid-figure {
      page-break-inside: avoid;
      break-inside: avoid;
    }
    .mermaid-figure {
      margin: 1.5em 0;
    }
    .mermaid {
      text-align: center;
      padding: 16px;
      background: #fafbfc;
      border: 1px solid #e8e8e8;
      border-radius: 4px;
    }
    /* A diagram taller than the printable area is scaled down on its own so
       its figure stays on one page, instead of being cut across pages. */
    .mermaid svg {
      height: auto;
      max-height: 20cm;
    }
    .mermaid-caption {
      color: #0f766e;
      font-size: 8.5pt;
      font-weight: 700;
      margin-bottom: 6px;
      text-transform: uppercase;
    }
    .mermaid-source {
      margin-top: 8px;
    }
    .mermaid-source summary {
      color: #7a4a00;
      cursor: pointer;
      font-size: 8.5pt;
      font-weight: 700;
    }
    .mermaid-source pre {
      background: #fff8e6;
      border-left-color: #ff9800;
      margin-top: 6px;
    }
    .mermaid-error .mermaid {
      border-color: #ffb74d;
      color: #7a4a00;
      font-size: 9pt;
      min-height: 32px;
    }
    .mermaid-error .mermaid::before {
      content: /*__MERMAID_ERROR_TEXT__*/;
    }

    /* ─── Lists ─────────────────────────────────────────────── */
    ul, ol {
      margin: 8px 0;
      padding-left: 24px;
    }
    li {
      break-inside: avoid;
      margin-bottom: 3px;
    }

    img {
      break-inside: avoid;
      max-width: 100%;
    }

    /* ─── Horizontal rules ──────────────────────────────────── */
    hr {
      border: none;
      border-top: 1px solid #ddd;
      margin: 16px 0;
    }

    /* ─── Paragraphs ────────────────────────────────────────── */
    p {
      margin: 6px 0;
      text-align: justify;
    }

    /* ─── Links ─────────────────────────────────────────────── */
    a {
      color: #003366;
      text-decoration: none;
    }

    /* ─── Callouts ──────────────────────────────────────────── */
    .callout {
      border-left: 4px solid #666;
      background: #f8f8f8;
      padding: 10px 16px;
      margin: 12px 0;
      border-radius: 0 4px 4px 0;
      page-break-inside: avoid;
    }
    .callout-note { border-left-color: #2196F3; background: #e8f4fd; }
    .callout-tip { border-left-color: #4CAF50; background: #e8f5e9; }
    .callout-warning { border-left-color: #FF9800; background: #fff3e0; }
    .callout-danger { border-left-color: #f44336; background: #fce8e6; }
    .callout-title { font-weight: 700; margin-bottom: 4px; }

    /* ─── Technical book profile ───────────────────────────── */
    body[data-document-profile="technical-book"] .document-body {
      counter-reset: figure;
    }
    body[data-document-profile="technical-book"] h1 + p,
    body[data-document-profile="technical-book"] h2 + p {
      color: #334155;
      font-size: 11pt;
      line-height: 1.65;
    }
    .document-quality,
    .quality-panel {
      background: #f8fafc;
      border: 1px solid #cbd5e1;
      border-left: 5px solid #0f766e;
      border-radius: 6px;
      margin: 16px 0;
      padding: 12px 16px;
      page-break-inside: avoid;
    }
    figure {
      margin: 16px 0;
      page-break-inside: avoid;
    }
    figcaption {
      color: #64748b;
      font-size: 8.5pt;
      font-style: italic;
      margin-top: 6px;
      text-align: center;
    }
    .chapter-kicker {
      color: #0f766e;
      font-size: 8pt;
      font-weight: 800;
      letter-spacing: .08em;
      text-transform: uppercase;
    }

    /* ─── Print tweaks ──────────────────────────────────────── */
    @media print {
      body { -webkit-print-color-adjust: exact; print-color-adjust: exact; }
      .cover-page { break-after: page; }
      .toc { break-after: page; }
      h1 { break-before: page; }
      table { break-inside: auto; }
      tr { break-inside: avoid; }
      summary { list-style: none; cursor: default; }
      summary::-webkit-details-marker { display: none; }
      .mermaid-figure:not(.mermaid-error) .mermaid-source { display: none; }
    }
"#;

const MERMAID_BOOTSTRAP_JS: &str = r#"
    (function () {
      window.__codeExplorerMermaidReady = false;

      function createCodeBlock(source) {
        var pre = document.createElement('pre');
        var code = document.createElement('code');
        code.textContent = source;
        pre.appendChild(code);
        return pre;
      }

      function revealSource(figure) {
        figure.classList.add('mermaid-error');
        var source = figure.querySelector('.mermaid-source');
        if (source) {
          source.open = true;
        }
      }

      var LABELS = /*__MERMAID_LABELS__*/;

      function diagramLabel(source) {
        var text = source.trim();
        if (text.indexOf('sequenceDiagram') === 0) return LABELS.sequence;
        if (text.indexOf('classDiagram') === 0) return LABELS.classes;
        if (text.indexOf('erDiagram') === 0) return LABELS.er;
        if (text.indexOf('journey') === 0) return LABELS.journey;
        if (text.indexOf('gantt') === 0) return LABELS.gantt;
        if (text.indexOf('flowchart') === 0 || text.indexOf('graph ') === 0) return LABELS.flow;
        return LABELS.other;
      }

      document.querySelectorAll('pre code.language-mermaid, pre code.language-mmd').forEach(function (block) {
        var source = block.textContent || '';
        var figure = document.createElement('figure');
        figure.className = 'mermaid-figure';

        var caption = document.createElement('figcaption');
        caption.className = 'mermaid-caption';
        caption.textContent = diagramLabel(source);

        var diagram = document.createElement('div');
        diagram.className = 'mermaid';
        diagram.textContent = source;

        var details = document.createElement('details');
        details.className = 'mermaid-source';
        var summary = document.createElement('summary');
        summary.textContent = LABELS.source;
        details.appendChild(summary);
        details.appendChild(createCodeBlock(source));

        figure.appendChild(caption);
        figure.appendChild(diagram);
        figure.appendChild(details);
        if (block.parentElement) {
          block.parentElement.replaceWith(figure);
        }
      });

      if (!window.mermaid) {
        document.querySelectorAll('.mermaid-figure').forEach(revealSource);
        window.__codeExplorerMermaidReady = true;
        return;
      }

      window.mermaid.initialize({
        theme: 'base',
        startOnLoad: false,
        deterministicIds: true,
        deterministicIDSeed: 'code-explorer',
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
      });

      Promise.resolve(window.mermaid.run({ querySelector: '.mermaid' }))
        .catch(function () {
          document.querySelectorAll('.mermaid-figure').forEach(revealSource);
        })
        .finally(function () {
          window.__codeExplorerMermaidReady = true;
        });
    })();
"#;

/// Captions of the Mermaid figures, in the document language (read by
/// `MERMAID_BOOTSTRAP_JS`).
fn mermaid_labels_json() -> String {
    serde_json::json!({
        "sequence": tr("Diagramme de séquence", "Sequence diagram"),
        "classes": tr("Diagramme de classes", "Class diagram"),
        "er": tr("Diagramme entité-relation", "Entity-relationship diagram"),
        "journey": tr("Parcours utilisateur", "User journey"),
        "gantt": tr("Planning", "Schedule"),
        "flow": tr("Diagramme de flux", "Flow diagram"),
        "other": tr("Diagramme", "Diagram"),
        "source": tr("Source Mermaid", "Mermaid source"),
    })
    .to_string()
}

// ─── Playwright orchestration ─────────────────────────────────────────────

/// A fresh, owner-only (`0700`) directory under the system temp dir. The files
/// that Node executes or Chromium renders used to live at fixed names directly
/// in `/tmp`, where another local account could plant or swap them.
struct PrivateWorkDir(PathBuf);
impl std::ops::Deref for PrivateWorkDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl AsRef<Path> for PrivateWorkDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}
impl Drop for PrivateWorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_private_temp(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("Cannot create {}", path.display()))?;
    file.write_all(bytes)?;
    Ok(())
}

const LOCAL_MERMAID_MARKER: &str = "<!-- CODE_EXPLORER_LOCAL_MERMAID -->";

fn local_mermaid_script() -> Result<String> {
    let js = if let Some(path) = std::env::var_os("CODE_EXPLORER_MERMAID_JS") {
        std::fs::read_to_string(path)?
    } else {
        code_explorer_output::assets::MERMAID_JS.to_string()
    };
    if js.to_ascii_lowercase().contains("</script") {
        bail!("Local Mermaid contains an unsafe HTML script terminator");
    }
    Ok(format!("<script>\n{js}\n</script>"))
}

fn private_work_dir() -> Result<PrivateWorkDir> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir =
        std::env::temp_dir().join(format!("code-explorer-pdf-{}-{nanos}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .with_context(|| format!("Cannot create private temp dir {}", dir.display()))?;
    Ok(PrivateWorkDir(dir))
}

fn run_playwright(html_path: &Path, output_path: &Path) -> Result<()> {
    use code_explorer_output::local_render::{
        describe_playwright_failure, run_node_script, WorkDir,
    };
    let work = WorkDir::new("code-explorer-pdf-script")?;
    println!("{} Running Playwright (Chromium headless)...", ">>".blue());
    let output = run_node_script(
        &work,
        "print-pdf.js",
        PRINT_PDF_JS,
        &[html_path.as_os_str(), output_path.as_os_str()],
    )?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !stdout.trim().is_empty() {
        println!("   {}", stdout.trim());
    }
    if !output.status.success() {
        bail!("{}", describe_playwright_failure(&output));
    }
    Ok(())
}

// ─── Tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[cfg(unix)]
    fn assert_collection_is_confined(case: &str) {
        use std::{fs, os::unix::fs::symlink};
        let root = private_work_dir().unwrap();
        // macOS : /var est un lien vers /private/var, que l ouverture confinée refuse.
        let docs = root.canonicalize().unwrap().join("docs");
        fs::create_dir(&docs).unwrap();
        fs::write(docs.join("legit.md"), "# Legitimate\nCONTROL-IN-DOCS").unwrap();
        let outside = root.join("outside.md");
        fs::write(&outside, "# Secret\nCANARY-SYMLINK-BODY").unwrap();
        let path = match case {
            "absolute" => outside.to_string_lossy().into_owned(),
            "parent" => "../outside.md".into(),
            "hardlink" => {
                fs::hard_link(&outside, docs.join("leak.md")).unwrap();
                "leak.md".into()
            }
            _ => {
                symlink(&outside, docs.join("leak.md")).unwrap();
                "leak.md".into()
            }
        };
        if case != "directory" {
            let index = serde_json::json!({"pages": [
                {"id":"leak", "path":path},
                {"id":"legit", "path":"legit.md"}
            ]});
            if case == "index-link" {
                fs::write(root.join("outside-index.json"), index.to_string()).unwrap();
                symlink(root.join("outside-index.json"), docs.join("_index.json")).unwrap();
            } else {
                fs::write(docs.join("_index.json"), index.to_string()).unwrap();
            }
        }
        let result = if case == "directory" {
            collect_md_from_directory(&docs)
        } else {
            collect_md_from_docs_dir(&docs)
        };
        fs::remove_dir_all(root).unwrap();
        let files = result.unwrap();
        assert!(files.iter().any(|f| f.2.contains("CONTROL-IN-DOCS")));
        assert!(
            files.iter().all(|f| !f.2.contains("CANARY-SYMLINK-BODY")),
            "{case}: copied a file outside docs: {files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pdf_directory_never_reads_symlink_body() {
        assert_collection_is_confined("directory");
    }
    #[cfg(unix)]
    #[test]
    fn pdf_index_never_reads_absolute_path() {
        assert_collection_is_confined("absolute");
    }
    #[cfg(unix)]
    #[test]
    fn pdf_index_never_reads_parent_path() {
        assert_collection_is_confined("parent");
    }
    #[cfg(unix)]
    #[test]
    fn pdf_index_never_reads_symlink_body() {
        assert_collection_is_confined("symlink");
    }
    #[cfg(unix)]
    #[test]
    fn pdf_index_never_reads_hardlink_body() {
        assert_collection_is_confined("hardlink");
    }
    #[cfg(unix)]
    #[test]
    fn pdf_index_never_follows_index_link() {
        assert_collection_is_confined("index-link");
    }

    #[cfg(unix)]
    #[test]
    fn private_work_dir_is_fresh_and_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let a = private_work_dir().unwrap();
        let b = private_work_dir().unwrap();
        assert_ne!(a.as_ref(), b.as_ref());
        let mode = std::fs::metadata(&a).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn standalone_pdf_input_allows_ancestor_symlink_but_refuses_linked_target() {
        use std::{fs, os::unix::fs::symlink};
        let base = crate::canonical_temp_dir().join(format!(
            "code-explorer-pdf-ancestor-{}",
            uuid::Uuid::new_v4()
        ));
        let real_parent = base.join("private/var/docs");
        let linked_var = base.join("var");
        let outside = base.join("outside");
        fs::create_dir_all(&real_parent).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(base.join("private/var"), &linked_var).unwrap();

        fs::write(real_parent.join("report.md"), "# Report\nLEGIT-BODY").unwrap();
        fs::write(outside.join("secret.md"), "# Secret\nOUTSIDE-CANARY").unwrap();
        symlink(outside.join("secret.md"), real_parent.join("linked.md")).unwrap();
        symlink(&outside, real_parent.join("linked-dir")).unwrap();

        // Accessing a regular file or directory through an OS ancestor symlink
        // (simulating macOS `/var -> /private/var`) succeeds.
        let via_link_file = linked_var.join("docs/report.md");
        let files = collect_standalone_input(&via_link_file).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].2.contains("LEGIT-BODY"));

        let via_link_dir = linked_var.join("docs");
        let dir_files = collect_standalone_input(&via_link_dir).unwrap();
        assert!(dir_files.iter().any(|f| f.2.contains("LEGIT-BODY")));
        assert!(dir_files.iter().all(|f| !f.2.contains("OUTSIDE-CANARY")));

        // A symlinked file or directory target is still refused, even with a
        // trailing slash.
        assert!(collect_standalone_input(&linked_var.join("docs/linked.md")).is_err());
        assert!(collect_standalone_input(&linked_var.join("docs/linked-dir")).is_err());
        assert!(collect_standalone_input(Path::new(&format!(
            "{}/",
            linked_var.join("docs/linked-dir").display()
        )))
        .is_err());

        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn test_extract_metadata_from_sfd() {
        let content = r#"# SAMPLE APP — SPÉCIFICATIONS FONCTIONNELLES

# CYCLE DE VIE D'UNE COMMANDE

---

| | |
|---|---|
| **Version** | 2.0 |
| **Date** | 12/04/2026 |
| **Auteur** | Équipe Demo |
"#;
        let meta = extract_metadata(content);
        assert_eq!(
            meta.title,
            "SAMPLE APP \u{2014} SP\u{00C9}CIFICATIONS FONCTIONNELLES"
        );
        assert_eq!(meta.subtitle, "CYCLE DE VIE D'UNE COMMANDE");
        assert_eq!(meta.version, "2.0");
        assert_eq!(meta.date, "12/04/2026");
        assert_eq!(meta.author, "\u{00C9}quipe Demo");
    }

    #[test]
    fn test_slugify() {
        assert_eq!(
            slugify("Introduction générale", 1),
            "introduction-generale-1"
        );
        assert_eq!(
            slugify("2.1. Écrans de saisie", 5),
            "2-1-ecrans-de-saisie-5"
        );
        assert_eq!(slugify("", 42), "heading-42");
    }

    #[test]
    fn test_inject_heading_ids() {
        let html = "<h1>Title</h1>\n<p>Content</p>\n<h2>Section</h2>\n";
        let mut counter = 0;
        let (result, entries) = inject_heading_ids_and_collect(html, &mut counter);
        assert!(result.contains("id=\"title-1\""));
        assert!(result.contains("id=\"section-2\""));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].level, 1);
        assert_eq!(entries[1].level, 2);
    }

    #[test]
    fn review_printable_html_strips_scripts_from_body() {
        let html = build_full_html(
            &extract_metadata("# Fixture"),
            "",
            "<p>Safe</p><script>INVALID_BODY_SCRIPT()</script>",
        );
        assert!(!html.contains("INVALID_BODY_SCRIPT"));
        assert!(
            !html.contains("<script"),
            "No Mermaid => no rendering script necessary"
        );
    }

    #[test]
    fn test_build_toc_html() {
        let entries = vec![
            TocEntry {
                level: 1,
                id: "intro-1".into(),
                text: "Introduction".into(),
            },
            TocEntry {
                level: 2,
                id: "context-2".into(),
                text: "Contexte".into(),
            },
        ];
        let toc = build_toc_html(&entries);
        assert!(toc.contains("toc-h1"));
        assert!(toc.contains("toc-h2"));
        assert!(toc.contains("#intro-1"));
        assert!(toc.contains("Introduction"));
    }

    #[test]
    fn test_strip_html_inline() {
        assert_eq!(strip_html_inline("<strong>Bold</strong> text"), "Bold text");
        assert_eq!(strip_html_inline("No tags"), "No tags");
        assert_eq!(
            strip_html_inline("<em>italic</em> &amp; more"),
            "italic & more"
        );
    }

    #[test]
    fn test_extract_table_value() {
        assert_eq!(extract_table_value("| **Version** | 2.0 |"), "2.0");
        assert_eq!(
            extract_table_value("| **Date** | 12/04/2026 |"),
            "12/04/2026"
        );
    }

    #[test]
    fn test_sanitize_pdf_markdown_removes_invisible_chars() {
        assert_eq!(
            sanitize_pdf_markdown("A\u{200B}B\u{200C}C\u{200D}D\u{FE0F}"),
            "ABCD"
        );
    }

    #[test]
    fn test_build_full_html_uses_safe_mermaid_bootstrap() {
        let metadata = PdfMetadata::documentation(
            "Doc".into(),
            "Sub".into(),
            String::new(),
            "01/01/2026".into(),
            String::new(),
        );
        let html = build_full_html(
            &metadata,
            "",
            "<pre><code class=\"language-mermaid\">flowchart TD\nA --> B</code></pre>",
        );

        assert!(html.contains("securityLevel: 'strict'"));
        assert!(html.contains("__codeExplorerMermaidReady"));
        assert!(html.contains("mermaid-source"));
        assert!(html.contains("data-document-profile=\"technical-book\""));
        assert!(html.contains("diagramLabel"));
        assert!(html.contains("theme: 'base'"));
        assert!(html.contains("print-color-adjust: exact"));
    }

    /// Review 2026-10-08 (I4, second entry point): the CLI renderer must not
    /// read local files or reach arbitrary hosts when the document carries
    /// markup. Needs Node + Playwright + Chromium: runs only when
    /// `CODE_EXPLORER_TEST_NODE_PATH` points at a `node_modules` with
    /// `playwright` (otherwise it skips).
    #[test]
    fn cli_pdf_renderer_cannot_read_local_files_or_reach_other_hosts() {
        use std::io::Read;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let Some(node_path) = std::env::var_os("CODE_EXPLORER_TEST_NODE_PATH") else {
            eprintln!(
                "skipped: set CODE_EXPLORER_TEST_NODE_PATH to a node_modules with playwright"
            );
            return;
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = crate::canonical_temp_dir().join(format!(
            "code-explorer-cli-pdf-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret.txt");
        std::fs::write(&secret, "CANARY-SECRET-FICHIER-LOCAL-12345").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (hits2, stop2) = (hits.clone(), stop.clone());
        let server = std::thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                if let Ok((mut conn, _)) = listener.accept() {
                    let mut buf = [0u8; 512];
                    let _ = conn.read(&mut buf);
                    hits2.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });

        let html_path = dir.join("attack.html");
        std::fs::write(
            &html_path,
            format!(
                "<html><body><h1>Rapport</h1>\
                 <div><iframe src=\"file://{}\" width=\"900\" height=\"120\"></iframe></div>\
                 <img src=\"http://127.0.0.1:{port}/beacon.png\">\
                 <script>fetch('http://127.0.0.1:{port}/exfil').catch(()=>{{}});\
                 try {{ new WebSocket('ws://127.0.0.1:{port}/ws'); }} catch (e) {{}}</script>\
                 </body></html>",
                secret.display()
            ),
        )
        .unwrap();
        let js_path = dir.join("print-pdf.js");
        std::fs::write(&js_path, PRINT_PDF_JS).unwrap();
        let pdf_path = dir.join("out.pdf");

        let output = Command::new("node")
            .arg(&js_path)
            .arg(&html_path)
            .arg(&pdf_path)
            .env("NODE_PATH", node_path)
            .output()
            .expect("node must be installed when CODE_EXPLORER_TEST_NODE_PATH is set");
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();

        let pdf = std::fs::read(&pdf_path).unwrap_or_default();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            output.status.success() && pdf.starts_with(b"%PDF"),
            "le rendu légitime doit réussir: {stdout} {stderr}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "le rendu a émis des requêtes réseau"
        );
        if let Ok(mut child) = Command::new("pdftotext")
            .args(["-", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(&pdf).unwrap();
            let text =
                String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).to_string();
            assert!(
                !text.contains("CANARY-SECRET"),
                "fichier local dans le PDF: {text}"
            );
            assert!(
                text.contains("Rapport"),
                "le rapport doit être rendu: {text}"
            );
        }
    }
}
