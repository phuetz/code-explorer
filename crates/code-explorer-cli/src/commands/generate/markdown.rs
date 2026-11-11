//! Markdown to HTML conversion and related helpers.

fn ordered_list_item(line: &str) -> Option<(u64, &str)> {
    let (number, content) = line.trim().split_once(". ")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((number.parse().ok()?, content))
}

/// Convert Markdown content to HTML (basic, no external dependencies).
pub(super) fn markdown_to_html(md: &str) -> String {
    markdown_to_html_with_page_id(md, None)
}

/// Convert Markdown content to HTML, resolving relative `.md` links from the
/// page that owns the content.
pub(super) fn markdown_to_html_for_page(md: &str, page_id: &str) -> String {
    markdown_to_html_with_page_id(md, Some(page_id))
}

fn markdown_to_html_with_page_id(md: &str, current_page_id: Option<&str>) -> String {
    let mut html = String::new();
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_content = String::new();
    let mut in_table = false;
    let mut table_has_body = false;
    let mut in_list = false;
    let mut in_callout = false;

    let mut lines = md.lines().peekable();
    while let Some(line) = lines.next() {
        // Strip GNX anchor comments (used by LLM enrichment, not for display)
        if line.trim().starts_with("<!-- GNX:") {
            continue;
        }

        // Handle HTML comments (pass through as invisible)
        // Only a plain comment is passed through; anything else that starts like a
        // comment (`<!-- --><iframe ...><!-- -->`) is shown as text.
        if line.trim().starts_with("<!--") {
            if is_plain_html_comment(line) {
                html.push_str(line);
            } else {
                html.push_str(&html_escape(line));
            }
            html.push('\n');
            continue;
        }

        // Handle the small HTML subset emitted by Code Explorer' own generators.
        // Unsafe raw HTML is displayed as text so repository-controlled docs
        // cannot smuggle active script into the generated site.
        if let Some(converted) = convert_legacy_show_page_anchor(line) {
            html.push_str(&converted);
            html.push('\n');
            continue;
        }

        if is_passthrough_html_line(line) {
            if is_safe_passthrough_html_line(line) {
                html.push_str(line);
            } else {
                html.push_str(&html_escape(line));
            }
            html.push('\n');
            continue;
        }

        // Markdown image syntax: ![alt](url) → <img src="url" alt="alt">
        if let Some(img_html) = parse_md_image(line) {
            html.push_str(&img_html);
            html.push('\n');
            continue;
        }

        // Multiline Callouts (:::note, :::warning, etc.)
        if line.starts_with(":::") {
            if in_callout {
                // Close callout
                html.push_str("</div></div>\n");
                in_callout = false;
            } else {
                // Open callout
                let callout_type = line.trim_start_matches(":::").trim();
                let (css_class, icon, default_title) = match callout_type {
                    t if t.starts_with("tip") => ("tip", "lightbulb", "Tip"),
                    t if t.starts_with("warning") => ("warning", "triangle-alert", "Warning"),
                    t if t.starts_with("danger") => ("danger", "octagon-alert", "Danger"),
                    t if t.starts_with("info") => ("note", "info", "Info"),
                    t if t.starts_with("note") => ("note", "info", "Note"),
                    _ => ("note", "info", "Note"),
                };

                // Allow custom titles: :::note Custom Title
                let parts: Vec<&str> = line.trim_start_matches(":::").splitn(2, ' ').collect();
                let title = if parts.len() > 1 && !parts[1].trim().is_empty() {
                    parts[1].trim()
                } else {
                    default_title
                };

                html.push_str(&format!(
                    "<div class=\"callout callout-{}\">\
                     <div class=\"callout-icon\"><i data-lucide=\"{}\"></i></div>\
                     <div class=\"callout-content\">\
                     <div class=\"callout-title\">{}</div>\n",
                    css_class,
                    icon,
                    inline_md_with_page_id(title, current_page_id)
                ));
                in_callout = true;
            }
            continue;
        }

        // Code fences
        if line.starts_with("```") {
            if in_code_block {
                // Close code block
                if code_lang == "mermaid" {
                    html.push_str(&format!(
                        "<pre><code class=\"language-mermaid\">{}</code></pre>\n",
                        html_escape(&code_content)
                    ));
                } else {
                    let escaped_lang = html_escape(&code_lang);
                    let escaped_content = html_escape(&code_content);
                    let line_count = code_content.lines().count();
                    if line_count > 25 {
                        let summary_label = if code_lang.is_empty() {
                            format!("{} lignes", line_count)
                        } else {
                            format!("{} · {} lignes", escaped_lang, line_count)
                        };
                        html.push_str(&format!(
                            "<details class=\"code-collapse\">\
                             <summary><i data-lucide=\"code-2\" style=\"width:12px;height:12px;vertical-align:middle;margin-right:6px;\"></i>{}</summary>\
                             <pre><code class=\"language-{}\">{}</code></pre>\
                             </details>\n",
                            summary_label, escaped_lang, escaped_content
                        ));
                    } else {
                        // The fence info string is user-controlled (`code_lang` is taken
                        // verbatim from ```<lang> in the source). Escape it before
                        // injecting into the `class` attribute or attackers can break
                        // out via `">` and inject arbitrary HTML.
                        html.push_str(&format!(
                            "<pre><code class=\"language-{}\">{}</code></pre>\n",
                            escaped_lang, escaped_content
                        ));
                    }
                }
                code_content.clear();
                in_code_block = false;
            } else {
                // Close any open list before a code block
                if in_list {
                    html.push_str("</ul>\n");
                    in_list = false;
                }
                code_lang = line.trim_start_matches('`').trim().to_string();
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_content.push_str(line);
            code_content.push('\n');
            continue;
        }

        // Tables
        if line.contains('|') && line.trim().starts_with('|') {
            // Separator row (e.g., |---|---|)
            if line.replace(['|', '-', ' ', ':'], "").is_empty() {
                // Mark that we should switch from thead to tbody
                if in_table {
                    html.push_str("</thead><tbody>\n");
                    table_has_body = true;
                }
                continue;
            }
            if !in_table {
                // Close any open list
                if in_list {
                    html.push_str("</ul>\n");
                    in_list = false;
                }
                html.push_str("<table>\n<thead>\n");
                in_table = true;
                table_has_body = false;
            }
            // Drop only the leading and trailing empty tokens that come from
            // the surrounding `|` sentinels. Naively filtering all empties
            // (the previous behaviour) collapses intentionally blank middle
            // cells like `| a |  | c |` into `[a, c]`, which shifts every
            // subsequent column one position left and corrupts the rendered
            // table — the resulting <tr> has fewer <td>s than the header's
            // <th>s and breaks alignment in browser rendering.
            let cells: Vec<&str> = parse_md_table_row(line);
            let tag = if table_has_body { "td" } else { "th" };
            html.push_str("<tr>");
            for cell in cells {
                html.push_str(&format!(
                    "<{tag}>{}</{tag}>",
                    path_break_hints(&inline_md_with_page_id(cell.trim(), current_page_id))
                ));
            }
            html.push_str("</tr>\n");
            continue;
        } else if in_table {
            if table_has_body {
                html.push_str("</tbody></table>\n");
            } else {
                html.push_str("</thead></table>\n");
            }
            in_table = false;
            table_has_body = false;
        }

        // Headings
        if let Some(rest) = line.strip_prefix("### ") {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str(&format!(
                "<h3>{}</h3>\n",
                inline_md_with_page_id(rest, current_page_id)
            ));
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str(&format!(
                "<h2>{}</h2>\n",
                inline_md_with_page_id(rest, current_page_id)
            ));
            continue;
        }
        if let Some(rest) = line.strip_prefix("# ") {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str(&format!(
                "<h1>{}</h1>\n",
                inline_md_with_page_id(rest, current_page_id)
            ));
            continue;
        }

        // Horizontal rule
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str("<hr>\n");
            continue;
        }

        // Unordered lists
        if line.starts_with("- ") || line.starts_with("* ") {
            if !in_list {
                html.push_str("<ul>\n");
                in_list = true;
            }
            html.push_str(&format!(
                "<li>{}</li>\n",
                inline_md_with_page_id(&line[2..], current_page_id)
            ));
            continue;
        }
        // Indented sub-items (2 or 4 spaces + dash)
        if (line.starts_with("  - ") || line.starts_with("    - ")) && in_list {
            let content = line.trim_start().trim_start_matches("- ");
            html.push_str(&format!(
                "<li style=\"margin-left:16px\">{}</li>\n",
                inline_md_with_page_id(content, current_page_id)
            ));
            continue;
        }

        // Consume the ordered block together with its indented questions.
        // Each item's explicit value survives loose lists and non-one starts.
        if let Some((number, content)) = ordered_list_item(line) {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str("<ol>\n");
            let mut item = Some((number, content));
            while let Some((number, content)) = item {
                html.push_str(&format!(
                    "<li value=\"{number}\">{}",
                    inline_md_with_page_id(content, current_page_id)
                ));
                let mut has_bullets = false;
                while let Some(question) = lines.peek().and_then(|line| {
                    let trimmed = line.trim_start();
                    (line.len() - trimmed.len() >= 2)
                        .then(|| {
                            trimmed
                                .strip_prefix("- ")
                                .or_else(|| trimmed.strip_prefix("* "))
                        })
                        .flatten()
                }) {
                    if !has_bullets {
                        html.push_str("\n<ul>\n");
                        has_bullets = true;
                    }
                    html.push_str(&format!(
                        "<li>{}</li>\n",
                        inline_md_with_page_id(question, current_page_id)
                    ));
                    lines.next();
                }
                if has_bullets {
                    html.push_str("</ul>");
                }
                html.push_str("</li>\n");
                item = lines.peek().and_then(|line| ordered_list_item(line));
                if item.is_some() {
                    lines.next();
                }
            }
            html.push_str("</ol>\n");
            continue;
        }

        // Callouts: > [!NOTE], > [!TIP], > [!WARNING], > [!DANGER]
        if line.starts_with("> [!") {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            let callout_type = if line.contains("[!NOTE]") {
                "note"
            } else if line.contains("[!TIP]") {
                "tip"
            } else if line.contains("[!WARNING]") {
                "warning"
            } else if line.contains("[!DANGER]") {
                "danger"
            } else {
                "note"
            };
            let icon = match callout_type {
                "tip" => "lightbulb",
                "warning" => "triangle-alert",
                "danger" => "octagon-alert",
                _ => "info",
            };
            let text = line
                .trim_start_matches("> ")
                .trim_start_matches("[!NOTE]")
                .trim_start_matches("[!TIP]")
                .trim_start_matches("[!WARNING]")
                .trim_start_matches("[!DANGER]")
                .trim();
            html.push_str(&format!(
                "<div class=\"callout callout-{}\">\
                 <div class=\"callout-icon\"><i data-lucide=\"{}\"></i></div>\
                 <div class=\"callout-content\">\
                 <p>{}</p>\
                 </div>\
                 </div>\n",
                callout_type,
                icon,
                inline_md_with_page_id(text, current_page_id)
            ));
            continue;
        }

        // Blockquotes
        if let Some(rest) = line.strip_prefix("> ") {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            html.push_str(&format!(
                "<blockquote>{}</blockquote>\n",
                inline_md_with_page_id(rest, current_page_id)
            ));
            continue;
        }

        // Empty lines close lists
        if line.trim().is_empty() {
            if in_list {
                html.push_str("</ul>\n");
                in_list = false;
            }
            continue;
        }

        // Paragraph (default)
        if in_list {
            html.push_str("</ul>\n");
            in_list = false;
        }
        html.push_str(&format!(
            "<p>{}</p>\n",
            inline_md_with_page_id(line, current_page_id)
        ));
    }

    // Close any open blocks
    if in_table {
        if table_has_body {
            html.push_str("</tbody></table>\n");
        } else {
            html.push_str("</thead></table>\n");
        }
    }
    if in_list {
        html.push_str("</ul>\n");
    }

    html
}

/// Process inline Markdown formatting: bold, italic, code, links.
/// Let long paths shown as code in a table cell wrap after a `/` or `\`
/// (`<wbr>`), so a narrow column breaks them at a separator instead of
/// overflowing the page.
fn path_break_hints(cell_html: &str) -> String {
    let mut out = String::with_capacity(cell_html.len() + 16);
    let mut rest = cell_html;
    while let Some(start) = rest.find("<code>") {
        let Some(len) = rest[start..].find("</code>") else {
            break;
        };
        let (before, code) = rest.split_at(start);
        out.push_str(before);
        for c in code[..len].chars() {
            out.push(c);
            if c == '/' || c == '\\' {
                out.push_str("<wbr>");
            }
        }
        rest = &code[len..];
    }
    out.push_str(rest);
    out
}

/// The generators write `<br>` inside table cells to stack several values;
/// after escaping, turn exactly that tag back into a real line break. Every
/// other tag stays escaped, and code spans (already extracted) keep `<br>`
/// literal.
fn restore_line_breaks(escaped: &str) -> String {
    escaped
        .replace("&lt;br&gt;", "<br>")
        .replace("&lt;br/&gt;", "<br>")
        .replace("&lt;br /&gt;", "<br>")
}

#[cfg(test)]
pub(super) fn inline_md(text: &str) -> String {
    inline_md_with_page_id(text, None)
}

#[cfg(test)]
pub(super) fn inline_md_for_page(text: &str, page_id: &str) -> String {
    inline_md_with_page_id(text, Some(page_id))
}

fn inline_md_with_page_id(text: &str, current_page_id: Option<&str>) -> String {
    let mut s = text.to_string();

    // Extract inline code spans up-front and replace each with a sentinel
    // placeholder containing no markdown-special characters. Without this
    // step the bold/italic passes below walk the *entire* string and chew
    // through asterisks inside `\``-fenced segments — `\`**not bold**\``
    // would render as `<code><strong>not bold</strong></code>` instead of
    // a literal `**not bold**`. Sentinels use a Private Use Area glyph that
    // cannot legally appear in source markdown after escaping.
    let mut code_spans: Vec<String> = Vec::new();
    let mut after_code = String::new();
    {
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '`' {
                after_code.push(c);
                continue;
            }
            // Try to find a matching closing backtick. If none, emit the
            // opening backtick literally and continue scanning.
            let mut span_content = String::new();
            let mut closed = false;
            while let Some(&nc) = chars.peek() {
                chars.next();
                if nc == '`' {
                    closed = true;
                    break;
                }
                span_content.push(nc);
            }
            if closed {
                let idx = code_spans.len();
                after_code.push_str(&format!("\u{E000}C{}\u{E000}", idx));
                code_spans.push(span_content);
            } else {
                after_code.push('`');
                after_code.push_str(&span_content);
            }
        }
    }
    s = restore_line_breaks(&html_escape(&after_code));

    // Bold: **text**
    while let Some(start) = s.find("**") {
        if let Some(end) = s[start + 2..].find("**") {
            let bold_text = s[start + 2..start + 2 + end].to_string();
            s = format!(
                "{}<strong>{}</strong>{}",
                &s[..start],
                bold_text,
                &s[start + 2 + end + 2..]
            );
        } else {
            break;
        }
    }

    // Italic: *text* (but not inside <strong> tags already processed)
    // Simple approach: match single * not preceded/followed by *
    loop {
        // Find a lone * that is not part of **
        let bytes = s.as_bytes();
        let mut start_pos = None;
        for i in 0..bytes.len() {
            if bytes[i] == b'*' {
                let prev_star = i > 0 && bytes[i - 1] == b'*';
                let next_star = i + 1 < bytes.len() && bytes[i + 1] == b'*';
                if !prev_star && !next_star {
                    start_pos = Some(i);
                    break;
                }
            }
        }
        if let Some(start) = start_pos {
            // Find matching closing *
            let rest = &s[start + 1..];
            let mut end_pos = None;
            let rest_bytes = rest.as_bytes();
            for i in 0..rest_bytes.len() {
                if rest_bytes[i] == b'*' {
                    let prev_star = i > 0 && rest_bytes[i - 1] == b'*';
                    let next_star = i + 1 < rest_bytes.len() && rest_bytes[i + 1] == b'*';
                    if !prev_star && !next_star {
                        end_pos = Some(i);
                        break;
                    }
                }
            }
            if let Some(end) = end_pos {
                let italic_text = s[start + 1..start + 1 + end].to_string();
                s = format!(
                    "{}<em>{}</em>{}",
                    &s[..start],
                    italic_text,
                    &s[start + 1 + end + 1..]
                );
            } else {
                break;
            }
        } else {
            break;
        }
    }

    // Restore the code-span placeholders extracted at the top of this
    // function. The contents are wrapped in `<code>...</code>` here so that
    // any `**`/`*` characters inside the original backticks survive the
    // bold/italic passes above as literal text.
    if !code_spans.is_empty() {
        for (idx, content) in code_spans.iter().enumerate() {
            let placeholder = format!("\u{E000}C{}\u{E000}", idx);
            let replacement = format!("<code>{}</code>", html_escape(content));
            s = s.replace(&placeholder, &replacement);
        }
    }

    // Links: [text](url) - after HTML escaping, parens are still literal
    // We need to match the pattern carefully
    let mut link_cursor = 0;
    loop {
        if let Some(bracket_start) = s[link_cursor..].find('[').map(|i| i + link_cursor) {
            if let Some(bracket_end) = s[bracket_start..].find("](") {
                let abs_bracket_end = bracket_start + bracket_end;
                let link_text = &s[bracket_start + 1..abs_bracket_end];
                let after_paren = &s[abs_bracket_end + 2..];
                if let Some(paren_end) = after_paren.find(')') {
                    let url = &after_paren[..paren_end];
                    // Transform .md links to JavaScript page navigation for HTML site
                    let replacement = if is_internal_markdown_link(url) {
                        // Handle anchors: ./modules/file.md#ENTITY → page='modules/file', anchor='ENTITY'
                        let (md_part, anchor) = if let Some(hash_idx) = url.find('#') {
                            (&url[..hash_idx], Some(&url[hash_idx + 1..]))
                        } else {
                            (url, None)
                        };
                        // page_id and anchor_id are interpolated into JS string
                        // literals delimited by single quotes, then into HTML
                        // attributes. They must be safe for both contexts. We
                        // restrict to a conservative whitelist of identifier
                        // characters and reject anything that contains quotes,
                        // backslashes, control chars, or HTML metacharacters.
                        let safe_page_id = resolve_markdown_page_id(md_part, current_page_id);
                        if let Some(anchor_id) = anchor {
                            let safe_anchor_id = sanitize_id(anchor_id);
                            let href = html_escape(&format!("#{safe_page_id}%23{safe_anchor_id}"));
                            format!(
                                "<a href=\"{}\" data-page=\"{}\" data-anchor=\"{}\">{}</a>",
                                href, safe_page_id, safe_anchor_id, link_text
                            )
                        } else {
                            let href = html_escape(&format!("#{safe_page_id}"));
                            format!(
                                "<a href=\"{}\" data-page=\"{}\">{}</a>",
                                href, safe_page_id, link_text
                            )
                        }
                    } else if is_safe_link_url(url) {
                        // Apply the same safe URL policy as images and raw HTML.
                        // Local absolute paths and directory climbing
                        // (e.g. javascript:) renders as plain text instead.
                        format!("<a href=\"{}\">{}</a>", html_escape(url), link_text)
                    } else {
                        format!("[{}]({})", link_text, html_escape(url))
                    };
                    link_cursor = bracket_start + replacement.len();
                    s = format!(
                        "{}{}{}",
                        &s[..bracket_start],
                        replacement,
                        &after_paren[paren_end + 1..]
                    );
                    continue;
                }
            }
        }
        break;
    }

    s
}

fn is_internal_markdown_link(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.contains(".md") || trimmed.starts_with('/') || trimmed.contains(':') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:"))
}

fn resolve_markdown_page_id(md_part: &str, current_page_id: Option<&str>) -> String {
    let target = md_part.trim().replace('\\', "/");
    let target = target.strip_suffix(".md").unwrap_or(&target);
    let root_relative =
        target.starts_with('/') || (!target.starts_with('.') && target.contains('/'));
    let mut segments: Vec<String> = if root_relative {
        Vec::new()
    } else {
        current_page_id
            .and_then(|id| id.rsplit_once('/').map(|(base, _)| base))
            .map(|base| {
                base.split('/')
                    .filter(|part| !part.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };

    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            value => segments.push(value.to_string()),
        }
    }

    sanitize_id(&segments.join("/"))
}

/// Split a markdown pipe row into cells, dropping only the leading and
/// trailing empty tokens that come from the surrounding `|` sentinels.
/// Interior empty cells (e.g. `| a |  | c |`) are preserved so that they map
/// 1:1 to the header columns.
fn parse_md_table_row(line: &str) -> Vec<&str> {
    let raw: Vec<&str> = line.split('|').collect();
    let start = if raw.first().is_some_and(|s| s.trim().is_empty()) {
        1
    } else {
        0
    };
    let end = if raw.last().is_some_and(|s| s.trim().is_empty()) {
        raw.len().saturating_sub(1)
    } else {
        raw.len()
    };
    if start >= end {
        return Vec::new();
    }
    raw[start..end].to_vec()
}

/// Escape HTML special characters.
pub(super) fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('`', "&#96;")
}

/// Parse a standalone Markdown image `![alt](url)` line → `<div><img/></div>`.
/// Returns `None` if the line is not a standalone image.
pub(super) fn parse_md_image(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with("![") {
        return None;
    }
    let alt_end = trimmed.find("](")?;
    let alt = &trimmed[2..alt_end];
    let rest = &trimmed[alt_end + 2..];
    let paren_end = rest.rfind(')')?;
    let url_part = rest[..paren_end]
        .split('"')
        .next()
        .unwrap_or(&rest[..paren_end])
        .trim();
    if !is_safe_image_url(url_part) {
        return Some(html_escape(trimmed));
    }
    Some(format!(
        "<div class=\"gnx-img-wrapper\" style=\"margin:12px 0;text-align:center;\"><img src=\"{}\" alt=\"{}\" style=\"max-width:100%;border-radius:6px;\"/></div>",
        html_escape(url_part), html_escape(alt)
    ))
}

fn is_passthrough_html_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("<details>")
        || trimmed.starts_with("<details ")
        || trimmed.starts_with("</details>")
        || trimmed.starts_with("<summary>")
        || trimmed.starts_with("<summary ")
        || trimmed.starts_with("</summary>")
        || trimmed.starts_with("<div")
        || trimmed.starts_with("</div")
        || trimmed.starts_with("<a ")
        || trimmed.starts_with("</a>")
        || trimmed.starts_with("<img")
}

fn convert_legacy_show_page_anchor(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with("<a ") {
        return None;
    }

    let onclick_prefix = "onclick=\"showPage('";
    let page_start = trimmed.find(onclick_prefix)? + onclick_prefix.len();
    let page_rest = &trimmed[page_start..];
    let page_end = page_rest.find("')")?;
    let page_id = sanitize_id(&page_rest[..page_end]);
    if page_id.is_empty() {
        return None;
    }

    let label_start = trimmed.find('>')? + 1;
    let label_end = trimmed.rfind("</a>")?;
    if label_end < label_start {
        return None;
    }

    let class_attr = extract_attr_value(trimmed, "class")
        .map(|value| sanitize_class_tokens(&value))
        .filter(|value| !value.is_empty())
        .map(|value| format!(" class=\"{}\"", html_escape(&value)))
        .unwrap_or_default();
    let href = html_escape(&format!("#{page_id}"));
    let label = html_escape(&html_unescape_basic(&trimmed[label_start..label_end]));

    Some(format!(
        "<a{class_attr} href=\"{href}\" data-page=\"{page_id}\">{label}</a>"
    ))
}

fn sanitize_class_tokens(value: &str) -> String {
    value
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect::<String>()
        })
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn html_unescape_basic(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn is_safe_passthrough_html_line(line: &str) -> bool {
    let lower = line.trim_start().to_ascii_lowercase();
    if lower.contains("<script")
        || lower.contains("</script")
        || lower.contains("javascript:")
        || lower.contains("data:text/html")
        || contains_event_handler_attr(&lower)
    {
        return false;
    }

    // The line may START with an allowed tag and still carry other markup
    // (`<div><iframe src="file:///...">`): every tag of the line is checked.
    passthrough_markup_is_allowed(line)
}

/// Tags that may appear in raw HTML copied from Markdown into the generated
/// site and the PDF. Anything active or network-capable (`iframe`, `object`,
/// `embed`, `meta`, `link`, `base`, `form`, `svg`, `style`, `video`...) is out.
const PASSTHROUGH_TAGS: &[&str] = &[
    "details",
    "summary",
    "div",
    "span",
    "p",
    "br",
    "hr",
    "a",
    "img",
    "b",
    "i",
    "u",
    "s",
    "em",
    "strong",
    "code",
    "pre",
    "kbd",
    "small",
    "sub",
    "sup",
    "mark",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "blockquote",
    "center",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
];

const PASSTHROUGH_ATTRS: &[&str] = &[
    "class", "id", "style", "title", "alt", "src", "href", "width", "height", "align", "open",
    "colspan", "rowspan", "target", "rel", "loading",
];

/// Whether every tag of a raw HTML line is on the allow-list, with allowed
/// attributes only, and URLs that cannot reach local files or the network.
fn passthrough_markup_is_allowed(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '<' {
            i += 1;
            continue;
        }
        if chars[i..].starts_with(&['<', '!', '-', '-']) {
            // A comment inside a line must be plain too: no markup in its body
            // and a `-->` terminator (browsers also end it at `--!>`, `<!-->`).
            match find_seq(&chars, i + 4, &['-', '-', '>']) {
                Some(end) => {
                    let body: String = chars[i + 4..end].iter().collect();
                    if body.contains(['<', '>']) || body.contains("--!") {
                        return false;
                    }
                    i = end + 3;
                    continue;
                }
                None => return false,
            }
        }
        i += 1;
        if i < chars.len() && chars[i] == '/' {
            i += 1;
        }
        let name_start = i;
        while i < chars.len() && chars[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let name: String = chars[name_start..i]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        if !PASSTHROUGH_TAGS.contains(&name.as_str()) {
            return false;
        }
        // Attributes, up to the closing '>'.
        loop {
            while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
                i += 1;
            }
            match chars.get(i) {
                None => return false, // unterminated tag
                Some('>') => {
                    i += 1;
                    break;
                }
                _ => {}
            }
            let attr_start = i;
            while i < chars.len()
                && !chars[i].is_whitespace()
                && !matches!(chars[i], '=' | '>' | '/')
            {
                i += 1;
            }
            let attr: String = chars[attr_start..i]
                .iter()
                .collect::<String>()
                .to_ascii_lowercase();
            if attr.is_empty() || !PASSTHROUGH_ATTRS.contains(&attr.as_str()) {
                return false;
            }
            let mut value = String::new();
            if chars.get(i) == Some(&'=') {
                i += 1;
                match chars.get(i) {
                    Some(&quote) if quote == '"' || quote == '\'' => {
                        i += 1;
                        let start = i;
                        while i < chars.len() && chars[i] != quote {
                            i += 1;
                        }
                        if i >= chars.len() {
                            return false; // unterminated value
                        }
                        value = chars[start..i].iter().collect();
                        i += 1;
                    }
                    Some(_) => {
                        let start = i;
                        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '>' {
                            i += 1;
                        }
                        value = chars[start..i].iter().collect();
                    }
                    None => return false,
                }
            }
            if !passthrough_attr_is_safe(&name, &attr, &value) {
                return false;
            }
        }
    }
    true
}

fn find_seq(chars: &[char], from: usize, needle: &[char]) -> Option<usize> {
    (from..chars.len().saturating_sub(needle.len() - 1)).find(|&k| chars[k..].starts_with(needle))
}

fn passthrough_attr_is_safe(tag: &str, attr: &str, value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    // Entities can spell `file:` / `javascript:` past the literal checks.
    if lower.contains("&#")
        || lower.contains("&colon")
        || lower.contains("&tab")
        || lower.contains("&newline")
    {
        return false;
    }
    match attr {
        "style" => passthrough_style_is_plain(value),
        "href" => tag == "a" && passthrough_url_is_safe(value, false),
        "src" => tag == "img" && passthrough_url_is_safe(value, true),
        _ => true,
    }
}

/// A plain HTML comment: `<!--` text `-->`, with no markup in the text and no
/// early terminator (`-->`, `--!>`), so that nothing can follow it on the line.
fn is_plain_html_comment(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 7 || !t.starts_with("<!--") || !t.ends_with("-->") {
        return false;
    }
    let body = &t[4..t.len() - 3];
    !body.contains(['<', '>']) && !body.contains("--!")
}

const PASSTHROUGH_STYLE_PROPS: &[&str] = &[
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "text-align",
    "color",
    "background",
    "background-color",
    "font-size",
    "font-weight",
    "font-style",
    "font-family",
    "line-height",
    "width",
    "height",
    "max-width",
    "min-width",
    "max-height",
    "min-height",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-color",
    "border-width",
    "border-style",
    "border-radius",
    "display",
    "vertical-align",
    "white-space",
    "text-decoration",
    "opacity",
    "overflow",
    "overflow-x",
    "overflow-y",
    "float",
    "clear",
    "gap",
    "text-indent",
    "letter-spacing",
    "word-break",
];

/// `style` is accepted only as plain declarations: a property from an
/// allow-list, and a value made of keywords, numbers, colours and the colour /
/// math functions. Every function that can fetch something (`url`, `image-set`,
/// `src`, `element`, `paint`, `var`, `attr`...) is refused because it is simply
/// not on the list.
fn passthrough_style_is_plain(style: &str) -> bool {
    for declaration in style.split(';') {
        let declaration = declaration.trim();
        if declaration.is_empty() {
            continue;
        }
        let Some((name, value)) = declaration.split_once(':') else {
            return false;
        };
        if !PASSTHROUGH_STYLE_PROPS.contains(&name.trim().to_ascii_lowercase().as_str()) {
            return false;
        }
        let value = value.trim().to_ascii_lowercase();
        let value = value
            .strip_suffix("!important")
            .map(str::trim_end)
            .unwrap_or(&value);
        let chars: Vec<char> = value.chars().collect();
        let mut depth = 0usize;
        let mut ident = String::new();
        for &c in &chars {
            match c {
                'a'..='z' | '0'..='9' | '#' | '%' | '.' | ',' | '-' | '+' | ' ' => {
                    if c.is_ascii_lowercase() || c == '-' {
                        ident.push(c);
                    } else {
                        ident.clear();
                    }
                }
                '(' => {
                    if !["rgb", "rgba", "hsl", "hsla", "calc", "min", "max"]
                        .contains(&ident.as_str())
                    {
                        return false;
                    }
                    ident.clear();
                    depth += 1;
                }
                ')' => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                    ident.clear();
                }
                '*' | '/' if depth > 0 => ident.clear(),
                _ => return false,
            }
        }
        if depth != 0 {
            return false;
        }
    }
    true
}

/// URLs in raw HTML: a fragment, an absolute `http(s)` URL without user-info,
/// `mailto:` (links), an inline `data:image/...;base64,` (images), or a relative
/// path that neither starts with `/` nor climbs with `..`. Everything else —
/// `file:`, other schemes, root-relative and `//host` forms — is refused: a page
/// rendered from `file:` or opened locally resolves those against the disk.
fn passthrough_url_is_safe(url: &str, image: bool) -> bool {
    let url = url.trim();
    if url.is_empty()
        || url.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '\\' | '`')
        })
    {
        return false;
    }
    // Browsers decode escapes while resolving paths. Reject escaped syntax
    // (including nested encodings) before applying the same policy to raw HTML
    // and Markdown URLs. Escaped UTF-8 and ordinary spaces remain usable.
    let bytes = url.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(hex) = bytes
                .get(i + 1..i + 3)
                .and_then(|v| std::str::from_utf8(v).ok())
            else {
                return false;
            };
            let Ok(byte) = u8::from_str_radix(hex, 16) else {
                return false;
            };
            if matches!(byte, b'.' | b'/' | b'\\' | b':' | b'%' | 0..=31 | 127) {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with('#') {
        return !image;
    }
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        return !authority.is_empty() && !authority.contains('@');
    }
    if lower.starts_with("mailto:") {
        return !image;
    }
    if lower.starts_with("data:") {
        return image
            && ["png", "jpeg", "jpg", "gif", "webp"]
                .iter()
                .any(|kind| lower.starts_with(&format!("data:image/{kind};base64,")));
    }
    // Relative path: no scheme (a ':' before the first '/', '?' or '#'), no
    // leading '/', no '..' segment.
    let first_delim = url.find(['/', '?', '#']).unwrap_or(url.len());
    if url[..first_delim].contains(':') || url.starts_with('/') {
        return false;
    }
    !url.split(['/', '?', '#']).any(|segment| segment == "..")
}

fn contains_event_handler_attr(lowercase_html: &str) -> bool {
    let bytes = lowercase_html.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if !bytes[i].is_ascii_whitespace() || bytes[i + 1] != b'o' || bytes[i + 2] != b'n' {
            i += 1;
            continue;
        }
        let mut j = i + 3;
        while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
            j += 1;
        }
        if j == i + 3 {
            i += 1;
            continue;
        }
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'=' {
            return true;
        }
        i += 1;
    }
    false
}

fn extract_attr_value(line: &str, attr: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let start = lower.find(&needle)? + needle.len();
    let rest = line[start..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let value_start = quote.len_utf8();
        let value = &rest[value_start..];
        let end = value.find(quote)?;
        Some(value[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Restrict an identifier to ASCII letters, digits and the small set of
/// characters used in our generated page IDs (`/`, `_`, `-`, `.`, `:`).
/// Anything else is dropped. Used to make values safe for both JavaScript
/// string literal context and HTML attribute context.
pub(super) fn sanitize_id(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':'))
        .collect()
}

/// Allow only safe URL schemes for direct `href` injection.
pub(super) fn is_safe_link_url(url: &str) -> bool {
    passthrough_url_is_safe(url, false)
}

fn is_safe_image_url(url: &str) -> bool {
    passthrough_url_is_safe(url, true)
}

/// Extract the first `# Title` from Markdown content.
pub(super) fn extract_title_from_md(content: &str) -> Option<String> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cross-reference pass now writes links relative to the page that
    /// holds them (`./X.md` in `modules/`, `../modules/X.md` in `processes/`);
    /// the HTML site must resolve all three forms to the same page id.
    #[test]
    fn relative_cross_reference_links_resolve_to_the_module_page() {
        for (link, page) in [
            ("./modules/services.md", Some("overview")),
            ("./services.md", Some("modules/cloud")),
            ("../modules/services.md", Some("processes/process-open")),
        ] {
            assert_eq!(
                resolve_markdown_page_id(link, page),
                "modules/services",
                "{link} from {page:?}"
            );
        }
    }

    #[test]
    fn ordered_reading_guide_keeps_numbers_after_indented_questions() {
        let md = "1. billing — 4 symbols\n   - Question: where is billing?\n2. auth — 3 symbols\n   - Question: where is auth?\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<li value=\"2\">auth"), "{html}");
        assert!(html.contains("<ul>"), "sub-items must be bullets: {html}");
        assert!(!html.contains("<p>   -"), "{html}");
    }

    #[test]
    fn ordered_lists_preserve_explicit_starts_and_escape_items() {
        let html = markdown_to_html("4. <script>bad</script>\n5. next\n\n1. restart\n");
        assert!(html.contains("<li value=\"4\">&lt;script&gt;"), "{html}");
        assert!(html.contains("<li value=\"5\">next"), "{html}");
        assert!(html.contains("<li value=\"1\">restart"), "{html}");
    }

    #[test]
    fn test_inline_md_bold() {
        let result = inline_md("This is **bold** text");
        assert!(result.contains("<strong>bold</strong>"));
    }

    #[test]
    fn test_inline_md_code() {
        let result = inline_md("Use `code` here");
        assert!(result.contains("<code>code</code>"));
    }

    #[test]
    fn test_inline_md_code_protects_asterisks() {
        // Bold/italic must NOT be applied inside inline code spans.
        let result = inline_md("Show `**not bold**` here");
        assert!(
            result.contains("<code>**not bold**</code>"),
            "expected literal asterisks inside <code>, got: {}",
            result
        );
        assert!(
            !result.contains("<strong>not bold</strong>"),
            "bold tag must not appear inside an inline code span: {}",
            result
        );
    }

    #[test]
    fn test_inline_md_link() {
        let result = inline_md("See [docs](./overview.md)");
        assert!(result.contains("href=\"#overview\""));
        assert!(result.contains("data-page=\"overview\""));
    }

    #[test]
    fn test_inline_md_for_page_resolves_relative_links() {
        let result = inline_md_for_page(
            "See [prev](./../getting-started.md), [next](./backend.md), [root](modules/commands.md), [anchor](./backend.md#Service)",
            "modules/analytics",
        );

        assert!(result.contains("href=\"#getting-started\" data-page=\"getting-started\""));
        assert!(result.contains("href=\"#modules/backend\" data-page=\"modules/backend\""));
        assert!(result.contains("href=\"#modules/commands\" data-page=\"modules/commands\""));
        assert!(result.contains(
            "href=\"#modules/backend%23Service\" data-page=\"modules/backend\" data-anchor=\"Service\""
        ));
    }

    #[test]
    fn legacy_show_page_anchor_is_converted_to_safe_data_page_link() {
        let md = "<a class=\"related-page-card\" href=\"#\" onclick=\"showPage('overview'); return false;\">overview</a>\n";
        let html = markdown_to_html(md);

        assert!(html.contains(
            "<a class=\"related-page-card\" href=\"#overview\" data-page=\"overview\">overview</a>"
        ));
        assert!(!html.contains("onclick"));
    }

    #[test]
    fn test_markdown_to_html_headings() {
        let md = "# Title\n## Section\n### Subsection\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<h1>"));
        assert!(html.contains("<h2>"));
        assert!(html.contains("<h3>"));
    }

    #[test]
    fn test_markdown_to_html_code_block() {
        let md = "```csharp\npublic void Test() {}\n```\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<pre>"));
        assert!(html.contains("language-csharp"));
    }

    #[test]
    fn test_markdown_to_html_callout() {
        let md = "> [!WARNING]\n> This is a warning\n";
        let html = markdown_to_html(md);
        assert!(html.contains("callout-warning"));
        assert!(html.contains("triangle-alert"));
    }

    #[test]
    fn test_markdown_to_html_table() {
        let md = "| A | B |\n|---|---|\n| 1 | 2 |\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<table>"));
        assert!(html.contains("<th>"));
        assert!(html.contains("<td>"));
    }

    #[test]
    fn test_markdown_to_html_mermaid() {
        let md = "```mermaid\ngraph TD\n  A-->B\n```\n";
        let html = markdown_to_html(md);
        assert!(html.contains("language-mermaid"));
    }

    #[test]
    fn test_markdown_to_html_details() {
        let md = "<details>\n<summary>Click me</summary>\nContent here\n</details>\n";
        let html = markdown_to_html(md);
        assert!(html.contains("<details>"));
        assert!(html.contains("<summary>"));
    }

    #[test]
    fn raw_html_event_handlers_are_escaped() {
        let md = "<div onclick=\"alert(1)\">bad</div>\n";
        let html = markdown_to_html(md);
        assert!(html.contains("&lt;div onclick=&quot;alert(1)&quot;&gt;bad&lt;/div&gt;"));
        assert!(!html.contains("<div onclick"));
    }

    #[test]
    fn markdown_image_rejects_script_url() {
        let md = "![x](javascript:alert(1))\n";
        let html = markdown_to_html(md);
        assert!(html.contains("![x](javascript:alert(1))"));
        assert!(!html.contains("<img"));
    }

    // --- Review 2026-10-08 (I4, second entry point): raw HTML pass-through -----
    // A line may START with an allowed tag and still carry another one. Markdown
    // comes from the indexed repository and is rendered by Chromium in the PDF
    // export, so `<div><iframe src="file:///...">` must not survive.

    #[test]
    fn passthrough_lines_with_hidden_active_tags_are_escaped() {
        for line in [
            r#"<div><iframe src="file:///etc/hostname" width="900"></iframe></div>"#,
            r#"<div><img src="file:///etc/passwd"></div>"#,
            r#"<div><img src="&#102;ile:///etc/passwd"></div>"#,
            r#"<div><img src="//attacker.invalid/x.png"></div>"#,
            r#"<div><object data="file:///etc/passwd"></object></div>"#,
            r#"<div><embed src="file:///etc/passwd"></div>"#,
            r#"<details><meta http-equiv="refresh" content="0;url=file:///etc/passwd"></details>"#,
            r#"<div><link rel="stylesheet" href="http://attacker.invalid/x.css"></div>"#,
            r#"<div><svg><image href="file:///etc/passwd"/></svg></div>"#,
            r#"<div style="background:url(file:///etc/passwd)">x</div>"#,
            r#"<div style="background:u\72l(file:///etc/passwd)">x</div>"#,
            r#"<div><img srcset="file:///etc/passwd 1x" src="a.png"></div>"#,
            r#"<div><a href="a" ping="http://attacker.invalid/p">x</a></div>"#,
            r#"<div><iframe srcdoc="<p>x</p>"></iframe></div>"#,
            r#"<div title="never closed"#,
        ] {
            let html = markdown_to_html(&format!("{line}\n"));
            // The whole line must come out as text: no raw tag of any kind.
            assert!(html.contains("&lt;"), "{line}\n=> {html}");
            for active in [
                "<iframe", "<object", "<embed", "<meta", "<link", "<svg", "<div", "<details",
                "<img", "<a ",
            ] {
                assert!(!html.contains(active), "{line}\n=> {html}");
            }
        }
    }

    #[test]
    fn passthrough_keeps_the_small_legitimate_html_subset() {
        let md = concat!(
            "<details>\n<summary>Titre</summary>\n",
            "<div class=\"note\" style=\"margin:12px 0;text-align:center;\"><a href=\"https://example.com/a?x=1&amp;y=2\">lien</a> <img src=\"img/a.png\" alt=\"a\" width=\"40\"></div>\n",
            "<div align=\"center\"><b>gras</b> <code>code</code><br></div>\n",
        );
        let html = markdown_to_html(md);
        assert!(html.contains("<details>"), "{html}");
        assert!(
            html.contains("<div class=\"note\" style=\"margin:12px 0;text-align:center;\">"),
            "{html}"
        );
        assert!(
            html.contains("<a href=\"https://example.com/a?x=1&amp;y=2\">lien</a>"),
            "{html}"
        );
        assert!(
            html.contains("<img src=\"img/a.png\" alt=\"a\" width=\"40\">"),
            "{html}"
        );
        assert!(
            html.contains("<div align=\"center\"><b>gras</b> <code>code</code><br></div>"),
            "{html}"
        );
    }

    // --- Reprise 2: refuse by default, not variant by variant -------------------

    #[test]
    fn html_comment_lines_cannot_smuggle_markup() {
        for line in [
            r#"<!-- --><iframe src="file:///etc/passwd"></iframe><!-- -->"#,
            r#"<!-- --><script>fetch('http://127.0.0.1/x')</script><!-- -->"#,
            r#"<!--><iframe src="file:///etc/passwd"></iframe><!-- -->"#,
            r#"<!---><iframe src="file:///etc/passwd"></iframe><!-- -->"#,
            r#"<!-- x --!><iframe src="file:///etc/passwd"></iframe><!-- -->"#,
            r#"<!-- <img src="file:///etc/passwd"> -->"#,
        ] {
            let html = markdown_to_html(&format!("{line}\n"));
            for active in ["<iframe", "<script", "<img"] {
                assert!(!html.contains(active), "{line}\n=> {html}");
            }
        }
        let ok = markdown_to_html("<!-- une note de rédaction -->\n");
        assert!(ok.contains("<!-- une note de rédaction -->"), "{ok}");
    }

    #[test]
    fn passthrough_style_is_limited_to_plain_declarations() {
        for style in [
            "background:image-set('file:///etc/passwd')",
            "background:-webkit-image-set(\"file:///etc/passwd\" 1x)",
            "background:cross-fade(url(x),y)",
            "content:element(#x)",
            "background:paint(foo)",
            "width:var(--x)",
            "behavior:something",
            "margin:12px 0;position:fixed",
            "color:red;;background:u/**/rl(x)",
        ] {
            let html = markdown_to_html(&format!("<div style=\"{style}\">x</div>\n"));
            assert!(!html.contains("<div"), "{style} => {html}");
        }
        let ok = markdown_to_html("<div style=\"margin:12px 0;text-align:center;color:#334155;width:calc(100% - 4px);background-color:rgb(1,2,3)\">x</div>\n");
        assert!(ok.contains("<div style="), "{ok}");
    }

    #[test]
    fn passthrough_urls_cannot_leave_the_page_or_climb_directories() {
        for line in [
            r#"<div><img src="/etc/passwd"></div>"#,
            r#"<div><img src="../../etc/passwd"></div>"#,
            r#"<div><a href="/../../etc/passwd">x</a></div>"#,
            r#"<div><a href="../../etc/passwd">x</a></div>"#,
            r#"<div><img src="C:/Windows/win.ini"></div>"#,
        ] {
            let html = markdown_to_html(&format!("{line}\n"));
            assert!(
                !html.contains("<img") && !html.contains("<a "),
                "{line}\n=> {html}"
            );
        }
        let ok = markdown_to_html("<div><img src=\"img/a.png\" alt=\"a\"><a href=\"#section\">s</a><a href=\"https://example.com/x\">e</a><img src=\"data:image/png;base64,AAAA\"></div>\n");
        assert!(ok.contains("<img src=\"img/a.png\""), "{ok}");
        assert!(ok.contains("<a href=\"#section\">"), "{ok}");
        assert!(ok.contains("<a href=\"https://example.com/x\">"), "{ok}");
        assert!(ok.contains("data:image/png;base64,AAAA"), "{ok}");
    }
}

#[cfg(test)]
mod review_local_urls {
    use super::*;
    #[test]
    fn markdown_images_and_links_cannot_read_local_paths() {
        for url in [
            "/tmp/pixel.gif",
            "../../tmp/pixel.gif",
            "../secret",
            "//host/x",
            "%2e%2e/secret",
            "images/%2e%2e/%2e%2e/secret",
            "%2ftmp/pixel.gif",
            "images/%252e%252e/secret",
            "file:///tmp/x",
            "C:/secret",
        ] {
            let html = markdown_to_html(&format!("![alt]({url})\n\n[link]({url})"));
            assert!(!html.contains("<img "), "image accepted: {url}: {html}");
            assert!(!html.contains("<a href="), "link accepted: {url}: {html}");
        }
        for url in [
            "images/pixel.png",
            "https://example.invalid/pixel.png",
            "data:image/png;base64,AAAA",
        ] {
            assert!(
                markdown_to_html(&format!("![alt]({url})")).contains("<img "),
                "legitimate {url}"
            );
        }
        assert!(markdown_to_html("[section](#section)").contains("<a href="));
    }
    #[test]
    fn test_table_cell_line_breaks_are_rendered_not_printed() {
        let md =
            "| Module | Fichiers pivots |\n|---|---|\n| Weaver | `A.cs`<br>`B.cs`<br/>`C.cs` |\n";
        let html = markdown_to_html(md);
        assert!(
            html.contains("<code>A.cs</code><br><code>B.cs</code><br><code>C.cs</code>"),
            "line breaks must be real <br> tags: {html}"
        );
        let html = markdown_to_html("| f |\n|---|\n| `Mr.Weaver/IO/Log.cs` |\n");
        assert!(
            html.contains("<code>Mr.Weaver/<wbr>IO/<wbr>Log.cs</code>"),
            "paths in cells must offer a break after each separator: {html}"
        );
        assert!(!html.contains("&lt;br"), "literal <br> printed: {html}");
        // Other tags stay escaped, and a <br> written as code stays literal.
        let html = markdown_to_html("| a |\n|---|\n| <b>x</b> `<br>` |\n");
        assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"));
        assert!(html.contains("<code>&lt;br&gt;</code>"));
    }
}
