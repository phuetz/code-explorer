//! Rattle (`.rt`) preprocessing and contract/ghost extraction.
//!
//! Rattle extends Rust with formal specification clauses (`requires`, `ensures`,
//! `ghost`, `total_if`, `panics_only_if`, `canceled`, `always`, `spec`,
//! `for "..."`), `ghost { ... };` imports, `ghost` items and invariant fields,
//! named impls (`impl ... as Name`), `asm fn`, `pin` modifiers on fields and
//! borrows, and `prove! { ... }` blocks containing AnTT expressions.
//!
//! This module replaces Rattle-only syntax with ASCII spaces while keeping the
//! exact UTF-8 byte length and line breaks of the original source. That lets
//! Code Explorer reuse `tree-sitter-rust`, its symbol queries, `rust::post_parse`,
//! `rust_qualified`, and `context_source` slicing without duplicating the Rust
//! analysis path.

use std::collections::{HashMap, HashSet};

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::{
    GraphNode, GraphRelationship, NodeLabel, NodeProperties, RelationshipType,
};
use code_explorer_core::id::generate_id;

use crate::phases::structure::FileEntry;

const MAX_SNIPPET_CHARS: usize = 512;

/// Owner kind for an extracted Rattle contract clause or `ghost` declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractOwner {
    /// Function/method clause attached to the `fn` whose name starts at `name_byte`.
    Function { name_byte: usize },
    /// `ghost` item or invariant field located at `byte` inside a struct/trait/impl/file.
    Enclosing { byte: usize },
}

/// A contract clause or `ghost` declaration extracted from a `.rt` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedContract {
    /// Clause keyword (`requires`, `ensures`, `ghost`, `total_if`, `panics_only_if`,
    /// `canceled`, `always`, `spec`, `for`).
    pub kind: String,
    /// Optional clause name (e.g. `sum` in `ensures sum { ... }`) or `ghost` symbol name.
    pub name: Option<String>,
    /// True when the clause uses the raw-memory `*` suffix (`requires*`, `ensures*`).
    pub star: bool,
    /// 1-based start line in the original `.rt` source.
    pub start_line: u32,
    /// 1-based end line in the original `.rt` source.
    pub end_line: u32,
    /// Compact single-line snippet of the original clause text (bounded).
    pub text: String,
    /// Target owner symbol.
    pub owner: ContractOwner,
}

/// Result of preparing a `.rt` file for `tree-sitter-rust`.
#[derive(Debug, Clone)]
pub struct PreparedRattle {
    /// Byte-length- and newline-preserving Rust-parseable view of the source.
    pub sanitized: String,
    /// Extracted contract clauses and `ghost` declarations.
    pub contracts: Vec<ExtractedContract>,
}

/// Sanitize a `.rt` source string so `tree-sitter-rust` and line/brace scanners
/// can read it without changing byte offsets or line numbers.
pub fn sanitize(source: &str) -> String {
    let mut scanner = Scanner::new(source, false);
    scanner.run();
    scanner.finish().sanitized
}

/// Sanitize a `.rt` source string and collect its contract clauses and `ghost`
/// declarations.
pub fn prepare(source: &str) -> PreparedRattle {
    let mut scanner = Scanner::new(source, true);
    scanner.run();
    scanner.finish()
}

/// Emit `Annotation` nodes and `DEFINES` / `DECORATES` relationships for the
/// contracts and `ghost` declarations extracted from a `.rt` file.
pub(super) fn post_parse(
    file: &FileEntry,
    prepared: &PreparedRattle,
    root: tree_sitter::Node,
    nodes: &mut Vec<GraphNode>,
    relationships: &mut Vec<GraphRelationship>,
) {
    if prepared.contracts.is_empty() {
        return;
    }

    let file_node_id = generate_id("File", &file.path);
    let content = file.content.as_bytes();

    // Map (1-based start_line, simple_name) and simple_name to emitted type/impl nodes.
    let mut fn_by_byte: HashMap<usize, (String, String)> = HashMap::new();
    let mut type_by_line_name: HashMap<(u32, String), (String, String)> = HashMap::new();
    let mut type_by_name: HashMap<String, (String, String)> = HashMap::new();
    let mut existing_node_ids: HashSet<String> = HashSet::with_capacity(nodes.len());
    for node in nodes.iter() {
        existing_node_ids.insert(node.id.clone());
        if let Some(line) = node.properties.start_line {
            if matches!(
                node.label,
                NodeLabel::Struct | NodeLabel::Enum | NodeLabel::Trait | NodeLabel::Impl
            ) {
                type_by_line_name.insert(
                    (line, node.properties.name.clone()),
                    (node.id.clone(), node.properties.name.clone()),
                );
            }
        }
        if matches!(
            node.label,
            NodeLabel::Struct | NodeLabel::Enum | NodeLabel::Trait
        ) {
            type_by_name
                .entry(node.properties.name.clone())
                .or_insert_with(|| (node.id.clone(), node.properties.name.clone()));
        }
    }

    // Collect exact name_byte -> (node_id, display_name) for functions from the AST.
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_item" || node.kind() == "function_signature_item" {
            if let Some(name_node) = node.child_by_field_name("name") {
                if let (Ok(name), Some(fn_id)) = (
                    name_node.utf8_text(content),
                    super::rust::function_id(name_node, &file.path, content),
                ) {
                    if existing_node_ids.contains(&fn_id) {
                        let owner_prefix = fn_owner_prefix(name_node, content);
                        let display = match owner_prefix {
                            Some(owner) => format!("{owner}.{name}"),
                            None => name.to_string(),
                        };
                        fn_by_byte.insert(name_node.start_byte(), (fn_id, display));
                    } else if node.kind() == "function_signature_item" {
                        // Bodyless trait method signatures are not emitted as Function nodes
                        // (matching Rust behavior); attach their contracts to the enclosing Trait.
                        if let Some(trait_node) = node
                            .parent()
                            .filter(|p| p.kind() == "declaration_list")
                            .and_then(|p| p.parent())
                            .filter(|p| p.kind() == "trait_item")
                        {
                            if let Some(trait_name_node) = trait_node.child_by_field_name("name") {
                                if let Ok(trait_name) = trait_name_node.utf8_text(content) {
                                    let trait_line =
                                        trait_name_node.start_position().row as u32 + 1;
                                    let owner = type_by_line_name
                                        .get(&(trait_line, trait_name.to_string()))
                                        .or_else(|| type_by_name.get(trait_name));
                                    if let Some((trait_id, _)) = owner {
                                        fn_by_byte.insert(
                                            name_node.start_byte(),
                                            (trait_id.clone(), format!("{trait_name}.{name}")),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    let mut emitted_ids: HashSet<String> = HashSet::new();
    let mut contract_seq: HashMap<String, usize> = HashMap::new();

    for contract in &prepared.contracts {
        let (owner_id, owner_label, reason) = match contract.owner {
            ContractOwner::Function { name_byte } => {
                if let Some((id, display)) = fn_by_byte.get(&name_byte) {
                    (Some(id.clone()), Some(display.clone()), "rattle_contract")
                } else {
                    (None, None, "rattle_contract")
                }
            }
            ContractOwner::Enclosing { byte } => {
                if let Some((id, name)) =
                    find_enclosing_type(root, byte, content, &type_by_line_name, &type_by_name)
                {
                    (Some(id), Some(name), "rattle_ghost")
                } else {
                    (None, None, "rattle_ghost")
                }
            }
        };

        // Build readable annotation name.
        let suffix = match (&contract.kind[..], contract.name.as_deref()) {
            ("ghost", Some(name)) => format!("ghost.{name}"),
            (kind, Some(name)) => {
                let star = if contract.star { "*" } else { "" };
                format!("{kind}{star}.{name}")
            }
            (kind, None) => {
                let star = if contract.star { "*" } else { "" };
                format!("{kind}{star}")
            }
        };
        let display_name = match &owner_label {
            Some(owner) => format!("{owner}.{suffix}"),
            None => suffix,
        };

        // Stable unique ID with line/sequence disambiguator when identical names repeat.
        let base_key = format!("{}:{display_name}@{}", file.path, contract.start_line);
        let seq = contract_seq.entry(base_key.clone()).or_insert(0);
        let qualified = if *seq == 0 {
            base_key
        } else {
            format!("{base_key}#{}", *seq)
        };
        *seq += 1;

        let ann_id = generate_id(NodeLabel::Annotation.as_str(), &qualified);
        if !emitted_ids.insert(ann_id.clone()) {
            continue;
        }

        nodes.push(GraphNode {
            id: ann_id.clone(),
            label: NodeLabel::Annotation,
            properties: NodeProperties {
                name: display_name,
                file_path: file.path.clone(),
                start_line: Some(contract.start_line),
                end_line: Some(contract.end_line),
                language: Some(SupportedLanguage::Rattle),
                description: Some(contract.text.clone()),
                ..Default::default()
            },
        });

        relationships.push(GraphRelationship {
            id: format!("defines_{file_node_id}_{ann_id}"),
            source_id: file_node_id.clone(),
            target_id: ann_id.clone(),
            rel_type: RelationshipType::Defines,
            confidence: 1.0,
            reason: reason.to_string(),
            step: None,
        });

        if let Some(target_id) = owner_id {
            relationships.push(GraphRelationship {
                id: format!("decorates_{ann_id}_{target_id}"),
                source_id: ann_id,
                target_id,
                rel_type: RelationshipType::Decorates,
                confidence: 1.0,
                reason: reason.to_string(),
                step: None,
            });
        }
    }
}

fn fn_owner_prefix<'a>(name_node: tree_sitter::Node, content: &'a [u8]) -> Option<&'a str> {
    let function = name_node.parent()?;
    let block = function.parent()?;
    let container = block.parent()?;
    match container.kind() {
        "impl_item" => {
            let ty = container.child_by_field_name("type")?;
            let base = if ty.kind() == "generic_type" {
                ty.child_by_field_name("type")?
            } else {
                ty
            };
            base.utf8_text(content).ok()
        }
        "trait_item" => container
            .child_by_field_name("name")?
            .utf8_text(content)
            .ok(),
        _ => None,
    }
}

fn unwrap_type_base_name<'a>(
    mut node: Option<tree_sitter::Node<'a>>,
    content: &'a [u8],
) -> Option<(tree_sitter::Node<'a>, &'a str)> {
    while let Some(current) = node {
        match current.kind() {
            "generic_type" => node = current.child_by_field_name("type"),
            "scoped_type_identifier" => node = current.child_by_field_name("name"),
            _ => return current.utf8_text(content).ok().map(|name| (current, name)),
        }
    }
    None
}

fn find_enclosing_type(
    root: tree_sitter::Node,
    byte: usize,
    content: &[u8],
    type_by_line_name: &HashMap<(u32, String), (String, String)>,
    type_by_name: &HashMap<String, (String, String)>,
) -> Option<(String, String)> {
    let mut node = root;
    let mut best: Option<(String, String)> = None;
    loop {
        match node.kind() {
            "struct_item" | "enum_item" | "trait_item" => {
                if let Some(nn) = node.child_by_field_name("name") {
                    if let Ok(name) = nn.utf8_text(content) {
                        let line = nn.start_position().row as u32 + 1;
                        if let Some(hit) = type_by_line_name
                            .get(&(line, name.to_string()))
                            .or_else(|| type_by_name.get(name))
                        {
                            best = Some(hit.clone());
                        }
                    }
                }
            }
            "impl_item" => {
                let target_hit = unwrap_type_base_name(node.child_by_field_name("type"), content)
                    .and_then(|(nn, name)| {
                        let line = nn.start_position().row as u32 + 1;
                        type_by_line_name
                            .get(&(line, name.to_string()))
                            .or_else(|| type_by_name.get(name))
                    });
                let trait_hit = || {
                    unwrap_type_base_name(node.child_by_field_name("trait"), content)
                        .and_then(|(_, trait_name)| type_by_name.get(trait_name))
                };
                if let Some(hit) = target_hit.or_else(trait_hit) {
                    best = Some(hit.clone());
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        let next = node
            .children(&mut cursor)
            .find(|child| child.start_byte() <= byte && byte < child.end_byte());
        match next {
            Some(child) => node = child,
            None => break,
        }
    }
    best
}

// ── Byte-preserving scanner ─────────────────────────────────────────────────

struct Scanner<'a> {
    src: &'a str,
    bytes: &'a [u8],
    out: Vec<u8>,
    pos: usize,
    extract: bool,
    contracts: Vec<ExtractedContract>,
    line_starts: Vec<usize>,
    /// Tracks whether we are currently inside a struct named-field block so
    /// trailing commas on `ghost` fields are blanked too.
    brace_stack: Vec<BraceKind>,
    /// Pending `struct` header seen at current brace depth.
    expect_struct_body: bool,
    /// Pending `impl` header seen (allows blanking `as Name` and `?Trait`).
    in_impl_header: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceKind {
    Other,
    StructFields,
    TraitOrImpl,
}

impl<'a> Scanner<'a> {
    fn new(src: &'a str, extract: bool) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            src,
            bytes: src.as_bytes(),
            out: src.as_bytes().to_vec(),
            pos: 0,
            extract,
            contracts: Vec::new(),
            line_starts,
            brace_stack: Vec::new(),
            expect_struct_body: false,
            in_impl_header: false,
        }
    }

    fn finish(self) -> PreparedRattle {
        debug_assert_eq!(self.out.len(), self.bytes.len());
        let sanitized = String::from_utf8(self.out)
            .expect("Rattle sanitizer preserves UTF-8 boundaries and byte length");
        PreparedRattle {
            sanitized,
            contracts: self.contracts,
        }
    }

    fn line_of(&self, byte: usize) -> u32 {
        match self.line_starts.binary_search(&byte) {
            Ok(idx) => idx as u32 + 1,
            Err(idx) => idx as u32,
        }
    }

    fn blank_range(&mut self, start: usize, end: usize) {
        let end = end.min(self.out.len());
        for b in &mut self.out[start..end] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }

    fn record_contract(
        &mut self,
        kind: &str,
        name: Option<String>,
        star: bool,
        start: usize,
        end: usize,
        owner: ContractOwner,
    ) {
        if !self.extract {
            return;
        }
        let end_inclusive = end.saturating_sub(1).max(start);
        let raw = self.src.get(start..end).unwrap_or("");
        self.contracts.push(ExtractedContract {
            kind: kind.to_string(),
            name,
            star,
            start_line: self.line_of(start),
            end_line: self.line_of(end_inclusive),
            text: compact_snippet(raw),
            owner,
        });
    }

    fn run(&mut self) {
        let mut pending_trait_or_impl = false;
        while self.pos < self.bytes.len() {
            // Skip comments and literals untouched so keywords inside them are ignored.
            if let Some(next) = skip_comment_or_literal(self.bytes, self.pos) {
                self.pos = next;
                continue;
            }

            let b = self.bytes[self.pos];
            match b {
                b'{' => {
                    let kind = if self.expect_struct_body {
                        self.expect_struct_body = false;
                        BraceKind::StructFields
                    } else if pending_trait_or_impl {
                        pending_trait_or_impl = false;
                        self.in_impl_header = false;
                        BraceKind::TraitOrImpl
                    } else {
                        BraceKind::Other
                    };
                    self.brace_stack.push(kind);
                    self.pos += 1;
                }
                b'}' => {
                    self.brace_stack.pop();
                    self.expect_struct_body = false;
                    self.in_impl_header = false;
                    pending_trait_or_impl = false;
                    self.pos += 1;
                }
                b';' => {
                    self.expect_struct_body = false;
                    self.in_impl_header = false;
                    pending_trait_or_impl = false;
                    self.pos += 1;
                }
                b'&' => {
                    self.handle_borrow_pin();
                }
                b'|' => {
                    if !self.handle_closure_clauses() {
                        self.pos += 1;
                    }
                }
                _ if is_ident_start(b) => {
                    let start = self.pos;
                    let end = scan_ident_end(self.bytes, start);
                    let word = &self.src[start..end];

                    match word {
                        "struct" => {
                            self.expect_struct_body = true;
                            self.pos = end;
                        }
                        "trait" => {
                            pending_trait_or_impl = true;
                            self.pos = end;
                        }
                        "impl" => {
                            pending_trait_or_impl = true;
                            self.in_impl_header = true;
                            self.pos = end;
                            self.handle_impl_header();
                        }
                        "asm" => {
                            let after = skip_ws_and_comments(self.bytes, end);
                            if peek_word(self.src, self.bytes, after) == Some("fn") {
                                self.blank_range(start, end);
                            }
                            self.pos = end;
                        }
                        "final" => {
                            let after = skip_ws_and_comments(self.bytes, end);
                            if peek_word(self.src, self.bytes, after) == Some("fn") {
                                self.blank_range(start, end);
                            }
                            self.pos = end;
                        }
                        "safe" => {
                            let after = skip_ws_and_comments(self.bytes, end);
                            if matches!(
                                peek_word(self.src, self.bytes, after),
                                Some("fn" | "static")
                            ) {
                                self.blank_range(start, end);
                            }
                            self.pos = end;
                        }
                        "let" => {
                            let after = skip_ws_and_comments(self.bytes, end);
                            if peek_word(self.src, self.bytes, after) == Some("pin") {
                                let pin_end = after + 3;
                                let after_pin = skip_ws_and_comments(self.bytes, pin_end);
                                if after_pin < self.bytes.len()
                                    && is_ident_start(self.bytes[after_pin])
                                {
                                    self.blank_range(after, pin_end);
                                }
                            }
                            self.pos = end;
                        }
                        "async" => {
                            let mut after = skip_ws_and_comments(self.bytes, end);
                            if peek_word(self.src, self.bytes, after) == Some("move") {
                                after = skip_ws_and_comments(self.bytes, after + 4);
                            }
                            if peek_word(self.src, self.bytes, after) != Some("fn")
                                && self.at_clause(after)
                            {
                                let mut p = after;
                                let mut consumed = false;
                                while let Some(next) = self.try_consume_clause(p, None) {
                                    consumed = true;
                                    p = skip_ws_and_comments(self.bytes, next);
                                }
                                if consumed {
                                    self.pos = p;
                                    continue;
                                }
                            }
                            self.pos = end;
                        }
                        "fn" => {
                            self.pos = end;
                            self.handle_fn_header();
                        }
                        "ghost" => {
                            if self.handle_ghost(start, end) {
                                continue;
                            }
                            self.pos = end;
                        }
                        "prove" => {
                            if self.handle_prove(end) {
                                continue;
                            }
                            self.pos = end;
                        }
                        "pin" => {
                            if self.brace_stack.last() == Some(&BraceKind::StructFields)
                                && self.looks_like_field_pin(end)
                            {
                                self.blank_range(start, end);
                            }
                            self.pos = end;
                        }
                        _ => {
                            self.pos = end;
                        }
                    }
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
    }

    /// Blank `pin` in `&pin mut`, `&'a pin mut`, and blank `pin const` in
    /// `&pin const`, `&'a pin const` (since Rust has no `&const T`) starting
    /// at `amp_pos`, returning the byte index right after the blanked modifier.
    fn blank_borrow_pin_at(&mut self, amp_pos: usize) -> Option<usize> {
        let mut p = skip_ws_and_comments(self.bytes, amp_pos + 1);
        // Optional lifetime `'ident`
        if p < self.bytes.len() && self.bytes[p] == b'\'' {
            let lt_start = p + 1;
            if lt_start < self.bytes.len() && is_ident_start(self.bytes[lt_start]) {
                p = scan_ident_end(self.bytes, lt_start);
                p = skip_ws_and_comments(self.bytes, p);
            }
        }
        if let Some(word) = peek_word(self.src, self.bytes, p) {
            if word == "pin" {
                let pin_end = p + 3;
                let after = skip_ws_and_comments(self.bytes, pin_end);
                match peek_word(self.src, self.bytes, after) {
                    Some("mut") => {
                        self.blank_range(p, pin_end);
                        return Some(after);
                    }
                    Some("const") => {
                        let const_end = after + 5;
                        self.blank_range(p, const_end);
                        return Some(const_end);
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// Blank `pin` in `&pin mut`, `&pin const`, `&'a pin mut`, `&'a pin const`.
    fn handle_borrow_pin(&mut self) {
        if let Some(after) = self.blank_borrow_pin_at(self.pos) {
            self.pos = after;
        } else {
            self.pos += 1;
        }
    }

    /// Blank `pin` modifiers on function/closure parameters and receivers:
    /// `&pin mut self`, `&'a pin const self`, `pin self`, `pin mut self`, `pin x: T`.
    /// Leaves ordinary parameter names (`pin: u8`, `pin,`) untouched.
    fn sanitize_fn_params(&mut self, start: usize, end: usize) {
        let mut q = start;
        let limit = end.min(self.bytes.len());
        while q < limit {
            if let Some(next) = skip_comment_or_literal(self.bytes, q) {
                q = next;
                continue;
            }
            if self.bytes[q] == b'&' {
                if let Some(after) = self.blank_borrow_pin_at(q) {
                    q = after;
                    continue;
                }
                q += 1;
                continue;
            }
            if is_ident_start(self.bytes[q]) {
                let word_end = scan_ident_end(self.bytes, q);
                if &self.src[q..word_end] == "pin" {
                    let after = skip_ws_and_comments(self.bytes, word_end);
                    if after < limit && is_ident_start(self.bytes[after]) {
                        self.blank_range(q, word_end);
                    }
                }
                q = word_end;
                continue;
            }
            q += 1;
        }
    }

    /// Blank `pin` inside `&pin mut T` / `&'a pin const T` within a type range.
    fn sanitize_borrow_pins_in_range(&mut self, start: usize, end: usize) {
        let mut q = start;
        let limit = end.min(self.bytes.len());
        while q < limit {
            if let Some(next) = skip_comment_or_literal(self.bytes, q) {
                q = next;
                continue;
            }
            if self.bytes[q] == b'&' {
                if let Some(after) = self.blank_borrow_pin_at(q) {
                    q = after;
                    continue;
                }
            }
            q += 1;
        }
    }

    /// Check if `pin` inside a struct body is a field modifier (`pin x: T` or `pin T`).
    fn looks_like_field_pin(&self, pin_end: usize) -> bool {
        let after = skip_ws_and_comments(self.bytes, pin_end);
        if after >= self.bytes.len() {
            return false;
        }
        // If immediately followed by `:`, `pin` itself is the field name.
        if self.bytes[after] == b':' {
            return false;
        }
        // Must be followed by an identifier (field name).
        is_ident_start(self.bytes[after])
    }

    /// Handle Rattle `impl` header extras:
    /// - `impl<T> ?Trait for Type` (blank `?` when not in `for` position)
    /// - `impl Trait for Type as Name { ... }` (blank `as Name`)
    fn handle_impl_header(&mut self) {
        let mut p = skip_ws_and_comments(self.bytes, self.pos);
        // Skip optional generics `<...>`
        if p < self.bytes.len() && self.bytes[p] == b'<' {
            if let Some(end) = skip_balanced_angles(self.bytes, p) {
                p = skip_ws_and_comments(self.bytes, end);
            }
        }
        // Blank `?` in `impl ?Trait` (Rust already supports `!Trait`).
        if p < self.bytes.len() && self.bytes[p] == b'?' {
            let after_q = skip_ws_and_comments(self.bytes, p + 1);
            if after_q < self.bytes.len() && is_ident_start(self.bytes[after_q]) {
                self.blank_range(p, p + 1);
                p = after_q;
            }
        }
        // Scan until `{`, `;`, or `where` at depth 0; blank `as <Ident>` if found.
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut angle = 0usize;
        while p < self.bytes.len() {
            if let Some(next) = skip_comment_or_literal(self.bytes, p) {
                p = next;
                continue;
            }
            match self.bytes[p] {
                b'(' => {
                    paren += 1;
                    p += 1;
                }
                b')' => {
                    paren = paren.saturating_sub(1);
                    p += 1;
                }
                b'[' => {
                    bracket += 1;
                    p += 1;
                }
                b']' => {
                    bracket = bracket.saturating_sub(1);
                    p += 1;
                }
                b'<' => {
                    angle += 1;
                    p += 1;
                }
                b'>' => {
                    angle = angle.saturating_sub(1);
                    p += 1;
                }
                b'{' | b';' if paren == 0 && bracket == 0 && angle == 0 => break,
                _ if paren == 0 && bracket == 0 && angle == 0 && is_ident_start(self.bytes[p]) => {
                    let end = scan_ident_end(self.bytes, p);
                    let word = &self.src[p..end];
                    if word == "where" {
                        break;
                    }
                    if word == "as" {
                        let name_start = skip_ws_and_comments(self.bytes, end);
                        if name_start < self.bytes.len() && is_ident_start(self.bytes[name_start]) {
                            let name_end = scan_ident_end(self.bytes, name_start);
                            let after_name = skip_ws_and_comments(self.bytes, name_end);
                            let next_is_header_end = after_name < self.bytes.len()
                                && (self.bytes[after_name] == b'{'
                                    || peek_word(self.src, self.bytes, after_name)
                                        == Some("where"));
                            if next_is_header_end {
                                self.blank_range(p, name_end);
                                p = after_name;
                                continue;
                            }
                        }
                    }
                    p = end;
                }
                _ => {
                    p += 1;
                }
            }
        }
    }

    /// Handle `ghost { <AnTT> };`, `ghost <ident> [: { <AnTT> }] [= { <AnTT> }];`,
    /// and struct invariant field `ghost <ident> : { <AnTT> } ,`.
    fn handle_ghost(&mut self, start: usize, end: usize) -> bool {
        let after = skip_ws_and_comments(self.bytes, end);
        if after >= self.bytes.len() {
            return false;
        }

        // Case 1: `ghost { <AnTT> };` import block.
        if self.bytes[after] == b'{' {
            let Some(close) = skip_antt_braced(self.bytes, after) else {
                return false;
            };
            let mut stmt_end = skip_ws_and_comments(self.bytes, close);
            if stmt_end < self.bytes.len() && self.bytes[stmt_end] == b';' {
                stmt_end += 1;
            }
            self.blank_range(start, stmt_end);
            self.pos = stmt_end;
            return true;
        }

        // Case 2: `ghost <ident> [: { <AnTT> }] [= { <AnTT> }] [;|,]`
        if !is_ident_start(self.bytes[after]) {
            return false;
        }
        let name_end = scan_ident_end(self.bytes, after);
        let name = self.src[after..name_end].to_string();
        let mut p = skip_ws_and_comments(self.bytes, name_end);
        let mut saw_braced = false;

        if p < self.bytes.len() && self.bytes[p] == b':' {
            let after_colon = skip_ws_and_comments(self.bytes, p + 1);
            if after_colon < self.bytes.len() && self.bytes[after_colon] == b'{' {
                let Some(close) = skip_antt_braced(self.bytes, after_colon) else {
                    return false;
                };
                saw_braced = true;
                p = skip_ws_and_comments(self.bytes, close);
            } else {
                return false;
            }
        }

        if p < self.bytes.len() && self.bytes[p] == b'=' {
            let after_eq = skip_ws_and_comments(self.bytes, p + 1);
            if after_eq < self.bytes.len() && self.bytes[after_eq] == b'{' {
                let Some(close) = skip_antt_braced(self.bytes, after_eq) else {
                    return false;
                };
                saw_braced = true;
                p = skip_ws_and_comments(self.bytes, close);
            } else {
                return false;
            }
        }

        if !saw_braced {
            return false;
        }

        let in_struct = self.brace_stack.last() == Some(&BraceKind::StructFields);
        let mut full_start = start;
        let mut full_end = p;

        // If preceded on the same item by visibility (`pub` / `pub(...)`), blank it too so
        // no dangling `pub` remains before the next item or `}`.
        if let Some(vis_start) = find_preceding_visibility(&self.out, start) {
            full_start = vis_start;
        }

        if p < self.bytes.len() && (self.bytes[p] == b';' || (in_struct && self.bytes[p] == b',')) {
            full_end = p + 1;
        }

        self.record_contract(
            "ghost",
            Some(name),
            false,
            start,
            full_end,
            ContractOwner::Enclosing { byte: start },
        );
        self.blank_range(full_start, full_end);
        self.pos = full_end;
        true
    }

    /// Blank the interior of `prove! { <AnTT> }` so AnTT Unicode tokens inside
    /// do not trigger tree-sitter-rust errors.
    fn handle_prove(&mut self, ident_end: usize) -> bool {
        let bang = skip_ws_and_comments(self.bytes, ident_end);
        if bang >= self.bytes.len() || self.bytes[bang] != b'!' {
            return false;
        }
        let brace = skip_ws_and_comments(self.bytes, bang + 1);
        if brace >= self.bytes.len() || self.bytes[brace] != b'{' {
            return false;
        }
        let Some(close) = skip_antt_braced(self.bytes, brace) else {
            return false;
        };
        // Keep the outer `{` and `}` so `prove! {   }` remains a valid Rust macro invocation.
        if close > brace + 2 {
            self.blank_range(brace + 1, close - 1);
        }
        self.pos = close;
        true
    }

    /// Scan a function header from right after `fn` to its contract clauses (if any).
    fn handle_fn_header(&mut self) {
        let mut p = skip_ws_and_comments(self.bytes, self.pos);
        if p >= self.bytes.len() || !is_ident_start(self.bytes[p]) {
            return;
        }
        let name_byte = p;
        p = scan_ident_end(self.bytes, p);
        p = skip_ws_and_comments(self.bytes, p);

        // Optional generic parameters `<...>` (blank `level` in `<level l>`)
        if p < self.bytes.len() && self.bytes[p] == b'<' {
            let Some(end) = skip_balanced_angles(self.bytes, p) else {
                return;
            };
            self.blank_level_params(p, end);
            p = skip_ws_and_comments(self.bytes, end);
        }

        // Parameter list `(...)`
        if p >= self.bytes.len() || self.bytes[p] != b'(' {
            return;
        }
        let Some(after_params) = skip_balanced(self.bytes, p, b'(', b')') else {
            return;
        };
        self.sanitize_fn_params(p + 1, after_params.saturating_sub(1));
        p = skip_ws_and_comments(self.bytes, after_params);

        // Optional return type `-> ...`
        if p + 1 < self.bytes.len() && self.bytes[p] == b'-' && self.bytes[p + 1] == b'>' {
            let ret_start = skip_ws_and_comments(self.bytes, p + 2);
            p = self.skip_type_or_where(ret_start);
            self.sanitize_borrow_pins_in_range(ret_start, p);
        }

        // Optional `where ...` clause (blank `logic l` and `l >= expr` predicates;
        // if nothing else remains in `where`, blank the `where` keyword too).
        if peek_word(self.src, self.bytes, p) == Some("where") {
            let where_start = p;
            let where_body_start = skip_ws_and_comments(self.bytes, p + 5);
            let where_end = self.sanitize_where_predicates(where_start, where_body_start);
            p = skip_ws_and_comments(self.bytes, where_end);
        }

        // Standalone `logic <ident>` right after signature (outside `where`).
        while let Some(next) = self.try_blank_logic(p) {
            p = skip_ws_and_comments(self.bytes, next);
        }

        // Parse and blank zero or more contract clauses before `{` or `;`.
        let owner = ContractOwner::Function { name_byte };
        while let Some(next) = self.try_consume_clause(p, Some(&owner)) {
            p = skip_ws_and_comments(self.bytes, next);
        }
        // Leave `self.pos` pointing right after the header so the main loop
        // still visits the body (`{ ... }`), including nested items, closures,
        // `prove!`, and `&pin mut`.
        self.pos = p;
    }

    /// Blank the `level` keyword inside a generic parameter list (`<level l>` -> `<      l>`).
    fn blank_level_params(&mut self, start: usize, end: usize) {
        let mut p = start + 1;
        let mut depth = 0usize;
        while p < end.saturating_sub(1) {
            if let Some(next) = skip_comment_or_literal(self.bytes, p) {
                p = next;
                continue;
            }
            match self.bytes[p] {
                b'<' | b'(' | b'[' => {
                    depth += 1;
                    p += 1;
                }
                b'>' if p > 0 && matches!(self.bytes[p - 1], b'-' | b'=') => {
                    p += 1;
                }
                b'>' | b')' | b']' => {
                    depth = depth.saturating_sub(1);
                    p += 1;
                }
                _ if depth == 0 && is_ident_start(self.bytes[p]) => {
                    let word_end = scan_ident_end(self.bytes, p);
                    if &self.src[p..word_end] == "level" {
                        let after = skip_ws_and_comments(self.bytes, word_end);
                        if after < end && is_ident_start(self.bytes[after]) {
                            self.blank_range(p, word_end);
                        }
                    }
                    p = word_end;
                }
                _ => p += 1,
            }
        }
    }

    /// Blank `logic <ident>` and return the position right after `<ident>`.
    fn try_blank_logic(&mut self, pos: usize) -> Option<usize> {
        if peek_word(self.src, self.bytes, pos) != Some("logic") {
            return None;
        }
        let name_start = skip_ws_and_comments(self.bytes, pos + 5);
        if name_start >= self.bytes.len() || !is_ident_start(self.bytes[name_start]) {
            return None;
        }
        let name_end = scan_ident_end(self.bytes, name_start);
        self.blank_range(pos, name_end);
        Some(name_end)
    }

    /// Scan `where` predicates, blanking Rattle-only `logic <ident>` and
    /// `<ident> >= <expr>` level bounds. Blanks the `where` keyword itself if
    /// no ordinary Rust predicates remain.
    fn sanitize_where_predicates(&mut self, where_start: usize, mut p: usize) -> usize {
        let mut kept_predicate = false;
        while p < self.bytes.len() {
            p = skip_ws_and_comments(self.bytes, p);
            if p >= self.bytes.len()
                || matches!(self.bytes[p], b'{' | b';' | b'=')
                || self.at_clause(p)
            {
                break;
            }
            // Rattle `logic <ident>` predicate
            if let Some(after_logic) = self.try_blank_logic(p) {
                p = skip_ws_and_comments(self.bytes, after_logic);
                if p < self.bytes.len() && self.bytes[p] == b',' {
                    self.blank_range(p, p + 1);
                    p += 1;
                }
                continue;
            }
            // Rattle level bound: `<ident> >= <condition>`
            if is_ident_start(self.bytes[p]) {
                let id_end = scan_ident_end(self.bytes, p);
                let after_id = skip_ws_and_comments(self.bytes, id_end);
                if after_id + 1 < self.bytes.len()
                    && self.bytes[after_id] == b'>'
                    && self.bytes[after_id + 1] == b'='
                {
                    let mut q = after_id + 2;
                    let mut paren = 0usize;
                    let mut bracket = 0usize;
                    let mut angle = 0usize;
                    while q < self.bytes.len() {
                        if let Some(next) = skip_comment_or_literal(self.bytes, q) {
                            q = next;
                            continue;
                        }
                        match self.bytes[q] {
                            b'(' => {
                                paren += 1;
                                q += 1;
                            }
                            b')' => {
                                paren = paren.saturating_sub(1);
                                q += 1;
                            }
                            b'[' => {
                                bracket += 1;
                                q += 1;
                            }
                            b']' => {
                                bracket = bracket.saturating_sub(1);
                                q += 1;
                            }
                            b'<' => {
                                angle += 1;
                                q += 1;
                            }
                            b'>' if q > 0 && matches!(self.bytes[q - 1], b'-' | b'=') => {
                                q += 1;
                            }
                            b'>' => {
                                angle = angle.saturating_sub(1);
                                q += 1;
                            }
                            b',' if paren == 0 && bracket == 0 && angle == 0 => {
                                q += 1;
                                break;
                            }
                            b'{' | b';' if paren == 0 && bracket == 0 && angle == 0 => break,
                            _ if paren == 0
                                && bracket == 0
                                && angle == 0
                                && (self.at_clause(q)
                                    || peek_word(self.src, self.bytes, q) == Some("logic")) =>
                            {
                                break;
                            }
                            _ => q += 1,
                        }
                    }
                    self.blank_range(p, q);
                    p = q;
                    continue;
                }
            }
            // Ordinary Rust predicate: advance to next comma or end of where clause.
            kept_predicate = true;
            let mut paren = 0usize;
            let mut bracket = 0usize;
            let mut angle = 0usize;
            while p < self.bytes.len() {
                if let Some(next) = skip_comment_or_literal(self.bytes, p) {
                    p = next;
                    continue;
                }
                match self.bytes[p] {
                    b'(' => {
                        paren += 1;
                        p += 1;
                    }
                    b')' => {
                        paren = paren.saturating_sub(1);
                        p += 1;
                    }
                    b'[' => {
                        bracket += 1;
                        p += 1;
                    }
                    b']' => {
                        bracket = bracket.saturating_sub(1);
                        p += 1;
                    }
                    b'<' => {
                        angle += 1;
                        p += 1;
                    }
                    b'>' if p > 0 && matches!(self.bytes[p - 1], b'-' | b'=') => {
                        p += 1;
                    }
                    b'>' => {
                        angle = angle.saturating_sub(1);
                        p += 1;
                    }
                    b',' if paren == 0 && bracket == 0 && angle == 0 => {
                        p += 1;
                        break;
                    }
                    b'{' | b';' | b'=' if paren == 0 && bracket == 0 && angle == 0 => break,
                    _ if paren == 0
                        && bracket == 0
                        && angle == 0
                        && (self.at_clause(p)
                            || peek_word(self.src, self.bytes, p) == Some("logic")) =>
                    {
                        break;
                    }
                    _ => p += 1,
                }
            }
        }
        if !kept_predicate {
            self.blank_range(where_start, where_start + 5);
        }
        p
    }

    /// Best-effort handling of closure contract clauses, with or without `-> RetType`:
    /// `|params| -> RetType requires { ... } { body }` and
    /// `|| requires { ... } ensures { ... } { body }`.
    fn handle_closure_clauses(&mut self) -> bool {
        let param_start = self.pos + 1;
        let mut p = param_start;
        let mut param_end = None;
        // Require matching `|` on the same logical closure header without hitting `;` or `{`.
        while p < self.bytes.len() {
            if let Some(next) = skip_comment_or_literal(self.bytes, p) {
                p = next;
                continue;
            }
            match self.bytes[p] {
                b'|' => {
                    param_end = Some(p);
                    p += 1;
                    break;
                }
                b';' | b'{' | b'}' => return false,
                b'(' => match skip_balanced(self.bytes, p, b'(', b')') {
                    Some(end) => p = end,
                    None => return false,
                },
                _ => p += 1,
            }
        }
        let Some(param_end) = param_end else {
            return false;
        };
        p = skip_ws_and_comments(self.bytes, p);
        let mut ret_range = None;
        if p + 1 < self.bytes.len() && self.bytes[p] == b'-' && self.bytes[p + 1] == b'>' {
            let ret_start = skip_ws_and_comments(self.bytes, p + 2);
            p = self.skip_type_or_where(ret_start);
            ret_range = Some((ret_start, p));
        }
        if !self.at_clause(p) {
            return false;
        }
        let mut consumed = false;
        while let Some(next) = self.try_consume_clause(p, None) {
            consumed = true;
            p = skip_ws_and_comments(self.bytes, next);
        }
        if !consumed {
            return false;
        }
        self.sanitize_fn_params(param_start, param_end);
        if let Some((ret_start, ret_end)) = ret_range {
            self.sanitize_borrow_pins_in_range(ret_start, ret_end);
        }
        self.pos = p;
        true
    }

    /// Advance across a return type or `where` clause until `{`, `;`, or a Rattle
    /// contract clause starter at delimiter depth 0.
    fn skip_type_or_where(&self, mut p: usize) -> usize {
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut angle = 0usize;
        while p < self.bytes.len() {
            if let Some(next) = skip_comment_or_literal(self.bytes, p) {
                p = next;
                continue;
            }
            match self.bytes[p] {
                b'(' => {
                    paren += 1;
                    p += 1;
                }
                b')' => {
                    paren = paren.saturating_sub(1);
                    p += 1;
                }
                b'[' => {
                    bracket += 1;
                    p += 1;
                }
                b']' => {
                    bracket = bracket.saturating_sub(1);
                    p += 1;
                }
                b'<' => {
                    angle += 1;
                    p += 1;
                }
                b'>' if p > 0 && matches!(self.bytes[p - 1], b'-' | b'=') => {
                    p += 1;
                }
                b'>' => {
                    angle = angle.saturating_sub(1);
                    p += 1;
                }
                b'{' | b';' if paren == 0 && bracket == 0 && angle == 0 => return p,
                _ if paren == 0 && bracket == 0 && angle == 0 && is_ident_start(self.bytes[p]) => {
                    let end = scan_ident_end(self.bytes, p);
                    let word = &self.src[p..end];
                    if word == "where" {
                        return p;
                    }
                    if word == "logic" {
                        let after = skip_ws_and_comments(self.bytes, end);
                        if after < self.bytes.len() && is_ident_start(self.bytes[after]) {
                            return p;
                        }
                    }
                    if self.at_clause(p) {
                        return p;
                    }
                    p = end;
                }
                _ => {
                    p += 1;
                }
            }
        }
        p
    }

    /// Exact lookahead predicate matching Rattle's `at_clause` rule.
    fn at_clause(&self, pos: usize) -> bool {
        let Some(word) = peek_word(self.src, self.bytes, pos) else {
            return false;
        };
        let after = skip_ws_and_comments(self.bytes, pos + word.len());
        if after >= self.bytes.len() {
            return false;
        }
        match word {
            "requires" | "ensures" => {
                self.bytes[after] == b'*'
                    || self.bytes[after] == b'{'
                    || is_ident_start(self.bytes[after])
            }
            "ghost" => is_ident_start(self.bytes[after]),
            "for" => self.bytes[after] == b'"',
            "always" | "canceled" | "panics_only_if" | "spec" | "total_if" => {
                self.bytes[after] == b'{' || is_ident_start(self.bytes[after])
            }
            _ => false,
        }
    }

    /// Try to consume a single Rattle contract clause at `pos`.
    /// Returns the byte index right after the closing `}` on success.
    fn try_consume_clause(&mut self, pos: usize, owner: Option<&ContractOwner>) -> Option<usize> {
        let word = peek_word(self.src, self.bytes, pos)?;
        let mut p = skip_ws_and_comments(self.bytes, pos + word.len());
        let mut star = false;
        let mut name = None;

        match word {
            "requires" | "ensures" => {
                if p < self.bytes.len() && self.bytes[p] == b'*' {
                    star = true;
                    p = skip_ws_and_comments(self.bytes, p + 1);
                }
                if p < self.bytes.len() && is_ident_start(self.bytes[p]) {
                    let end = scan_ident_end(self.bytes, p);
                    name = Some(self.src[p..end].to_string());
                    p = skip_ws_and_comments(self.bytes, end);
                }
            }
            "ghost" => {
                if p >= self.bytes.len() || !is_ident_start(self.bytes[p]) {
                    return None;
                }
                let end = scan_ident_end(self.bytes, p);
                name = Some(self.src[p..end].to_string());
                p = skip_ws_and_comments(self.bytes, end);
                if p >= self.bytes.len() || self.bytes[p] != b':' {
                    return None;
                }
                p = skip_ws_and_comments(self.bytes, p + 1);
            }
            "for" => {
                if p >= self.bytes.len() || self.bytes[p] != b'"' {
                    return None;
                }
                let end = skip_normal_string(self.bytes, p)?;
                name = self
                    .src
                    .get(p + 1..end.saturating_sub(1))
                    .map(|s| s.to_string());
                p = skip_ws_and_comments(self.bytes, end);
            }
            "always" | "canceled" | "panics_only_if" | "spec" | "total_if" => {
                if p < self.bytes.len() && is_ident_start(self.bytes[p]) {
                    let end = scan_ident_end(self.bytes, p);
                    name = Some(self.src[p..end].to_string());
                    p = skip_ws_and_comments(self.bytes, end);
                }
            }
            _ => return None,
        }

        if p >= self.bytes.len() || self.bytes[p] != b'{' {
            return None;
        }
        let close = skip_antt_braced(self.bytes, p)?;
        if let Some(owner) = owner {
            self.record_contract(word, name, star, pos, close, owner.clone());
        }
        self.blank_range(pos, close);
        Some(close)
    }
}

// ── Lexical helpers ─────────────────────────────────────────────────────────

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scan_ident_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && is_ident_continue(bytes[i]) {
        i += 1;
    }
    i
}

fn peek_word<'a>(src: &'a str, bytes: &[u8], pos: usize) -> Option<&'a str> {
    if pos >= bytes.len() || !is_ident_start(bytes[pos]) {
        return None;
    }
    let end = scan_ident_end(bytes, pos);
    src.get(pos..end)
}

fn skip_ws_and_comments(bytes: &[u8], mut p: usize) -> usize {
    while p < bytes.len() {
        if bytes[p].is_ascii_whitespace() {
            p += 1;
            continue;
        }
        if let Some(next) = skip_comment(bytes, p) {
            p = next;
            continue;
        }
        break;
    }
    p
}

fn skip_comment(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos + 1 >= bytes.len() || bytes[pos] != b'/' {
        return None;
    }
    match bytes[pos + 1] {
        b'/' => {
            let mut p = pos + 2;
            while p < bytes.len() && bytes[p] != b'\n' {
                p += 1;
            }
            Some(p)
        }
        b'*' => Some(skip_block_comment(bytes, pos)),
        _ => None,
    }
}

fn skip_block_comment(bytes: &[u8], pos: usize) -> usize {
    let mut p = pos + 2;
    let mut depth = 1usize;
    while p + 1 < bytes.len() && depth > 0 {
        if bytes[p] == b'/' && bytes[p + 1] == b'*' {
            depth += 1;
            p += 2;
        } else if bytes[p] == b'*' && bytes[p + 1] == b'/' {
            depth -= 1;
            p += 2;
        } else {
            p += 1;
        }
    }
    if depth > 0 {
        bytes.len()
    } else {
        p
    }
}

fn skip_normal_string(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos >= bytes.len() || bytes[pos] != b'"' {
        return None;
    }
    let mut p = pos + 1;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => p = (p + 2).min(bytes.len()),
            b'"' => return Some(p + 1),
            _ => p += 1,
        }
    }
    None
}

fn skip_raw_string(bytes: &[u8], pos: usize) -> Option<usize> {
    let mut p = pos;
    let mut hashes = 0usize;
    while p < bytes.len() && bytes[p] == b'#' {
        hashes += 1;
        p += 1;
    }
    if p >= bytes.len() || bytes[p] != b'"' {
        return None;
    }
    p += 1;
    while p < bytes.len() {
        if bytes[p] == b'"' {
            let mut matched = 0usize;
            while matched < hashes
                && p + 1 + matched < bytes.len()
                && bytes[p + 1 + matched] == b'#'
            {
                matched += 1;
            }
            if matched == hashes {
                return Some(p + 1 + hashes);
            }
        }
        p += 1;
    }
    Some(bytes.len())
}

fn skip_char_literal(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos + 2 >= bytes.len() || bytes[pos] != b'\'' {
        return None;
    }
    let mut p = pos + 1;
    if bytes[p] == b'\\' {
        p += 1;
        while p < bytes.len() && bytes[p] != b'\'' && bytes[p] != b'\n' && p - pos <= 12 {
            p += 1;
        }
        if p < bytes.len() && bytes[p] == b'\'' {
            return Some(p + 1);
        }
        return None;
    }
    // Single UTF-8 scalar followed by closing `'`. Otherwise it is a lifetime (`'a`).
    let rest = std::str::from_utf8(&bytes[p..]).ok()?;
    let ch = rest.chars().next()?;
    let after = p + ch.len_utf8();
    if after < bytes.len() && bytes[after] == b'\'' {
        Some(after + 1)
    } else {
        None
    }
}

fn skip_comment_or_literal(bytes: &[u8], pos: usize) -> Option<usize> {
    if let Some(next) = skip_comment(bytes, pos) {
        return Some(next);
    }
    match bytes[pos] {
        b'"' => Some(skip_normal_string(bytes, pos).unwrap_or(bytes.len())),
        b'\'' => skip_char_literal(bytes, pos),
        b'r' if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'"' | b'#') => {
            skip_raw_string(bytes, pos + 1)
        }
        b'b' | b'c' if pos + 1 < bytes.len() => match bytes[pos + 1] {
            b'"' => Some(skip_normal_string(bytes, pos + 1).unwrap_or(bytes.len())),
            b'\'' if bytes[pos] == b'b' => skip_char_literal(bytes, pos + 1),
            b'r' => skip_raw_string(bytes, pos + 2),
            _ => None,
        },
        _ => None,
    }
}

/// Skip a balanced `{ ... }` AnTT block, ignoring braces inside strings, `//` / `--`
/// line comments, and nested `/* ... */` block comments.
fn skip_antt_braced(bytes: &[u8], open_brace: usize) -> Option<usize> {
    if open_brace >= bytes.len() || bytes[open_brace] != b'{' {
        return None;
    }
    let mut p = open_brace + 1;
    let mut depth = 1usize;
    while p < bytes.len() && depth > 0 {
        if bytes[p] == b'"' {
            p = skip_normal_string(bytes, p).unwrap_or(bytes.len());
            continue;
        }
        if bytes[p] == b'/' && p + 1 < bytes.len() {
            if let Some(next) = skip_comment(bytes, p) {
                p = next;
                continue;
            }
        }
        if bytes[p] == b'-' && p + 1 < bytes.len() && bytes[p + 1] == b'-' {
            p += 2;
            while p < bytes.len() && bytes[p] != b'\n' {
                p += 1;
            }
            continue;
        }
        match bytes[p] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        p += 1;
    }
    (depth == 0).then_some(p)
}

fn skip_balanced(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    if start >= bytes.len() || bytes[start] != open {
        return None;
    }
    let mut p = start + 1;
    let mut depth = 1usize;
    while p < bytes.len() && depth > 0 {
        if let Some(next) = skip_comment_or_literal(bytes, p) {
            p = next;
            continue;
        }
        if bytes[p] == open {
            depth += 1;
        } else if bytes[p] == close {
            depth -= 1;
        }
        p += 1;
    }
    (depth == 0).then_some(p)
}

fn skip_balanced_angles(bytes: &[u8], start: usize) -> Option<usize> {
    if start >= bytes.len() || bytes[start] != b'<' {
        return None;
    }
    let mut p = start + 1;
    let mut depth = 1usize;
    while p < bytes.len() && depth > 0 {
        if let Some(next) = skip_comment_or_literal(bytes, p) {
            p = next;
            continue;
        }
        if bytes[p] == b'<' {
            depth += 1;
        } else if bytes[p] == b'>' && !matches!(bytes[p - 1], b'-' | b'=') {
            depth -= 1;
        }
        p += 1;
    }
    (depth == 0).then_some(p)
}

/// If `ghost` is immediately preceded by `pub` or `pub(...)`, return the start byte
/// of `pub` so we do not leave a dangling visibility modifier behind.
fn find_preceding_visibility(buf: &[u8], ghost_start: usize) -> Option<usize> {
    let mut p = ghost_start;
    while p > 0 && buf[p - 1].is_ascii_whitespace() {
        p -= 1;
    }
    if p == 0 {
        return None;
    }
    // Optional `pub(...)`
    if buf[p - 1] == b')' {
        let mut depth = 1usize;
        let mut q = p - 1;
        while q > 0 && depth > 0 {
            q -= 1;
            if buf[q] == b')' {
                depth += 1;
            } else if buf[q] == b'(' {
                depth -= 1;
            }
        }
        if depth != 0 {
            return None;
        }
        p = q;
        while p > 0 && buf[p - 1].is_ascii_whitespace() {
            p -= 1;
        }
    }
    if p >= 3 && &buf[p - 3..p] == b"pub" {
        let start = p - 3;
        if start == 0 || !is_ident_continue(buf[start - 1]) {
            return Some(start);
        }
    }
    None
}

fn compact_snippet(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
        if out.chars().count() >= MAX_SNIPPET_CHARS {
            break;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_layout_preserved(src: &str, sanitized: &str) {
        assert_eq!(
            src.len(),
            sanitized.len(),
            "byte length changed:\nSRC:\n{src}\nOUT:\n{sanitized}"
        );
        let src_nl: Vec<usize> = src.match_indices('\n').map(|(i, _)| i).collect();
        let out_nl: Vec<usize> = sanitized.match_indices('\n').map(|(i, _)| i).collect();
        assert_eq!(src_nl, out_nl, "newline offsets changed");
    }

    #[test]
    fn preserves_bytes_and_lines_with_unicode_contracts() {
        let src = r#"
ghost { from Rattle.core.specs use List };

pub fn halves(n: u8) -> (u8, u8)
    requires small { n < 100 }
    ensures sum { result.0 + result.1 ≡ n }
    ensures ordered { result.0 ≤ result.1 }
{
    (n / 2, n - n / 2)
}
"#;
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        assert_eq!(prep.contracts.len(), 3);
        assert_eq!(prep.contracts[0].kind, "requires");
        assert_eq!(prep.contracts[0].name.as_deref(), Some("small"));
        assert_eq!(prep.contracts[1].kind, "ensures");
        assert_eq!(prep.contracts[1].name.as_deref(), Some("sum"));
        assert_eq!(prep.contracts[2].kind, "ensures");
        assert_eq!(prep.contracts[2].name.as_deref(), Some("ordered"));
        assert!(!prep.sanitized.contains('≡'));
        assert!(!prep.sanitized.contains('≤'));
    }

    #[test]
    fn handles_all_clause_forms_and_closure_clauses() {
        let src = r#"
pub fn below(value: u8) -> u8
    ghost limit: { ℕ }
    requires { value < limit }
    ensures { result < limit }
{
    value
}

pub fn wait(forever: bool)
    total_if { forever ≡ false }
    panics_only_if { ⊥ }
{
    while forever {}
}

pub async fn bump(n: &mut u8)
    requires { n.old < 255 }
    ensures { n.new ≡ n.old + 1 }
    canceled { n.new ≡ n.old }
{
    *n += 1;
}

pub fn greet() -> usize
    requires io { io.old ≡ [] }
    always io { specs.Own (λ calls. length calls ≤ 1) io.log }
    ensures io { length io.new ≡ 1 }
{
    1
}

pub unsafe fn keep(place: *mut u8, size: usize)
    requires* { specs.bytes_at place size }
    ensures* { specs.bytes_at place size }
{}

pub fn quiet(n: u8) -> u8
    ensures { result ≡ n }
    spec { λ run. limited_to (λ _ _. no_effects) this-clauses run }
{
    let next = |x: u8| -> u8
        requires { x < 9 }
        ensures { result ≡ x + 1 }
    { x + 1 };
    next(n)
}
"#;
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(&prep.sanitized, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "unexpected parse error in:\n{}",
            prep.sanitized
        );
        assert!(prep.contracts.iter().any(|c| c.kind == "ghost"));
        assert!(prep.contracts.iter().any(|c| c.kind == "total_if"));
        assert!(prep.contracts.iter().any(|c| c.kind == "panics_only_if"));
        assert!(prep.contracts.iter().any(|c| c.kind == "canceled"));
        assert!(prep.contracts.iter().any(|c| c.kind == "always"));
        assert!(prep.contracts.iter().any(|c| c.kind == "spec"));
        assert!(prep
            .contracts
            .iter()
            .any(|c| c.kind == "requires" && c.star));
        assert!(prep.contracts.iter().any(|c| c.kind == "ensures" && c.star));
    }

    #[test]
    fn handles_ghost_items_fields_named_impl_asm_pin_and_prove() {
        let src = r#"
pub struct Even {
    pin n: u8,
    pub ghost even: { n % 2 ≡ 0 },
}

pub trait Score {
    ghost value: { Self → ℕ };
    fn score(&self) -> u8
        ensures { result ≡ value self.now };
}

impl Score for Even as EvenScore {
    ghost value = { λ it. it.n };
    fn score(&self) -> u8 {
        let r: &pin mut u8 = &pin mut self.n;
        prove! { *r < 256 ∧ true };
        *r
    }
}

pub asm fn raw_add(a: u64, b: u64) -> u64
    ensures { result ≡ a + b }
{
    a + b
}
"#;
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(&prep.sanitized, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "unexpected parse error in:\n{}",
            prep.sanitized
        );
        let ghost_names: Vec<_> = prep
            .contracts
            .iter()
            .filter(|c| c.kind == "ghost")
            .filter_map(|c| c.name.as_deref())
            .collect();
        assert_eq!(ghost_names, vec!["even", "value", "value"]);
    }

    #[test]
    fn ignores_keywords_inside_strings_and_comments() {
        let src = r##"
// requires { foo ≡ bar }
/* ensures { x ≤ y } */
pub fn literal() -> &'static str {
    let a = "requires { not a clause }";
    let b = r#"ghost { also not a clause }"#;
    let _ = (a, b);
    "ok"
}
"##;
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        assert_eq!(prep.sanitized, src);
        assert!(prep.contracts.is_empty());
    }

    #[test]
    fn handles_pin_params_returns_let_and_untyped_closures_and_async_blocks() {
        let src = r#"
pub struct Pause {
    is_over: bool,
}

impl Pause {
    fn poll(&pin mut self, _ctx: &'a pin const u8) -> &pin mut bool {
        let pin mut local = self.is_over;
        let _ = local;
        &pin mut self.is_over
    }

    fn finish(pin self, pin x: u8, pin mut y: u8) {
        let _ = (x, y);
    }

    fn keep(pin: u8) -> u8 {
        pin
    }
}

pub fn with_closures(a: bool, b: bool) -> u8 {
    let f = ||
        requires { a ≡ true }
        ensures { result ≡ 1 }
        total_if { true }
    {
        1
    };
    let g = |x: u8|
        ensures { result ≡ x }
    {
        x
    };
    let _fut = async move
        requires { a ≡ true }
        ensures { result ≡ 2 }
    {
        2
    };
    if a || b {
        f() + g(2)
    } else {
        0
    }
}
"#;
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(&prep.sanitized, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "unexpected parse error in:\n{}",
            prep.sanitized
        );
        assert!(
            prep.sanitized
                .contains("fn keep(pin: u8) -> u8 {\n        pin\n    }"),
            "parameter named `pin` must remain intact:\n{}",
            prep.sanitized
        );
        assert!(
            prep.sanitized.contains("if a || b {"),
            "logical OR `a || b` must remain intact:\n{}",
            prep.sanitized
        );
    }

    #[test]
    fn unclosed_contract_degrades_gracefully_without_panic() {
        let src = "pub fn broken(x: u8) -> u8\n    requires { x < 10\n{ x }\n";
        let prep = prepare(src);
        assert_layout_preserved(src, &prep.sanitized);
        assert!(prep.contracts.is_empty());
    }
}
