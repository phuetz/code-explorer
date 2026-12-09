use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::{
    GraphNode, GraphRelationship, NodeLabel, NodeProperties, RelationshipType,
};
use code_explorer_core::id::generate_id;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Parser, Point, Query, QueryCursor, Range, Tree};

use crate::grammar;
use crate::phases::structure::FileEntry;

type Complexity = fn(Node<'_>, &[u8]) -> u32;

pub(super) fn parse(
    file: &FileEntry,
    language: SupportedLanguage,
    complexity: Complexity,
) -> (Vec<GraphNode>, Vec<GraphRelationship>) {
    static SCALA_QUERY: OnceLock<Result<Query, tree_sitter::QueryError>> = OnceLock::new();
    static SQL_QUERY: OnceLock<Result<Query, tree_sitter::QueryError>> = OnceLock::new();
    static HCL_QUERY: OnceLock<Result<Query, tree_sitter::QueryError>> = OnceLock::new();
    let cache = match language {
        SupportedLanguage::Scala => &SCALA_QUERY,
        SupportedLanguage::Sql => &SQL_QUERY,
        SupportedLanguage::Hcl => &HCL_QUERY,
        _ => unreachable!(),
    };
    let grammar = grammar::get_language(language);
    let mut parser = Parser::new();
    if let Err(error) = parser.set_language(&grammar) {
        tracing::warn!(path = file.path, %error, "Cannot load grammar");
        return Default::default();
    }
    let query = cache.get_or_init(|| {
        let provider = code_explorer_lang::registry::get_provider(language);
        Query::new(&grammar, provider.tree_sitter_queries())
    });
    let Ok(query) = query else {
        tracing::warn!(path = file.path, ?query, "Cannot compile symbol queries");
        return Default::default();
    };
    match language {
        SupportedLanguage::Scala => {
            let Some(tree) = parser.parse(&file.content, None) else {
                return Default::default();
            };
            let source = file.content.as_bytes();
            let mut graph = FileGraph::new(file, language, complexity, source);
            let matches = file_matches(query, tree.root_node(), source);
            index_scala(tree.root_node(), matches, &mut graph);
            (graph.nodes, graph.edges)
        }
        SupportedLanguage::Sql => parse_sql(file, &mut parser, query, complexity),
        SupportedLanguage::Hcl => {
            let Some(tree) = parser.parse(&file.content, None) else {
                return Default::default();
            };
            let source = file.content.as_bytes();
            let mut graph = FileGraph::new(file, language, complexity, source);
            let matches = file_matches(query, tree.root_node(), source);
            index_hcl(matches, &mut graph);
            (graph.nodes, graph.edges)
        }
        _ => unreachable!(),
    }
}

#[derive(Clone, Copy)]
struct Matched<'tree> {
    syntax: Node<'tree>,
    name: Node<'tree>,
}

#[derive(Default)]
struct FileMatches<'tree> {
    definitions: Vec<Matched<'tree>>,
    calls: Vec<Matched<'tree>>,
}

fn file_matches<'tree>(query: &Query, root: Node<'tree>, source: &[u8]) -> FileMatches<'tree> {
    let mut result = FileMatches::default();
    collect_matches(query, root, source, &mut result);
    result.sort();
    result
}

fn collect_matches<'tree>(
    query: &Query,
    root: Node<'tree>,
    source: &[u8],
    result: &mut FileMatches<'tree>,
) {
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, root, source);
    while let Some(hit) = matches.next() {
        let mut name = None;
        let mut symbol = None;
        for capture in hit.captures {
            match query.capture_names()[capture.index as usize] {
                "name" => name = Some(capture.node),
                role => symbol = Some((role, capture.node)),
            }
        }
        if let (Some(name), Some((role, syntax))) = (name, symbol) {
            let matched = Matched { syntax, name };
            match role {
                "definition" => result.definitions.push(matched),
                "call" => result.calls.push(matched),
                _ => {}
            }
        }
    }
}

impl FileMatches<'_> {
    /// Containers must be indexed before their nested declarations.
    fn sort(&mut self) {
        self.definitions
            .sort_by_key(|matched| matched.syntax.start_byte());
    }
}

struct FileGraph<'a> {
    path: &'a str,
    source: &'a [u8],
    file_id: String,
    language: SupportedLanguage,
    complexity: Complexity,
    nodes: Vec<GraphNode>,
    edges: Vec<GraphRelationship>,
    ids: HashSet<String>,
}

impl<'a> FileGraph<'a> {
    fn new(
        file: &'a FileEntry,
        language: SupportedLanguage,
        complexity: Complexity,
        source: &'a [u8],
    ) -> Self {
        Self {
            path: &file.path,
            source,
            file_id: generate_id("File", &file.path),
            language,
            complexity,
            nodes: Vec::new(),
            edges: Vec::new(),
            ids: HashSet::new(),
        }
    }

    fn define(
        &mut self,
        label: NodeLabel,
        name: &str,
        qualified: &str,
        syntax: Node<'_>,
    ) -> String {
        let mut id = generate_id(label.as_str(), &format!("{}:{qualified}", self.path));
        if !self.ids.insert(id.clone()) {
            // Overloads and companion objects can contribute distinct declarations.
            id.push_str(&format!("@{}", syntax.start_byte()));
            if !self.ids.insert(id.clone()) {
                return id;
            }
        }
        self.nodes.push(GraphNode {
            id: id.clone(),
            label,
            properties: NodeProperties {
                name: name.to_owned(),
                file_path: self.path.to_owned(),
                language: Some(self.language),
                start_line: Some(syntax.start_position().row as u32 + 1),
                end_line: Some(syntax.end_position().row as u32 + 1),
                is_exported: Some(false),
                is_test: code_explorer_core::test_paths::is_test_path(self.path).then_some(true),
                complexity: matches!(label, NodeLabel::Function | NodeLabel::Method)
                    .then(|| (self.complexity)(syntax, self.source)),
                ..Default::default()
            },
        });
        self.relationship(
            RelationshipType::Defines,
            &self.file_id.clone(),
            &id,
            "ast".into(),
        );
        id
    }

    fn relationship(&mut self, kind: RelationshipType, source: &str, target: &str, reason: String) {
        let id = format!("{}_{source}_{target}", kind.as_str().to_ascii_lowercase());
        if self.ids.insert(id.clone()) {
            self.edges.push(GraphRelationship {
                id,
                source_id: source.to_owned(),
                target_id: target.to_owned(),
                rel_type: kind,
                confidence: 1.0,
                reason,
                step: None,
            });
        }
    }

    fn call(&mut self, source: &str, target: &str, syntax: Node<'_>) {
        let reason = format!(
            "same-file @ {}:{}",
            self.path,
            syntax.start_position().row + 1
        );
        self.relationship(RelationshipType::Calls, source, target, reason);
    }
}

fn ancestors(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(node.parent(), Node::parent)
}

/// Pre-order walk of `node` and all its descendants.
fn subtree(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut stack = vec![node];
    std::iter::from_fn(move || {
        let node = stack.pop()?;
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
        Some(node)
    })
}

/// Index declarations in the file's outermost HCL body. Nested blocks such as
/// `dynamic` and `content` are configuration inside their owner, not resources.
fn index_hcl(matches: FileMatches<'_>, graph: &mut FileGraph<'_>) {
    for matched in matches.definitions {
        let block = matched.syntax;
        if block.has_error()
            || block.named_child(0) != Some(matched.name)
            || !block.parent().is_some_and(|body| {
                body.kind() == "body"
                    && body
                        .parent()
                        .is_some_and(|root| root.kind() == "config_file")
            })
        {
            continue;
        }
        let Ok(kind) = matched.name.utf8_text(graph.source) else {
            continue;
        };
        let mut cursor = block.walk();
        let children: Vec<_> = block.named_children(&mut cursor).collect();
        let mut labels = Vec::new();
        let mut invalid_label = false;
        for child in children.iter().skip(1) {
            if !matches!(child.kind(), "string_lit" | "identifier") {
                break;
            }
            let Ok(raw) = child.utf8_text(graph.source) else {
                invalid_label = true;
                break;
            };
            let label = if child.kind() == "string_lit" {
                let Some(label) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
                    invalid_label = true;
                    break;
                };
                label
            } else {
                raw
            };
            if label.is_empty() || label.contains(['\\', '$', '%']) {
                invalid_label = true;
                break;
            }
            labels.push(label);
        }
        if invalid_label {
            continue;
        }
        if kind == "locals" && labels.is_empty() {
            if let Some(body) = children.iter().find(|child| child.kind() == "body") {
                let mut cursor = body.walk();
                for attribute in body.named_children(&mut cursor) {
                    if attribute.kind() != "attribute" || attribute.has_error() {
                        continue;
                    }
                    let Some(name) = attribute.named_child(0) else {
                        continue;
                    };
                    if name.kind() != "identifier" {
                        continue;
                    }
                    if let Ok(name) = name.utf8_text(graph.source) {
                        let address = format!("local.{name}");
                        graph.define(NodeLabel::Variable, &address, &address, attribute);
                    }
                }
            }
            continue;
        }
        let (label, address) = match (kind, labels.as_slice()) {
            ("resource", [resource_type, name]) => {
                (NodeLabel::CodeElement, format!("{resource_type}.{name}"))
            }
            ("data", [resource_type, name]) => (
                NodeLabel::CodeElement,
                format!("data.{resource_type}.{name}"),
            ),
            ("variable", [name]) => (NodeLabel::Variable, format!("var.{name}")),
            ("output", [name]) => (NodeLabel::Variable, format!("output.{name}")),
            ("module", [name]) => (NodeLabel::Module, format!("module.{name}")),
            // Incorrect Terraform declarations must not be reinterpreted as
            // generic HCL blocks.
            ("resource" | "data" | "variable" | "output" | "module", _) => continue,
            (_, _) => {
                let mut parts = vec![kind];
                parts.extend(labels);
                (NodeLabel::CodeElement, parts.join("."))
            }
        };
        graph.define(label, &address, &address, block);
    }
}

// ---------------------------------------------------------------------------
// Scala
// ---------------------------------------------------------------------------

fn scala_label(kind: &str) -> Option<NodeLabel> {
    Some(match kind {
        "package_clause" => NodeLabel::Namespace,
        "object_definition" | "package_object" => NodeLabel::Module,
        "class_definition" => NodeLabel::Class,
        "trait_definition" => NodeLabel::Trait,
        "enum_definition" => NodeLabel::Enum,
        "function_declaration" | "function_definition" => NodeLabel::Function,
        _ => return None,
    })
}

fn scala_owner(node: Node<'_>) -> bool {
    matches!(
        scala_label(node.kind()),
        Some(NodeLabel::Class | NodeLabel::Trait | NodeLabel::Enum | NodeLabel::Module)
    )
}

/// Body of `new T { ... }`: members belong to an unnamed class, not to the
/// enclosing declaration.
fn scala_anonymous_template(node: Node<'_>) -> bool {
    node.kind() == "template_body"
        && node
            .parent()
            .is_some_and(|parent| parent.kind() == "instance_expression")
}

fn scala_scope(node: Node<'_>) -> bool {
    scala_label(node.kind()).is_some()
        || scala_anonymous_template(node)
        || matches!(
            node.kind(),
            "compilation_unit"
                | "block"
                | "indented_block"
                | "lambda_expression"
                | "case_clause"
                | "for_expression"
                | "extension_definition"
        )
}

fn scala_scopes(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    ancestors(node).filter(|node| scala_scope(*node))
}

/// Names introduced by parameters, patterns, generators and value
/// definitions, keyed by the scope where they hide outer declarations.
fn scala_bindings<'s>(root: Node<'_>, source: &'s [u8]) -> HashSet<(usize, &'s str)> {
    fn bind<'s>(
        bindings: &mut HashSet<(usize, &'s str)>,
        source: &'s [u8],
        scope: Option<Node<'_>>,
        pattern: Option<Node<'_>>,
    ) {
        let (Some(scope), Some(pattern)) = (scope, pattern) else {
            return;
        };
        for node in subtree(pattern) {
            if matches!(node.kind(), "identifier" | "operator_identifier") {
                if let Ok(name) = node.utf8_text(source) {
                    bindings.insert((scope.id(), name));
                }
            }
        }
    }

    let mut bindings = HashSet::new();
    for node in subtree(root) {
        let (scope, pattern) = match node.kind() {
            "parameter" | "class_parameter" | "val_declaration" | "var_declaration" => {
                (scala_scopes(node).next(), node.child_by_field_name("name"))
            }
            "val_definition" | "var_definition" => (
                scala_scopes(node).next(),
                node.child_by_field_name("pattern"),
            ),
            "lambda_expression" => (Some(node), node.child_by_field_name("parameters")),
            "case_clause" => (Some(node), node.child_by_field_name("pattern")),
            "enumerator" => (
                ancestors(node).find(|scope| scope.kind() == "for_expression"),
                node.named_child(0)
                    .filter(|pattern| pattern.kind() != "guard"),
            ),
            _ => continue,
        };
        bind(&mut bindings, source, scope, pattern);
    }
    bindings
}

/// Parent type names of a class-like scope. `None` marks a parent written in
/// a form that cannot be matched to a declaration of this file.
fn scala_parents<'s>(owner: Node<'_>, source: &'s [u8]) -> Vec<Option<&'s str>> {
    let type_name = |node: Node<'_>| -> Option<&'s str> {
        let node = match node.kind() {
            "generic_type" => node.child_by_field_name("type")?,
            _ => node,
        };
        (node.kind() == "type_identifier")
            .then(|| node.utf8_text(source).ok())
            .flatten()
    };
    let mut cursor = owner.walk();
    if scala_anonymous_template(owner) {
        let Some(instance) = owner.parent() else {
            return vec![None];
        };
        return instance
            .named_children(&mut cursor)
            .filter(|child| !matches!(child.kind(), "template_body" | "arguments"))
            .map(type_name)
            .collect();
    }
    let Some(clause) = owner.child_by_field_name("extend") else {
        return Vec::new();
    };
    clause
        .children_by_field_name("type", &mut cursor)
        .filter(|child| child.is_named() && child.kind() != "arguments")
        .map(type_name)
        .collect()
}

enum Lookup<'a> {
    Missing,
    Found(&'a str),
    Unknown,
}

struct ScalaScopes<'tree, 's> {
    source: &'s [u8],
    by_scope: HashMap<(usize, &'s str), Vec<String>>,
    bindings: HashSet<(usize, &'s str)>,
    types: HashMap<&'s str, Vec<Node<'tree>>>,
}

impl<'s> ScalaScopes<'_, 's> {
    /// Resolves `name` among the members inherited by `owner`. Only parents
    /// declared once in this file can be inspected; any other parent may
    /// provide the member, so the lookup is then unknown.
    fn inherited(&self, owner: Node<'_>, name: &'s str, depth: usize) -> Lookup<'_> {
        if depth > 8 {
            return Lookup::Unknown;
        }
        let mut found = None;
        for parent in scala_parents(owner, self.source) {
            let Some([declaration]) = parent
                .and_then(|parent| self.types.get(parent))
                .map(Vec::as_slice)
            else {
                return Lookup::Unknown;
            };
            let key = (declaration.id(), name);
            let target = if self.bindings.contains(&key) {
                return Lookup::Unknown;
            } else if let Some(candidates) = self.by_scope.get(&key) {
                match candidates.as_slice() {
                    [target] => target.as_str(),
                    _ => return Lookup::Unknown,
                }
            } else {
                match self.inherited(*declaration, name, depth + 1) {
                    Lookup::Missing => continue,
                    Lookup::Unknown => return Lookup::Unknown,
                    Lookup::Found(target) => target,
                }
            };
            if found.is_some_and(|found| found != target) {
                return Lookup::Unknown;
            }
            found = Some(target);
        }
        found.map_or(Lookup::Missing, Lookup::Found)
    }

    fn resolve(&self, call: Node<'_>, name: &'s str) -> Option<&str> {
        for scope in scala_scopes(call) {
            let key = (scope.id(), name);
            if self.bindings.contains(&key) {
                return None;
            }
            if let Some(candidates) = self.by_scope.get(&key) {
                return match candidates.as_slice() {
                    [target] => Some(target.as_str()),
                    _ => None,
                };
            }
            if scala_owner(scope) || scala_anonymous_template(scope) {
                match self.inherited(scope, name, 0) {
                    Lookup::Missing => {}
                    Lookup::Found(target) => return Some(target),
                    Lookup::Unknown => return None,
                }
            }
        }
        None
    }
}

fn index_scala<'tree>(root: Node<'tree>, matches: FileMatches<'tree>, graph: &mut FileGraph<'_>) {
    let source = graph.source;
    let mut owners: HashMap<usize, (String, String)> = HashMap::new();
    let mut callables = HashMap::new();
    let mut scopes = ScalaScopes {
        source,
        by_scope: HashMap::new(),
        bindings: scala_bindings(root, source),
        types: HashMap::new(),
    };
    for Matched { syntax, name } in matches.definitions {
        let (Ok(name), Some(mut label)) = (name.utf8_text(source), scala_label(syntax.kind()))
        else {
            continue;
        };
        let scope = scala_scopes(syntax).next();
        let owner = scope
            .filter(|scope| scala_owner(*scope))
            .and_then(|scope| owners.get(&scope.id()));
        let qualified = if let Some((_, prefix)) = owner {
            if label == NodeLabel::Function {
                label = NodeLabel::Method;
            }
            format!("{prefix}.{name}")
        } else {
            name.to_owned()
        };
        let id = graph.define(label, name, &qualified, syntax);
        if label == NodeLabel::Method {
            if let Some((owner_id, _)) = owner {
                graph.relationship(
                    RelationshipType::HasMethod,
                    owner_id,
                    &id,
                    "scala_member".into(),
                );
            }
        }
        if matches!(label, NodeLabel::Class | NodeLabel::Trait) {
            scopes.types.entry(name).or_default().push(syntax);
        }
        if scala_owner(syntax) {
            owners.insert(syntax.id(), (id, qualified));
        } else if matches!(label, NodeLabel::Function | NodeLabel::Method) {
            if let Some(scope) = scope {
                scopes
                    .by_scope
                    .entry((scope.id(), name))
                    .or_default()
                    .push(id.clone());
            }
            callables.insert(syntax.id(), id);
        }
    }

    let file_id = graph.file_id.clone();
    for Matched { syntax, name } in matches.calls {
        let Ok(name) = name.utf8_text(source) else {
            continue;
        };
        if let Some(target) = scopes.resolve(syntax, name) {
            let caller = ancestors(syntax)
                .find_map(|owner| callables.get(&owner.id()))
                .unwrap_or(&file_id);
            graph.call(caller, target, syntax);
        }
    }
}

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

/// One top-level SQL statement, delimited like `psql` does.
#[derive(Debug, PartialEq, Eq)]
struct Statement {
    start: usize,
    end: usize,
    /// Content of the first dollar-quoted string, without its tags.
    dollar_body: Option<(usize, usize)>,
    /// First upper-cased keywords, enough to recognise `CREATE … FUNCTION`.
    words: Vec<String>,
}

fn is_word_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_word_byte(byte: u8) -> bool {
    is_word_start(byte) || byte.is_ascii_digit() || byte == b'$'
}

fn line_end(text: &[u8], from: usize) -> usize {
    text[from..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(text.len(), |offset| from + offset + 1)
}

/// End of a possibly nested `/* */` comment starting at `from`.
fn block_comment_end(text: &[u8], from: usize) -> usize {
    let mut depth = 0usize;
    let mut i = from;
    while i < text.len() {
        if text[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if text[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    text.len()
}

/// `$tag$` opening at `at`, if any.
fn dollar_tag(text: &[u8], at: usize) -> Option<&[u8]> {
    if at > 0 && is_word_byte(text[at - 1]) {
        return None;
    }
    let rest = &text[at + 1..];
    if rest.first().is_some_and(u8::is_ascii_digit) {
        return None; // `$1` is a parameter.
    }
    let len = rest
        .iter()
        .position(|&byte| !(is_word_start(byte) || byte.is_ascii_digit()))?;
    (rest[len] == b'$').then(|| &text[at..at + len + 2])
}

/// Splits a SQL script into statements: quotes, dollar quotes, comments,
/// `BEGIN ATOMIC … END` bodies, psql meta-commands and `COPY … FROM stdin`
/// data are skipped, so a parse error stays inside its own statement.
fn sql_statements(text: &[u8]) -> Vec<Statement> {
    let mut statements = Vec::new();
    let mut current: Option<Statement> = None;
    let mut last_word = String::new();
    let mut atomic = 0usize;
    let mut copy_stdin = false;
    let mut i = 0;
    while i < text.len() {
        let byte = text[i];
        if text[i..].starts_with(b"--") {
            i = line_end(text, i);
            continue;
        }
        if text[i..].starts_with(b"/*") {
            i = block_comment_end(text, i);
            continue;
        }
        let Some(statement) = current.as_mut() else {
            if byte.is_ascii_whitespace() {
                i += 1;
            } else if byte == b'\\' {
                // psql meta-command such as `\set VERBOSITY terse`.
                i = line_end(text, i);
            } else {
                current = Some(Statement {
                    start: i,
                    end: i,
                    dollar_body: None,
                    words: Vec::new(),
                });
                last_word.clear();
                atomic = 0;
                copy_stdin = false;
            }
            continue;
        };
        match byte {
            b'\'' => {
                let escapes = i > 0
                    && matches!(text[i - 1], b'e' | b'E')
                    && (i < 2 || !is_word_byte(text[i - 2]));
                i += 1;
                while i < text.len() {
                    match text[i] {
                        b'\\' if escapes => i += 2,
                        b'\'' if text.get(i + 1) == Some(&b'\'') => i += 2,
                        b'\'' => break,
                        _ => i += 1,
                    }
                }
                i += 1;
            }
            b'"' => {
                i += 1;
                while i < text.len() {
                    match text[i] {
                        b'"' if text.get(i + 1) == Some(&b'"') => i += 2,
                        b'"' => break,
                        _ => i += 1,
                    }
                }
                i += 1;
            }
            b'$' => match dollar_tag(text, i) {
                Some(tag) => {
                    let open = i + tag.len();
                    let close = text[open..]
                        .windows(tag.len())
                        .position(|window| window == tag)
                        .map(|offset| open + offset);
                    statement
                        .dollar_body
                        .get_or_insert((open, close.unwrap_or(text.len())));
                    i = close.map_or(text.len(), |close| close + tag.len());
                }
                None => i += 1,
            },
            byte if is_word_start(byte) => {
                let start = i;
                while i < text.len() && is_word_byte(text[i]) {
                    i += 1;
                }
                let word = String::from_utf8_lossy(&text[start..i]).to_ascii_uppercase();
                if atomic > 0 {
                    match word.as_str() {
                        "BEGIN" | "CASE" => atomic += 1,
                        "END" => atomic -= 1,
                        _ => {}
                    }
                } else if word == "ATOMIC" && last_word == "BEGIN" {
                    atomic = 1;
                }
                if word == "STDIN" && last_word == "FROM" {
                    copy_stdin = statement.words.first().is_some_and(|first| first == "COPY");
                }
                if statement.words.len() < 4 {
                    statement.words.push(word.clone());
                }
                last_word = word;
            }
            b';' if atomic == 0 => {
                i += 1;
                if let Some(mut statement) = current.take() {
                    statement.end = i;
                    statements.push(statement);
                }
                if copy_stdin {
                    // Data rows follow until a line holding only `\.`.
                    i = line_end(text, i);
                    while i < text.len() {
                        let next = line_end(text, i);
                        let line = text[i..next].trim_ascii_end();
                        i = next;
                        if line == b"\\." {
                            break;
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    if let Some(mut statement) = current {
        statement.end = text.len();
        statements.push(statement);
    }
    statements
}

impl Statement {
    fn creates_function(&self) -> bool {
        let words: Vec<_> = self.words.iter().map(String::as_str).collect();
        matches!(
            words.as_slice(),
            ["CREATE", "FUNCTION", ..] | ["CREATE", "OR", "REPLACE", "FUNCTION"]
        )
    }
}

fn point(line_starts: &[usize], byte: usize) -> Point {
    let row = line_starts.partition_point(|&start| start <= byte) - 1;
    Point::new(row, byte - line_starts[row])
}

fn parse_statement(
    parser: &mut Parser,
    text: &[u8],
    line_starts: &[usize],
    statement: &Statement,
) -> Option<Tree> {
    let range = Range {
        start_byte: statement.start,
        end_byte: statement.end,
        start_point: point(line_starts, statement.start),
        end_point: point(line_starts, statement.end),
    };
    parser.set_included_ranges(&[range]).ok()?;
    parser.parse(text, None)
}

fn contains_kind(root: Node<'_>, kind: &str) -> bool {
    subtree(root).any(|node| node.kind() == kind)
}

fn parse_sql(
    file: &FileEntry,
    parser: &mut Parser,
    query: &Query,
    complexity: Complexity,
) -> (Vec<GraphNode>, Vec<GraphRelationship>) {
    let mut text = file.content.as_bytes().to_vec();
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(
            text.iter()
                .enumerate()
                .filter(|(_, &byte)| byte == b'\n')
                .map(|(i, _)| i + 1),
        )
        .collect();
    let mut trees = Vec::new();
    for statement in sql_statements(&text) {
        let Some(mut tree) = parse_statement(parser, &text, &line_starts, &statement) else {
            continue;
        };
        if statement.creates_function() && !contains_kind(tree.root_node(), "create_function") {
            // The grammar does not know every PL/pgSQL construct. Without the
            // body, the declaration still parses; its calls are left out.
            if let Some((start, end)) = statement.dollar_body {
                for byte in &mut text[start..end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                if let Some(retry) = parse_statement(parser, &text, &line_starts, &statement) {
                    tree = retry;
                }
            }
        }
        trees.push(tree);
    }

    let mut matches = FileMatches::default();
    for tree in &trees {
        collect_matches(query, tree.root_node(), &text, &mut matches);
    }
    matches.sort();
    let mut graph = FileGraph::new(file, SupportedLanguage::Sql, complexity, &text);
    index_sql(matches, &mut graph);
    (graph.nodes, graph.edges)
}

fn sql_identifier(node: Node<'_>, source: &[u8]) -> Option<String> {
    let text = node.utf8_text(source).ok()?;
    Some(
        if let Some(quoted) = text
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
        {
            // Keep source quotes in IDs only when removing them would change identity.
            let unescaped = quoted.replace("\"\"", "\"");
            if unescaped.to_ascii_lowercase() == unescaped
                && unescaped
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                unescaped
            } else {
                text.to_owned()
            }
        } else {
            text.to_ascii_lowercase()
        },
    )
}

fn sql_name(reference: Node<'_>, source: &[u8]) -> Option<(Option<String>, String)> {
    if reference
        .named_child(0)
        .is_some_and(|node| node.kind() == "object_reference")
    {
        return None;
    }
    let schema = reference
        .child_by_field_name("schema")
        .and_then(|node| sql_identifier(node, source));
    let name = sql_identifier(reference.child_by_field_name("name")?, source)?;
    Some((schema, name))
}

fn index_sql(matches: FileMatches<'_>, graph: &mut FileGraph<'_>) {
    let mut callables = HashMap::new();
    let mut by_name = HashMap::<_, Vec<_>>::new();
    for Matched { syntax, name } in matches.definitions {
        if syntax.kind() == "create_schema" {
            if let (Ok(display), Some(qualified)) = (
                name.utf8_text(graph.source),
                sql_identifier(name, graph.source),
            ) {
                graph.define(NodeLabel::Namespace, display, &qualified, syntax);
            }
            continue;
        }
        let Some((schema, key)) = sql_name(name, graph.source) else {
            continue;
        };
        let Some(display) = name
            .child_by_field_name("name")
            .and_then(|identifier| identifier.utf8_text(graph.source).ok())
        else {
            continue;
        };
        let qualified = schema
            .as_ref()
            .map_or_else(|| key.clone(), |schema| format!("{schema}.{key}"));
        let id = graph.define(NodeLabel::Function, display, &qualified, syntax);
        by_name.entry((schema, key)).or_default().push(id.clone());
        callables.insert(syntax.start_byte(), id);
    }

    let file_id = graph.file_id.clone();
    let public = Some("public".to_owned());
    for Matched { syntax, name } in matches.calls {
        let Some((schema, key)) = sql_name(name, graph.source) else {
            continue;
        };
        // An unqualified name follows PostgreSQL's default search path:
        // a declaration without schema or in `public`, never another schema.
        let candidates: Vec<&String> = if schema.is_some() {
            by_name.get(&(schema, key)).into_iter().flatten().collect()
        } else {
            [None, public.clone()]
                .into_iter()
                .filter_map(|schema| by_name.get(&(schema, key.clone())))
                .flatten()
                .collect()
        };
        let [target] = candidates.as_slice() else {
            continue;
        };
        let source = match ancestors(syntax).find(|node| node.kind() == "create_function") {
            Some(owner) => match callables.get(&owner.start_byte()) {
                Some(id) => id,
                None => continue,
            },
            // A statement that failed to parse may hide a declaration.
            None if ancestors(syntax).any(|node| node.has_error()) => continue,
            None => &file_id,
        };
        graph.call(source, target, syntax);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<&str> {
        sql_statements(text.as_bytes())
            .into_iter()
            .map(|statement| &text[statement.start..statement.end])
            .collect()
    }

    #[test]
    fn sql_statements_follow_psql_delimiters() {
        let script = "\\set VERBOSITY terse\n\
            -- a; comment\n\
            SELECT 'a;''b', E'\\';', \"x;\" /* c; /* d; */ */;\n\
            CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $$ ; $body$ LANGUAGE sql;\n\
            CREATE FUNCTION g() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; END;\n\
            COPY t (a) FROM stdin;\n1;2\n\\.\n\
            SELECT $1, a$b;\n\
            SELECT 3";
        assert_eq!(
            split(script),
            [
                "SELECT 'a;''b', E'\\';', \"x;\" /* c; /* d; */ */;",
                "CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $$ ; $body$ LANGUAGE sql;",
                "CREATE FUNCTION g() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; END;",
                "COPY t (a) FROM stdin;",
                "SELECT $1, a$b;",
                "SELECT 3",
            ]
        );
        let statements = sql_statements(script.as_bytes());
        let (start, end) = statements[1].dollar_body.unwrap();
        assert_eq!(&script[start..end], " SELECT 1; $$ ; ");
        assert!(statements[1].creates_function());
        assert!(!statements[0].creates_function());
    }
}
