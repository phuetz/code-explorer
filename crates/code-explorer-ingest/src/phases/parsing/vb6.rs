//! VB6 and classic VBA. Form designer records are syntax, never executable code.
use super::{legacy::*, *};

pub(super) fn parse(file: &FileEntry) -> FileParsed {
    let mut out = empty();
    // .ctl also denotes DB2/IDCAMS control files. A VB6 control export has an
    // explicit VERSION header; do not invent a module for arbitrary control text.
    if file.path.to_ascii_lowercase().ends_with(".ctl")
        && !file
            .content
            .lines()
            .take(4)
            .any(|line| line.trim().eq_ignore_ascii_case("VERSION 5.00"))
    {
        return out;
    }
    let mut parser = Parser::new();
    parser
        .set_language(&grammar::get_language(SupportedLanguage::Vb6))
        .expect("vendored VB6 grammar ABI");
    let Some(mut tree) = parse_with_budget(&mut parser, &file.content, Duration::from_secs(2))
    else {
        warn!("VB6 parse timed out: {}", file.path);
        return out;
    };
    // Both dialects use the same field contract. Retry VBA on a partial VB6
    // tree, retaining whichever has fewer syntax error nodes (no text heuristic).
    if tree.root_node().has_error() {
        parser
            .set_language(&tree_sitter_vb6::VBA.into())
            .expect("vendored VBA grammar ABI");
        if let Some(vba) = parse_with_budget(&mut parser, &file.content, Duration::from_secs(2)) {
            if error_count(vba.root_node()) < error_count(tree.root_node()) {
                tree = vba;
            }
        }
    }
    // .cls is shared with Apex and LaTeX. Require evidence of a VB export,
    // including minimal VBA exports that only carry Attribute VB_Name.
    if file.path.to_ascii_lowercase().ends_with(".cls") {
        let header = file
            .content
            .lines()
            .take(4)
            .any(|line| line.trim().eq_ignore_ascii_case("VERSION 1.0 CLASS"));
        let named_export = children(tree.root_node()).into_iter().any(|n| {
            n.kind() == "attribute_statement"
                && !n.has_error()
                && n.child_by_field_name("name")
                    .is_some_and(|name| text(name, &file.content).eq_ignore_ascii_case("VB_Name"))
                && n.child_by_field_name("value")
                    .is_some_and(|v| v.kind() == "string_literal")
        });
        if !header && !named_export {
            out.extracted.legacy.diagnostics.push((
                file.path.clone(),
                "VB6 .cls ignored: missing VERSION 1.0 CLASS or Attribute VB_Name export header"
                    .into(),
            ));
            return out;
        }
    }
    if tree.root_node().has_error() {
        warn!(
            "VB6 partial syntax tree: {}; error subtrees skipped",
            file.path
        );
    }
    out.extracted
        .legacy
        .scopes
        .push(root(file, SupportedLanguage::Vb6));
    let module_name = children(tree.root_node())
        .into_iter()
        .filter(|n| n.kind() == "attribute_statement")
        .find_map(|n| {
            let name = n.child_by_field_name("name")?;
            if !text(name, &file.content).eq_ignore_ascii_case("VB_Name") {
                return None;
            }
            n.child_by_field_name("value")
                .map(|v| text(v, &file.content).trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| {
            std::path::Path::new(&file.path)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let ext = std::path::Path::new(&file.path)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let (kind, label) = match ext.as_str() {
        "cls" => ("class", NodeLabel::Class),
        "frm" | "ctl" => ("form", NodeLabel::Class),
        _ => ("module", NodeLabel::Module),
    };
    let module = symbol(
        &mut out,
        file,
        tree.root_node(),
        &module_name,
        (kind, label),
        0,
        true,
    );
    visit(tree.root_node(), file, module, &mut out);
    out
}
fn call_target(n: tree_sitter::Node, source: &str) -> Option<(String, Option<String>)> {
    match n.kind() {
        "identifier" => Some((text(n, source).to_owned(), None)),
        "qualified_member_expression" => {
            let recv = n.child_by_field_name("receiver")?;
            if recv.kind() != "identifier" {
                return None;
            }
            // Bang/default properties require runtime semantics.
            if text(n, source).contains('!') {
                return None;
            }
            Some((
                text(n.child_by_field_name("member")?, source).into(),
                Some(text(recv, source).into()),
            ))
        }
        _ => None,
    }
}
fn emit(n: tree_sitter::Node, file: &FileEntry, scope: usize, out: &mut FileParsed, bare: bool) {
    if let Some((name, receiver)) = call_target(n, &file.content) {
        out.extracted.legacy.calls.push(LegacyCall {
            source: out.extracted.legacy.scopes[scope].id.clone(),
            name,
            receiver,
            line: n.start_position().row + 1,
            bare,
            function: false,
        });
    }
}
fn visit(n: tree_sitter::Node, file: &FileEntry, mut scope: usize, out: &mut FileParsed) {
    if n.is_error() || n.is_missing() {
        return;
    }
    match n.kind() {
        "declare_sub_statement" | "declare_function_statement" => {
            if let Some(name) = n.child_by_field_name("name") {
                out.extracted.legacy.scopes[scope]
                    .variables
                    .insert(text(name, &file.content).to_ascii_lowercase(), None);
            }
            return;
        }
        "attribute_statement"
        | "frm_begin_block"
        | "frm_property_statement"
        | "frm_begin_property_block"
        | "declare_statement"
        | "declare_declaration"
        | "type_declaration"
        | "enum_declaration"
        | "comment"
        | "string_literal" => return,
        "sub_declaration"
        | "function_declaration"
        | "property_get_declaration"
        | "property_let_declaration"
        | "property_set_declaration" => {
            let Some(name) = n.child_by_field_name("name").filter(|n| !n.has_error()) else {
                return;
            };
            let public = n
                .child_by_field_name("visibility")
                .is_none_or(|v| !text(v, &file.content).eq_ignore_ascii_case("private"));
            let kind = n.kind().trim_end_matches("_declaration");
            scope = symbol(
                out,
                file,
                n,
                text(name, &file.content),
                (kind, NodeLabel::Function),
                scope,
                public,
            );
            if let Some(params) = n.child_by_field_name("parameters") {
                visit(params, file, scope, out);
            }
            if let Some(body) = n.child_by_field_name("body") {
                visit(body, file, scope, out);
            }
            return;
        }
        "conditional_sub_declaration"
        | "conditional_function_declaration"
        | "conditional_property_declaration" => {
            // The condition is unknown: do not guess which signature/body is active.
            return;
        }
        "variable_declarator" | "parameter" | "const_declarator" => {
            if let Some(name) = n.child_by_field_name("name") {
                let ty = n
                    .child_by_field_name("type")
                    .and_then(|t| t.child_by_field_name("type"))
                    .map(|t| text(t, &file.content).to_string())
                    .filter(|t| t.chars().all(|c| c.is_alphanumeric() || c == '_'));
                let ty = if n.child_by_field_name("bounds").is_some() {
                    None
                } else {
                    ty
                };
                out.extracted.legacy.scopes[scope]
                    .variables
                    .insert(text(name, &file.content).to_ascii_lowercase(), ty);
            }
            return;
        }
        "call_statement" | "call_expression" => {
            let field = if n.kind() == "call_statement" {
                "callee"
            } else {
                "function"
            };
            if let Some(callee) = n.child_by_field_name(field) {
                if !callee.has_error() {
                    emit(callee, file, scope, out, false);
                }
                if callee.kind() == "call_expression" {
                    visit(callee, file, scope, out);
                }
            }
            if let Some(args) = n.child_by_field_name("arguments") {
                visit(args, file, scope, out);
            }
            return;
        }
        "assignment_statement" => {
            // Assignment to a function name is a return value, not a recursive call.
            if let Some(rhs) = n.child_by_field_name("right") {
                visit(rhs, file, scope, out);
            }
            return;
        }
        "identifier" | "qualified_member_expression" => {
            // Traversal only reaches expression positions: declarations/targets are pruned above.
            if matches!(
                out.extracted.legacy.scopes[scope].kind.as_str(),
                "sub" | "function" | "property_get" | "property_let" | "property_set"
            ) {
                emit(n, file, scope, out, true);
            }
            return;
        }
        "as_type_clause"
        | "new_expression"
        | "addressof_expression"
        | "end_sub_statement"
        | "end_function_statement"
        | "end_property_statement" => return,
        _ => {}
    }
    for child in children(n) {
        visit(child, file, scope, out);
    }
}

fn error_count(root: tree_sitter::Node) -> usize {
    let mut todo = vec![root];
    let mut errors = 0;
    while let Some(n) = todo.pop() {
        if n.is_error() || n.is_missing() {
            errors += 1;
        }
        if n.has_error() {
            todo.extend(children(n));
        }
    }
    errors
}
