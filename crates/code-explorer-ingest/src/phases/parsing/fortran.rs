//! Fortran free form and physical fixed columns (F77). No CPP expansion.
use super::{legacy::*, *};

// Preserve physical line numbers. Fixed-form continuation becomes free-form '&'.
fn free_form(source: &str) -> Result<String, String> {
    let mut lines: Vec<String> = Vec::new();
    let mut previous: Option<usize> = None;
    for (row, line) in source.lines().enumerate() {
        let b = line.as_bytes();
        if b.first()
            .is_some_and(|b| matches!(b, b'c' | b'C' | b'*' | b'!'))
            || line.trim().is_empty()
        {
            lines.push(String::new());
            continue;
        }
        // Only column 6 denotes continuation. Indented CPP is unsupported too.
        if line.trim_start().starts_with('#') && b.get(5) != Some(&b'#') {
            return Err(format!(
                "line {}: CPP directive in fixed form is unsupported",
                row + 1
            ));
        }
        if b.iter().take(6).any(|b| !b.is_ascii() || *b == b'\t') {
            return Err(format!(
                "line {}: non-ASCII/tab in fixed columns 1-6",
                row + 1
            ));
        }
        if b.iter().take(5).any(|b| !b.is_ascii_digit() && *b != b' ') {
            return Err(format!("line {}: invalid fixed-form label", row + 1));
        }
        let body = if line.len() <= 6 {
            ""
        } else {
            // The reader has decoded legacy encodings to UTF-8. Physical
            // columns count characters, not the bytes of the decoded string.
            let end = line.char_indices().nth(72).map_or(line.len(), |(i, _)| i);
            &line[6..end]
        };
        let continuation = b.get(5).is_some_and(|b| !matches!(b, b' ' | b'0'));
        if continuation {
            let Some(prev) = previous else {
                return Err(format!("line {}: orphan continuation", row + 1));
            };
            // Character literal continuation needs blank padding to column 72. Reject
            // rather than change the literal (and potentially invent a procedure).
            let code_end = inline_comment(&lines[prev]).unwrap_or(lines[prev].len());
            let previous_code = &lines[prev][..code_end];
            if previous_code.bytes().filter(|b| *b == b'\'').count() % 2 != 0
                || previous_code.bytes().filter(|b| *b == b'"').count() % 2 != 0
            {
                return Err(format!(
                    "line {}: continued character literal unsupported",
                    row + 1
                ));
            }
            // Inline comments must stay after the continuation marker.
            let offset = inline_comment(&lines[prev]).unwrap_or(lines[prev].len());
            lines[prev].insert_str(offset, " &");
            lines.push(format!("      &{body}"));
        } else {
            lines.push(format!("{} {body}", line.get(..5).unwrap_or("").trim()));
        }
        if !body.trim_start().starts_with('!') {
            previous = Some(row);
        }
    }
    Ok(lines.join("\n") + "\n")
}
fn inline_comment(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        if c == '\'' || c == '"' {
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(c);
            }
        } else if c == '!' && quote.is_none() {
            return Some(i);
        }
    }
    None
}
pub(super) fn parse(file: &FileEntry) -> FileParsed {
    let mut out = empty();
    let ext = std::path::Path::new(&file.path)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let source = if matches!(ext.as_str(), "f" | "for" | "f77") {
        match free_form(&file.content) {
            Ok(s) => s,
            Err(reason) => {
                warn!("Fortran unsupported layout {}: {reason}", file.path);
                out.extracted.legacy.diagnostics.push((
                    file.path.clone(),
                    format!("Fortran unsupported layout: {reason}"),
                ));
                return out;
            }
        }
    } else {
        file.content.clone()
    };
    let mut parser = Parser::new();
    parser
        .set_language(&grammar::get_language(SupportedLanguage::Fortran))
        .expect("vendored Fortran grammar ABI");
    parser.set_timeout_micros(2_000_000);
    let Some(tree) = parser.parse(&source, None) else {
        warn!("Fortran parse timed out: {}", file.path);
        out.extracted
            .legacy
            .diagnostics
            .push((file.path.clone(), "Fortran parse timed out".into()));
        return out;
    };
    if tree.root_node().has_error() {
        out.extracted.legacy.diagnostics.push((
            file.path.clone(),
            "Fortran partial syntax tree; error subtrees skipped".into(),
        ));
        warn!(
            "Fortran partial syntax tree: {}; error subtrees skipped",
            file.path
        );
    }
    out.extracted
        .legacy
        .scopes
        .push(root(file, SupportedLanguage::Fortran));
    visit(tree.root_node(), file, &source, 0, &mut out);
    let scopes: HashMap<_, _> = out
        .extracted
        .legacy
        .scopes
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    for node in &mut out.nodes {
        if let Some(s) = scopes.get(node.id.as_str()) {
            if let Some(parent) = s.parent.as_deref().and_then(|p| scopes.get(p)) {
                node.properties.is_exported = Some(
                    s.public
                        && *parent
                            .visibility
                            .get(&s.name.to_ascii_lowercase())
                            .unwrap_or(&!parent.private_default),
                );
            }
        }
    }
    out
}
fn first_name(n: tree_sitter::Node) -> Option<tree_sitter::Node> {
    if matches!(n.kind(), "identifier" | "name") {
        Some(n)
    } else {
        children(n).into_iter().find_map(first_name)
    }
}
fn emit(
    target: tree_sitter::Node,
    source: &str,
    scope: usize,
    out: &mut FileParsed,
    function: bool,
) {
    // Type-bound calls and procedure pointers have no proven static target here.
    if target.kind() != "identifier" {
        return;
    }
    out.extracted.legacy.calls.push(LegacyCall {
        source: out.extracted.legacy.scopes[scope].id.clone(),
        name: text(target, source).into(),
        receiver: None,
        line: target.start_position().row + 1,
        bare: false,
        function,
    });
}
fn visit(
    n: tree_sitter::Node,
    file: &FileEntry,
    source: &str,
    mut scope: usize,
    out: &mut FileParsed,
) {
    if n.is_error() || n.is_missing() {
        return;
    }
    match n.kind() {
        "comment" | "string_literal" | "preproc_def" | "preproc_function_def" => return,
        "interface" => {
            // Generic dispatch is unsupported, but its name still hides globals.
            if let Some(name) = child(n, "interface_statement")
                .filter(|header| !header.has_error())
                .and_then(|header| child(header, "name"))
            {
                out.extracted.legacy.scopes[scope]
                    .variables
                    .insert(text(name, source).to_ascii_lowercase(), None);
            }
            return;
        }
        "common_statement" => {
            for part in children(n) {
                let declarations = if part.kind() == "variable_group" {
                    children(part)
                } else {
                    vec![part]
                };
                for declaration in declarations {
                    // The COMMON block's own name is a `name`, not a variable.
                    if matches!(
                        declaration.kind(),
                        "identifier" | "sized_declarator" | "coarray_declarator"
                    ) {
                        if let Some(name) = first_name(declaration) {
                            out.extracted.legacy.scopes[scope]
                                .variables
                                .insert(text(name, source).to_ascii_lowercase(), None);
                        }
                    }
                }
            }
            return;
        }
        "derived_type_definition" => {
            if let Some(header) = child(n, "derived_type_statement").filter(|h| !h.has_error()) {
                if let Some(name) = child(header, "type_name") {
                    let name = text(name, source).to_ascii_lowercase();
                    let s = &mut out.extracted.legacy.scopes[scope];
                    s.variables.insert(name.clone(), None);
                    if let Some(access) = header.child_by_field_name("access") {
                        s.visibility
                            .insert(name, text(access, source).eq_ignore_ascii_case("public"));
                    }
                }
            }
            return;
        }
        "module" | "program" | "subroutine" | "function" => {
            let header_kind = format!("{}_statement", n.kind());
            let Some(header) = child(n, &header_kind).filter(|h| !h.has_error()) else {
                return;
            };
            let Some(name) = header
                .child_by_field_name("name")
                .or_else(|| child(header, "name"))
            else {
                return;
            };
            let label = if n.kind() == "module" {
                NodeLabel::Module
            } else {
                NodeLabel::Function
            };
            scope = symbol(
                out,
                file,
                n,
                text(name, source),
                (n.kind(), label),
                scope,
                true,
            );
            if let Some(params) = header.child_by_field_name("parameters") {
                for param in children(params)
                    .into_iter()
                    .filter(|p| p.kind() == "identifier")
                {
                    let name = text(param, source).to_ascii_lowercase();
                    out.extracted.legacy.scopes[scope]
                        .variables
                        .insert(name.clone(), None);
                    out.extracted.legacy.scopes[scope].dummy.insert(name);
                }
            }
        }
        "use_statement" if !n.has_error() => {
            let Some(module) = child(n, "module_name") else {
                return;
            };
            let mut names = HashMap::new();
            let items = child(n, "included_items");
            let parts = items.map(children).unwrap_or_else(|| children(n));
            for part in parts {
                if part.kind() == "use_alias" {
                    if let (Some(local), Some(original)) =
                        (child(part, "local_name"), child(part, "identifier"))
                    {
                        names.insert(
                            text(local, source).to_ascii_lowercase(),
                            text(original, source).to_ascii_lowercase(),
                        );
                    }
                } else if part.kind() == "identifier" {
                    let s = text(part, source).to_ascii_lowercase();
                    names.insert(s.clone(), s);
                }
            }
            let prefix = source
                .get(n.start_byte()..module.start_byte())
                .unwrap_or("")
                .to_ascii_lowercase();
            out.extracted.legacy.scopes[scope].uses.push(Use {
                module: text(module, source).into(),
                only: items.is_some(),
                intrinsic: prefix
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|s| s == "intrinsic"),
                names,
            });
            return;
        }
        "private_statement" | "public_statement" => {
            let public = n.kind() == "public_statement";
            let ids = children(n);
            if ids.is_empty() {
                out.extracted.legacy.scopes[scope].private_default = !public;
            }
            for id in ids.into_iter().filter(|n| n.kind() == "identifier") {
                out.extracted.legacy.scopes[scope]
                    .visibility
                    .insert(text(id, source).to_ascii_lowercase(), public);
            }
            return;
        }
        "variable_declaration" | "variable_modification" => {
            let raw = text(n, source).to_ascii_lowercase();
            let external = raw
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|s| s == "external");
            let access = children(n).into_iter().find_map(|a| {
                let value = text(a, source);
                if a.kind() == "type_qualifier"
                    && (value.eq_ignore_ascii_case("private")
                        || value.eq_ignore_ascii_case("public"))
                {
                    Some(value.eq_ignore_ascii_case("public"))
                } else {
                    None
                }
            });
            let mut cursor = n.walk();
            let decls: Vec<_> = n
                .children_by_field_name("declarator", &mut cursor)
                .collect();
            for decl in decls {
                if let Some(id) = first_name(decl) {
                    let name = text(id, source).to_ascii_lowercase();
                    let s = &mut out.extracted.legacy.scopes[scope];
                    if let Some(public) = access {
                        s.visibility.insert(name.clone(), public);
                    }
                    if external && !s.dummy.contains(&name) {
                        s.variables.remove(&name);
                        s.externals.insert(name);
                    } else {
                        s.variables.insert(name, None);
                    }
                }
            }
            return;
        }
        "include_statement" | "preproc_include" => {
            let path = n
                .child_by_field_name("path")
                .or_else(|| child(n, "string_literal"));
            if let Some(path) = path.filter(|p| p.kind() == "string_literal") {
                out.extracted.legacy.includes.push((
                    file.path.clone(),
                    text(path, source).trim_matches(['\'', '"']).into(),
                ));
            }
            return;
        }
        "subroutine_call" => {
            if let Some(target) = n.child_by_field_name("subroutine") {
                emit(target, source, scope, out, false);
            }
            for arg in children(n)
                .into_iter()
                .filter(|n| n.kind() == "argument_list")
            {
                visit(arg, file, source, scope, out);
            }
            return;
        }
        "call_expression" => {
            if let Some(target) = n.named_child(0) {
                emit(target, source, scope, out, true);
            }
            for arg in children(n)
                .into_iter()
                .filter(|n| n.kind() == "argument_list")
            {
                visit(arg, file, source, scope, out);
            }
            return;
        }
        "assignment_statement" => {
            if let Some(rhs) = n.child_by_field_name("right") {
                visit(rhs, file, source, scope, out);
            }
            return;
        }
        _ => {}
    }
    for child in children(n) {
        visit(child, file, source, scope, out);
    }
}
