//! Experimental fixed-format COBOL extraction. No preprocessor or runtime emulation.
use super::*;

#[derive(Clone)]
struct Scope {
    owner: String,
    program: String,
    section: Option<String>,
}

struct Paragraph {
    id: String,
    name: String,
    program: String,
    section: Option<String>,
}

fn text<'a>(node: tree_sitter::Node, file: &'a FileEntry) -> &'a str {
    node.utf8_text(file.content.as_bytes()).unwrap_or("")
}

// Keep original AST positions; remove fixed-format sequence/identification areas
// only when inspecting hidden keyword tokens across physical continuation lines.
fn source_area(node: tree_sitter::Node, file: &FileEntry) -> String {
    let start = node.start_position();
    let end = node.end_position();
    file.content
        .lines()
        .enumerate()
        .skip(start.row)
        .take(end.row - start.row + 1)
        .filter_map(|(row, line)| {
            let bytes = line.as_bytes();
            if bytes
                .get(6)
                .is_some_and(|c| matches!(c, b'*' | b'/' | b'D' | b'd'))
            {
                return None;
            }
            let first = if row == start.row {
                start.column.max(7)
            } else {
                7
            };
            let last = if row == end.row {
                end.column.min(72)
            } else {
                72
            }
            .min(line.len());
            line.get(first..last)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn child<'a>(node: tree_sitter::Node<'a>, kind: &str) -> Option<tree_sitter::Node<'a>> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).find(|n| n.kind() == kind);
    found
}

fn name(node: tree_sitter::Node, file: &FileEntry) -> Option<String> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|n| matches!(n.kind(), "WORD" | "numeric_name" | "entry_name"))
        .map(|n| text(n, file).to_ascii_uppercase());
    found
}

fn edge(source: &str, target: &str, kind: RelationshipType, reason: &str) -> GraphRelationship {
    GraphRelationship {
        id: format!("cobol_{}_{}_{}", kind.as_str(), source, target),
        source_id: source.into(),
        target_id: target.into(),
        rel_type: kind,
        confidence: 1.0,
        reason: reason.into(),
        step: None,
    }
}

fn symbol(
    out: &mut FileParsed,
    file: &FileEntry,
    ast: tree_sitter::Node,
    name: String,
    label: NodeLabel,
    kind: &str,
    parent: &str,
) -> String {
    // Include location: same-named paragraphs in different sections must not collapse.
    let id = generate_id(
        label.as_str(),
        &format!("{}:{}:{}", file.path, ast.start_byte(), name),
    );
    out.nodes.push(GraphNode {
        id: id.clone(),
        label,
        properties: NodeProperties {
            name,
            file_path: file.path.clone(),
            language: Some(SupportedLanguage::Cobol),
            start_line: Some(ast.start_position().row as u32 + 1),
            end_line: Some(ast.end_position().row as u32 + 1),
            is_exported: Some(kind == "program"),
            description: Some(format!("COBOL {kind} (experimental, fixed format)")),
            ..Default::default()
        },
    });
    out.relationships.push(edge(
        parent,
        &id,
        RelationshipType::Defines,
        "COBOL declaration",
    ));
    id
}

fn unresolved(out: &mut FileParsed, owner: &str, message: String) {
    if let Some(node) = out.nodes.iter_mut().find(|n| n.id == owner) {
        node.properties
            .ambiguous_calls
            .get_or_insert_with(Vec::new)
            .push(message);
    }
}

fn fixed_format(content: &str) -> Result<(), String> {
    // The scanner skips the sequence area, including alphanumeric change markers.
    // Validate physical columns and the indicator, not the contents of a sequence.
    for (row, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let b = line.as_bytes();
        if let Some(column) = b.iter().take(7).position(|c| *c == b'\t') {
            return Err(format!(
                "line {}, column {}: tab in sequence/indicator area; physical fixed columns required",
                row + 1, column + 1
            ));
        }
        if b.iter()
            .take(6)
            .any(|c| !c.is_ascii() || c.is_ascii_control())
        {
            return Err(format!(
                "line {}: non-ASCII/control character in sequence area",
                row + 1
            ));
        }
        // A short line contains only sequence information, never executable code.
        if b.len() > 6 && !matches!(b[6], b' ' | b'-' | b'*' | b'/' | b'D' | b'd') {
            return Err(format!(
                "line {}, column 7: invalid fixed-format indicator {:?}; free format is unsupported",
                row + 1, char::from(b[6])
            ));
        }
    }
    Ok(())
}

pub(super) fn parse(file: &FileEntry) -> FileParsed {
    let mut out = FileParsed::default();
    if let Err(reason) = fixed_format(&file.content) {
        warn!(
            "COBOL fixed-format prototype: unsupported source layout in {}: {reason}",
            file.path
        );
        return out;
    }
    let mut parser = Parser::new();
    if let Err(error) = parser.set_language(&grammar::get_language(SupportedLanguage::Cobol)) {
        warn!("COBOL grammar unavailable for {}: {error}", file.path);
        return out;
    }
    parser.set_timeout_micros(2_000_000);
    let Some(tree) = parser.parse(&file.content, None) else {
        warn!("COBOL parse timed out for {}", file.path);
        return out;
    };
    if tree.root_node().has_error() {
        warn!(
            "COBOL partial syntax tree in {}; error subtrees are not extracted",
            file.path
        );
    }
    let file_id = generate_id("File", &file.path);
    let scope = Scope {
        owner: file_id.clone(),
        program: file_id.clone(),
        section: None,
    };
    let mut active_scope = scope;
    let mut todo = vec![tree.root_node()];
    let mut paragraphs: Vec<Paragraph> = vec![];
    let mut performs = vec![];
    while let Some(ast) = todo.pop() {
        // The upstream grammar can emit sentence siblings after an empty paragraph.
        // COBOL ownership follows source order until the next paragraph/section.
        let mut scope = active_scope.clone();
        if ast.is_error() || ast.is_missing() {
            continue;
        }
        match ast.kind() {
            "program_definition" => {
                let header = child(ast, "identification_division")
                    .and_then(|n| child(n, "program_id_paragraph"));
                if let Some(header) = header.filter(|n| !n.has_error()) {
                    if let Some(n) = name(header, file) {
                        let id = symbol(
                            &mut out,
                            file,
                            ast,
                            n,
                            NodeLabel::Function,
                            "program",
                            &file_id,
                        );
                        scope = Scope {
                            owner: id.clone(),
                            program: id,
                            section: None,
                        };
                    }
                }
            }
            "paragraph" | "section" => {
                if let Some(n) = name(ast, file) {
                    let id = symbol(
                        &mut out,
                        file,
                        ast,
                        n.clone(),
                        NodeLabel::Function,
                        ast.kind(),
                        if ast.kind() == "section" {
                            &scope.program
                        } else {
                            scope.section.as_deref().unwrap_or(&scope.program)
                        },
                    );
                    let section = if ast.kind() == "section" {
                        Some(id.clone())
                    } else {
                        scope.section.clone()
                    };
                    paragraphs.push(Paragraph {
                        id: id.clone(),
                        name: n,
                        program: scope.program.clone(),
                        section: section.clone(),
                    });
                    scope.owner = id;
                    scope.section = section;
                }
            }
            "data_description" if !ast.has_error() => {
                if let Some(n) = name(ast, file).filter(|n| n != "FILLER") {
                    symbol(
                        &mut out,
                        file,
                        ast,
                        n,
                        NodeLabel::Variable,
                        "data item",
                        &scope.owner,
                    );
                }
            }
            "perform_statement" if !ast.has_error() => {
                // Case-insensitive keyword regexes in this grammar are hidden tokens.
                // Read the range marker from the already parsed statement's source area.
                let statement = source_area(ast, file);
                let range = statement
                    .split_ascii_whitespace()
                    .nth(2)
                    .is_some_and(|word| {
                        word.eq_ignore_ascii_case("THRU") || word.eq_ignore_ascii_case("THROUGH")
                    });
                if range {
                    unresolved(
                        &mut out,
                        &scope.owner,
                        format!(
                            "PERFORM range not expanded at {}:{}",
                            file.path,
                            ast.start_position().row + 1
                        ),
                    );
                } else if let Some(n) = name(ast, file) {
                    performs.push((scope.clone(), n, ast.start_position().row + 1));
                }
            }
            "call_statement" if !ast.has_error() => {
                let mut cursor = ast.walk();
                let target = ast
                    .named_children(&mut cursor)
                    .find(|n| n.kind() != "comment");
                if let Some(target) = target.filter(|n| n.kind() == "string_literal") {
                    let raw = text(target, file);
                    let literal = raw.trim_matches(['\'', '"']);
                    // Do not guess continued/escaped literals or procedure-pointer targets.
                    if !literal.is_empty()
                        && literal
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                    {
                        out.extracted.calls.push(ExtractedCall {
                            file_path: file.path.clone(),
                            called_name: literal.into(),
                            source_id: scope.owner.clone(),
                            arg_count: None,
                            call_form: CallForm::Free,
                            receiver_name: None,
                            receiver_type_name: None,
                            start_byte: Some(ast.start_byte()),
                        });
                    } else {
                        unresolved(
                            &mut out,
                            &scope.owner,
                            format!(
                                "CALL literal not resolved at line {}",
                                ast.start_position().row + 1
                            ),
                        );
                    }
                } else {
                    unresolved(
                        &mut out,
                        &scope.owner,
                        format!(
                            "Dynamic CALL not resolved at line {}",
                            ast.start_position().row + 1
                        ),
                    );
                }
            }
            "copy_statement" if !ast.has_error() => {
                let mut cursor = ast.walk();
                let complex = ast
                    .named_children(&mut cursor)
                    .any(|n| n.kind() == "replacing_clause")
                    || source_area(ast, file).split_ascii_whitespace().any(|word| {
                        word.eq_ignore_ascii_case("OF") || word.eq_ignore_ascii_case("IN")
                    });
                if !complex {
                    let target = name(ast, file).or_else(|| {
                        child(ast, "string_literal")
                            .map(|n| text(n, file).trim_matches(['\'', '"']).to_string())
                    });
                    if let Some(target) = target {
                        out.extracted.imports.push(ExtractedImport {
                            file_path: file.path.clone(),
                            raw_import_path: target,
                            binding_text: None,
                            language: "cobol".into(),
                            type_only: false,
                        });
                    }
                }
            }
            _ => {}
        }
        let mut cursor = ast.walk();
        let children: Vec<_> = ast.named_children(&mut cursor).collect();
        active_scope = scope;
        todo.extend(children.into_iter().rev());
    }
    // Preserve useful source spans even when the AST paragraph contains only its label.
    let boundaries: Vec<_> = out
        .nodes
        .iter()
        .filter(|n| n.label == NodeLabel::Function)
        .map(|n| {
            (
                n.properties.start_line.unwrap_or(1),
                n.properties.description.clone().unwrap_or_default(),
            )
        })
        .collect();
    for n in out
        .nodes
        .iter_mut()
        .filter(|n| n.label == NodeLabel::Function && n.properties.is_exported != Some(true))
    {
        let start = n.properties.start_line.unwrap_or(1);
        let section = n
            .properties
            .description
            .as_deref()
            .unwrap_or("")
            .starts_with("COBOL section");
        n.properties.end_line = Some(
            boundaries
                .iter()
                .filter(|(line, kind)| {
                    *line > start && (!section || kind.starts_with("COBOL section"))
                })
                .map(|(line, _)| line - 1)
                .min()
                .unwrap_or(file.content.lines().count() as u32),
        );
    }
    for (scope, target, line) in performs {
        let candidates: Vec<_> = paragraphs
            .iter()
            .filter(|p| p.program == scope.program && p.name == target)
            .collect();
        // Unqualified duplicate paragraph names are not resolved by guesswork.
        let local: Vec<_> = candidates
            .iter()
            .filter(|p| p.section == scope.section)
            .copied()
            .collect();
        let candidates = if local.len() == 1 { local } else { candidates };
        if candidates.len() == 1 {
            out.relationships.push(edge(
                &scope.owner,
                &candidates[0].id,
                RelationshipType::Calls,
                &format!("COBOL PERFORM @ {}:{line}", file.path),
            ));
        } else {
            unresolved(
                &mut out,
                &scope.owner,
                format!(
                    "PERFORM {target}: {} candidates at line {line}",
                    candidates.len()
                ),
            );
        }
    }
    out
}

/// PROGRAM-ID candidates are collected once per resolution phase. Keep duplicates:
/// ambiguous programs must never be resolved to an arbitrary first match.
#[derive(Default)]
pub(crate) struct ProgramIndex(std::collections::HashMap<String, Vec<String>>);

impl ProgramIndex {
    pub(crate) fn build(graph: &KnowledgeGraph) -> Self {
        let mut index = Self::default();
        for node in graph.iter_nodes().filter(|n| {
            n.label == NodeLabel::Function
                && n.properties.language == Some(SupportedLanguage::Cobol)
                && n.properties.is_exported == Some(true)
        }) {
            index
                .0
                .entry(node.properties.name.to_ascii_uppercase())
                .or_default()
                .push(node.id.clone());
        }
        index
    }
}

pub(crate) fn resolve_static_call(
    graph: &mut KnowledgeGraph,
    call: &ExtractedCall,
    index: &ProgramIndex,
) -> bool {
    let candidates = index
        .0
        .get(&call.called_name.to_ascii_uppercase())
        .map(Vec::as_slice)
        .unwrap_or_default();
    if candidates.len() == 1 {
        graph.add_relationship(edge(
            &call.source_id,
            &candidates[0],
            RelationshipType::Calls,
            "COBOL literal CALL to unique PROGRAM-ID",
        ));
        return true;
    } else if let Some(node) = graph.get_node_mut(&call.source_id) {
        node.properties
            .ambiguous_calls
            .get_or_insert_with(Vec::new)
            .push(format!(
                "COBOL CALL {}: {} PROGRAM-ID candidates",
                call.called_name,
                candidates.len()
            ));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::fixed_format;

    #[test]
    fn layout_diagnostics_locate_tabs_and_free_format() {
        assert!(fixed_format("CR0001 IDENTIFICATION DIVISION.\nABCDEF\n").is_ok());
        let tab = fixed_format("       01 A PIC X.\n  \t    01 B PIC X.\n").unwrap_err();
        assert!(tab.contains("line 2, column 3: tab"), "{tab}");
        let free = fixed_format("identification division.\n").unwrap_err();
        assert!(
            free.contains("line 1, column 7: invalid fixed-format indicator"),
            "{free}"
        );
    }
}
