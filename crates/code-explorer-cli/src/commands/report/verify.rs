//! Source-level checks that decide how far a suspicion can be trusted.
//!
//! The call graph is built from syntax alone: it does not see a method passed
//! as a delegate, nor which of seven `Execute` methods a call lands on. Rather
//! than hand a consultant a list of "dead code" that is mostly wrong, the audit
//! reads the sources once more and sorts what it found by the evidence it can
//! actually show:
//!
//! * a **dead-code candidate** is *strong* only if it is private, carries no
//!   attribute or override that a framework could use, and its name appears
//!   nowhere else in the code (strings and comments included, so a reflection
//!   by name is counted); it is *medium* if nothing mentions its name but it is
//!   public or overridden (API, interface implementation); it is *weak* if the
//!   name is cited elsewhere;
//! * a **cycle** is *verified* only if every edge is a direct call `Name(…)`
//!   between two methods of one C# class, in one file, whose class hierarchy
//!   is read in the code base, and no other method of the code base (or
//!   declaration of the same file) bears the same name. A call through a
//!   receiver never proves its target: its type is not resolved here.
//!
//! Nothing here quotes source code: only names, lines and counts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use code_explorer_core::graph::types::{GraphNode, NodeLabel};

/// Is a source file still the one that was indexed?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Same content as at indexing time.
    Current,
    /// Edited, replaced or deleted since: the graph says nothing reliable.
    Modified,
    /// No indexing-time digest to compare with.
    Unknown,
}

/// Lazy, cached access to the source files of the audited repository, with
/// the digests of the indexing run to tell whether a file has moved since.
pub struct Sources {
    root: Option<PathBuf>,
    memory: HashMap<String, String>,
    /// Digests recorded at indexing time (`manifest.json`), by path.
    indexed: Option<HashMap<String, String>>,
    /// Indexable files on disk that the indexing run did not see (sorted).
    added: Vec<String>,
    code_cache: RefCell<HashMap<String, Option<Rc<Vec<String>>>>>,
}

fn path_key(path: &str) -> String {
    path.replace('\\', "/")
}

/// The digest the indexer recorded for a file's content: a file that is not
/// valid UTF-8 was indexed as empty text.
fn index_digest(bytes: &[u8]) -> String {
    let text = String::from_utf8(bytes.to_vec()).unwrap_or_default();
    code_explorer_ingest::manifest::compute_hash_from_content(&text)
}

impl Sources {
    /// Read from `root` on disk (files over 2 MB are ignored).
    pub fn from_dir(root: &Path) -> Self {
        Self {
            root: Some(root.to_path_buf()),
            memory: HashMap::new(),
            indexed: None,
            added: Vec::new(),
            code_cache: RefCell::default(),
        }
    }

    /// In-memory sources, for tests.
    #[cfg(test)]
    pub fn from_map(files: &[(&str, &str)]) -> Self {
        Self {
            root: None,
            memory: files
                .iter()
                .map(|(p, c)| (p.to_string(), c.to_string()))
                .collect(),
            indexed: None,
            added: Vec::new(),
            code_cache: RefCell::default(),
        }
    }

    /// Attach the digests of the indexing run (path -> SHA-256 of content).
    pub fn with_index_digests(mut self, digests: HashMap<String, String>) -> Self {
        self.indexed = Some(digests);
        self
    }

    /// Say which indexable files exist now: those the manifest does not know
    /// are *added* since the indexing run.
    pub fn with_current_files(mut self, current: &[String]) -> Self {
        if let Some(indexed) = &self.indexed {
            let mut added: Vec<String> = current
                .iter()
                .filter(|p| !indexed.contains_key(*p))
                .cloned()
                .collect();
            added.sort();
            self.added = added;
        }
        self
    }

    /// Every file of the audited code base, sorted: the files of the indexing
    /// run, or the in-memory files of a test.
    #[cfg(test)]
    pub fn known_files(&self) -> Vec<String> {
        let mut files: Vec<String> = match &self.indexed {
            Some(indexed) => indexed.keys().cloned().collect(),
            None => self.memory.keys().cloned().collect(),
        };
        files.sort();
        files
    }

    /// Files added since the indexing run: the index misses them, so nothing
    /// it says about "who calls what" or "who mentions a name" is complete.
    pub fn added_files(&self) -> &[String] {
        &self.added
    }

    fn read_bytes(&self, key: &str) -> Option<Vec<u8>> {
        match &self.root {
            Some(root) => {
                let full = root.join(key);
                match std::fs::metadata(&full) {
                    Ok(m) if m.len() <= 2 * 1024 * 1024 => std::fs::read(&full).ok(),
                    _ => None,
                }
            }
            None => self.memory.get(key).map(|t| t.as_bytes().to_vec()),
        }
    }

    /// The same lines with comments and string/char literals blanked out
    /// (line numbers and columns kept): what is left is syntax. A call that
    /// only appears in a comment or a string is not a call.
    pub fn code_lines(&self, path: &str) -> Option<Rc<Vec<String>>> {
        let key = path_key(path);
        if let Some(hit) = self.code_cache.borrow().get(&key) {
            return hit.clone();
        }
        let ext = key
            .rsplit_once('.')
            .map_or("", |(_, e)| e)
            .to_ascii_lowercase();
        let code = self.read_bytes(&key).map(|b| {
            let stripped = strip_comments_and_strings(&String::from_utf8_lossy(&b), &ext);
            Rc::new(stripped.lines().map(str::to_string).collect::<Vec<_>>())
        });
        self.code_cache.borrow_mut().insert(key, code.clone());
        code
    }

    /// Has this file changed since it was indexed?
    pub fn freshness(&self, path: &str) -> Freshness {
        let key = path_key(path);
        let Some(indexed) = &self.indexed else {
            // In-memory sources (tests) have nothing to be stale against.
            return if self.root.is_none() {
                Freshness::Current
            } else {
                Freshness::Unknown
            };
        };
        let Some(expected) = indexed.get(&key) else {
            return Freshness::Unknown;
        };
        match self.read_bytes(&key) {
            Some(bytes) if &index_digest(&bytes) == expected => Freshness::Current,
            _ => Freshness::Modified,
        }
    }

    /// Whether digests exist, how many files were compared, which of them
    /// changed since indexing (sorted), and which indexable files were added.
    pub fn index_report(&self) -> IndexReport {
        let Some(indexed) = &self.indexed else {
            return IndexReport::default();
        };
        let mut modified: Vec<String> = indexed
            .keys()
            .filter(|p| self.freshness(p) == Freshness::Modified)
            .cloned()
            .collect();
        modified.sort();
        IndexReport {
            digests_available: true,
            compared: indexed.len(),
            modified,
            added: self.added.clone(),
        }
    }
}

/// What the comparison of the index with the disk found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexReport {
    pub digests_available: bool,
    pub compared: usize,
    pub modified: Vec<String>,
    pub added: Vec<String>,
}

/// End (exclusive) of the C# string literal whose opening quote is at `i`:
/// regular, verbatim (`@"…"`), interpolated (`$"…{expr}…"`, whose holes may
/// hold strings and chars of their own) or raw (`"""…"""`). `None` when it
/// does not close.
fn cs_string_end(chars: &[char], i: usize) -> Option<usize> {
    let n = chars.len();
    let quotes = chars[i..].iter().take_while(|c| **c == '"').count();
    if quotes >= 3 {
        // A raw string ends with as many quotes as it starts with.
        let mut j = i + quotes;
        while j < n {
            if chars[j] == '"' {
                let run = chars[j..].iter().take_while(|c| **c == '"').count();
                if run >= quotes {
                    return Some(j + run);
                }
                j += run;
            } else {
                j += 1;
            }
        }
        return None;
    }
    let prefix: Vec<char> = chars[..i]
        .iter()
        .rev()
        .take_while(|c| matches!(c, '$' | '@'))
        .copied()
        .collect();
    let verbatim = prefix.contains(&'@');
    let interpolated = prefix.contains(&'$');
    let mut depth = 0usize;
    let mut j = i + 1;
    while j < n {
        let d = chars[j];
        if depth > 0 {
            match d {
                '{' => depth += 1,
                '}' => depth -= 1,
                '"' => {
                    j = cs_string_end(chars, j)?;
                    continue;
                }
                '\'' => {
                    let mut k = j + 1;
                    while k < n && chars[k] != '\'' && chars[k] != '\n' {
                        k += if chars[k] == '\\' { 2 } else { 1 };
                    }
                    if chars.get(k) != Some(&'\'') {
                        return None;
                    }
                    j = k + 1;
                    continue;
                }
                _ => {}
            }
            j += 1;
            continue;
        }
        match d {
            '{' if interpolated && chars.get(j + 1) == Some(&'{') => {
                j += 2;
                continue;
            }
            '{' if interpolated => depth = 1,
            '"' if verbatim && chars.get(j + 1) == Some(&'"') => {
                j += 2;
                continue;
            }
            '"' => return Some(j + 1),
            '\\' if !verbatim => {
                j += 2;
                continue;
            }
            '\n' if !verbatim => return None,
            _ => {}
        }
        j += 1;
    }
    None
}

/// Blank out comments and string / char literals, keeping every newline and
/// column. C-like languages (`//`, `/* */`), hash-comment languages (`#`),
/// verbatim and triple-quoted strings are handled; this is a scanner, not a
/// parser, and errs toward leaving code visible.
pub fn strip_comments_and_strings(text: &str, ext: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let slash = !matches!(
        ext,
        "py" | "rb" | "sh" | "bash" | "yml" | "yaml" | "toml" | "r" | "pl"
    );
    let hash = matches!(
        ext,
        "py" | "rb" | "sh" | "bash" | "yml" | "yaml" | "toml" | "r" | "pl" | "php"
    );
    let triple = ext == "py";
    let mut out = String::with_capacity(text.len());
    let blank = |out: &mut String, c: char| out.push(if c == '\n' { '\n' } else { ' ' });
    let mut i = 0;
    while i < n {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if slash && c == '/' && next == Some('/') {
            while i < n && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if slash && c == '/' && next == Some('*') {
            out.push_str("  ");
            i += 2;
            while i < n && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                blank(&mut out, chars[i]);
                i += 1;
            }
            if i < n {
                out.push_str("  ");
                i += 2;
            }
            continue;
        }
        if hash && c == '#' {
            while i < n && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // C#: verbatim, interpolated (holes may hold strings of their own)
        // and raw string literals.
        if c == '"' && ext == "cs" {
            match cs_string_end(&chars, i) {
                Some(e) => {
                    for &d in &chars[i..e] {
                        blank(&mut out, d);
                    }
                    i = e;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            }
            continue;
        }
        if c == '"' || c == '\'' || c == '`' {
            let verbatim = c == '"' && i > 0 && chars[i - 1] == '@';
            let is_triple = triple
                && (c == '"' || c == '\'')
                && chars.get(i + 1) == Some(&c)
                && chars.get(i + 2) == Some(&c);
            let multiline = verbatim || is_triple || c == '`';
            // Find the end of the literal; None when it does not close.
            let mut j = i + if is_triple { 3 } else { 1 };
            let mut end: Option<usize> = None;
            while j < n {
                let d = chars[j];
                if is_triple {
                    if d == c && chars.get(j + 1) == Some(&c) && chars.get(j + 2) == Some(&c) {
                        end = Some(j + 3);
                        break;
                    }
                } else if verbatim && d == '"' {
                    if chars.get(j + 1) == Some(&'"') {
                        j += 2;
                        continue;
                    }
                    end = Some(j + 1);
                    break;
                } else if d == '\\' && !verbatim {
                    j += 2;
                    continue;
                } else if d == c {
                    end = Some(j + 1);
                    break;
                } else if d == '\n' && !multiline {
                    break;
                }
                j += 1;
            }
            match end {
                Some(e) => {
                    for &d in &chars[i..e] {
                        blank(&mut out, d);
                    }
                    i = e;
                }
                None => {
                    // An apostrophe, a lifetime, an unclosed quote: not a
                    // literal. Keep it as it is.
                    out.push(c);
                    i += 1;
                }
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// What the line that declares a symbol says about who may call it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Declaration {
    pub private: bool,
    pub public: bool,
    pub is_override: bool,
    /// An attribute / annotation sits right above: a framework may call it.
    pub has_attribute: bool,
}

fn has_token(line: &str, token: &str) -> bool {
    line.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|t| t == token)
}

/// Read the declaration of the symbol that starts at `start_line` (1-based).
pub fn declaration_of(sources: &Sources, path: &str, start_line: u32) -> Option<Declaration> {
    let lines = sources.code_lines(path)?;
    let idx = (start_line as usize).checked_sub(1)?;
    let line = lines.get(idx)?;
    // The attribute (`[Fact]`, `@Override`…) sits on the line right above.
    let above_is_attribute = lines[..idx]
        .iter()
        .rev()
        .map(|l| l.trim_start())
        .find(|l| !l.is_empty())
        .is_some_and(|l| (l.starts_with('[') && !l.starts_with("[]")) || l.starts_with('@'));
    Some(Declaration {
        private: has_token(line, "private"),
        public: has_token(line, "public")
            || has_token(line, "protected")
            || has_token(line, "internal"),
        is_override: has_token(line, "override")
            || has_token(line, "virtual")
            || has_token(line, "abstract"),
        has_attribute: above_is_attribute,
    })
}

/// How far a dead-code candidate can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadEvidence {
    /// Private, no attribute, name cited nowhere else.
    Strong,
    /// Name cited nowhere else, but public / overridden / attributed.
    Medium,
    /// Name cited elsewhere: probably called in a way the graph missed.
    Weak,
    /// Sources not read: no evidence either way.
    Unchecked,
}

impl DeadEvidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Medium => "medium",
            Self::Weak => "weak",
            Self::Unchecked => "unchecked",
        }
    }

    pub fn label_fr(self) -> &'static str {
        match self {
            Self::Strong => "forte : privée, nom cité nulle part ailleurs",
            Self::Medium => "moyenne : nom cité nulle part, mais publique, redéfinie ou annotée",
            Self::Weak => "faible : nom cité ailleurs",
            Self::Unchecked => "non vérifiée",
        }
    }
}

pub fn dead_evidence(mentions: Option<u32>, decl: Option<Declaration>) -> DeadEvidence {
    match mentions {
        None => DeadEvidence::Unchecked,
        Some(m) if m > 0 => DeadEvidence::Weak,
        Some(_) => match decl {
            Some(d) if d.private && !d.is_override && !d.has_attribute && !d.public => {
                DeadEvidence::Strong
            }
            _ => DeadEvidence::Medium,
        },
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ── Reading a name in stripped code ──────────────────────────────────────
//
// Nothing here resolves a type. A name is classified by the syntax right
// around it, read over the whole text: a declaration split across lines is
// still a declaration.

/// How a name is used at one place of the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// `Name(…)` with only an operator, a punctuation or a keyword such as
    /// `return` before it: a direct call.
    DirectCall,
    /// `x.Name`, `x?.Name`, `X::Name`, `p->Name`: a member of something else.
    Member { call: bool },
    /// `int Name(…) {`, `Task<int>⏎ Name(…) =>`: a method or a local function.
    Declaration,
    /// A variable, a parameter, a delegate, a type, `new Name(…)`…
    Other,
}

/// Keywords after which `Name(` is a call, not a declaration.
const CALL_WORDS: &[&str] = &[
    "return", "await", "else", "throw", "in", "do", "when", "yield", "case", "select", "where",
    "orderby", "by", "on", "equals", "group",
];
const OPERATOR_CHARS: &str = "=<>!+-*/%&|^~?:.";

/// What comes right before a position, spaces and line breaks skipped.
#[derive(Debug, PartialEq, Eq)]
enum Before {
    Start,
    Word(String),
    Operator(String),
    Punctuation(char),
}

/// The token before `at`, and where that token starts.
fn before(text: &[char], at: usize) -> (Before, usize) {
    let mut i = at;
    // A verbatim identifier `@Next` is `Next`.
    if i > 0 && text[i - 1] == '@' {
        i -= 1;
    }
    while i > 0 && text[i - 1].is_whitespace() {
        i -= 1;
    }
    if i == 0 {
        return (Before::Start, 0);
    }
    let end = i;
    let c = text[i - 1];
    if is_ident_char(c) {
        while i > 0 && is_ident_char(text[i - 1]) {
            i -= 1;
        }
        return (Before::Word(text[i..end].iter().collect()), i);
    }
    if OPERATOR_CHARS.contains(c) {
        while i > 0 && OPERATOR_CHARS.contains(text[i - 1]) {
            i -= 1;
        }
        return (Before::Operator(text[i..end].iter().collect()), i);
    }
    (Before::Punctuation(c), i - 1)
}

fn is_member_access(op: &str) -> bool {
    op.ends_with('.') || op.ends_with("::") || op.ends_with("->")
}

fn skip_spaces(text: &[char], mut i: usize) -> usize {
    while text.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    i
}

/// Index just past the bracket that closes the one at `open`.
fn past_closing(text: &[char], open: usize, (o, c): (char, char)) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &ch) in text.iter().enumerate().skip(open) {
        if ch == o {
            depth += 1;
        } else if ch == c {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(k + 1);
            }
        }
    }
    None
}

/// The `(` that opens the argument (or parameter) list right after a name,
/// type arguments `<…>` skipped.
fn open_paren_after(text: &[char], end: usize) -> Option<usize> {
    let mut i = skip_spaces(text, end);
    if text.get(i) == Some(&'<') {
        let mut depth = 0usize;
        loop {
            match *text.get(i)? {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                c if is_ident_char(c)
                    || c.is_whitespace()
                    || matches!(c, ',' | '.' | '[' | ']' | '?') => {}
                _ => return None,
            }
            i += 1;
        }
        i = skip_spaces(text, i + 1);
    }
    (text.get(i) == Some(&'(')).then_some(i)
}

/// What follows a closed argument or parameter list.
#[derive(Debug, PartialEq, Eq)]
enum Follow {
    /// `{`, `=>` or `where`: the list was a declaration's.
    Body,
    Semicolon,
    Other,
}

fn follow(text: &[char], past: usize) -> Follow {
    let i = skip_spaces(text, past);
    match text.get(i) {
        Some('{') => Follow::Body,
        Some('=') if text.get(i + 1) == Some(&'>') => Follow::Body,
        Some(';') => Follow::Semicolon,
        Some(c) if is_ident_char(*c) => {
            let word: String = text[i..]
                .iter()
                .take_while(|c| is_ident_char(**c))
                .collect();
            if word == "where" {
                Follow::Body
            } else {
                Follow::Other
            }
        }
        _ => Follow::Other,
    }
}

/// The words of the statement that ends at `at`, back to the previous `;`,
/// `{` or `}`.
fn statement_words_before(text: &[char], at: usize) -> Vec<String> {
    let start = text[..at]
        .iter()
        .rposition(|c| matches!(c, ';' | '{' | '}'))
        .map_or(0, |p| p + 1);
    text[start..at]
        .iter()
        .collect::<String>()
        .split(|c: char| !is_ident_char(c))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn classify(text: &[char], at: usize, len: usize) -> Use {
    let open = open_paren_after(text, at + len);
    let (b, _) = before(text, at);
    if let Before::Operator(op) = &b {
        if is_member_access(op) {
            return Use::Member {
                call: open.is_some(),
            };
        }
    }
    let Some(open) = open else {
        return Use::Other;
    };
    if let Before::Word(w) = &b {
        if w == "new" {
            return Use::Other;
        }
        // `int Next(`, `static Next(`: a type or a modifier before the name.
        if !CALL_WORDS.contains(&w.as_str()) {
            return Use::Declaration;
        }
    }
    // `(int, int) Next(…) {`, `int? Next(…) =>`: what follows the list
    // tells a declaration from a call.
    match past_closing(text, open, ('(', ')')).map(|p| follow(text, p)) {
        None | Some(Follow::Body) => Use::Declaration,
        Some(Follow::Semicolon)
            if statement_words_before(text, at)
                .iter()
                .any(|w| matches!(w.as_str(), "abstract" | "extern" | "partial" | "delegate")) =>
        {
            Use::Declaration
        }
        _ => Use::DirectCall,
    }
}

/// Every place where `name` appears as a whole word, with its use.
fn uses_of(text: &[char], name: &str) -> Vec<(usize, Use)> {
    let needle: Vec<char> = name.chars().collect();
    let n = needle.len();
    let mut out = Vec::new();
    if n == 0 || text.len() < n {
        return out;
    }
    for at in 0..=text.len() - n {
        if text[at..at + n] == needle[..]
            && (at == 0 || !is_ident_char(text[at - 1]))
            && text.get(at + n).map_or(true, |c| !is_ident_char(*c))
        {
            out.push((at, classify(text, at, n)));
        }
    }
    out
}

fn joined(lines: &[String]) -> Vec<char> {
    lines.join("\n").chars().collect()
}

/// How many times `name` is *declared* in these lines (method, local
/// function; every overload counts), as opposed to called, whatever the
/// layout.
pub fn declaration_count(lines: &[String], name: &str) -> usize {
    uses_of(&joined(lines), name)
        .iter()
        .filter(|(_, u)| *u == Use::Declaration)
        .count()
}

/// The receiver written before the member access at `at`: an identifier,
/// or `expression` for a chain or a call.
fn receiver_before(text: &[char], at: usize) -> String {
    let (_, op_start) = before(text, at);
    match before(text, op_start) {
        (Before::Word(w), start) => match before(text, start).0 {
            Before::Operator(op) if is_member_access(&op) => "expression".to_string(),
            _ => w,
        },
        _ => "expression".to_string(),
    }
}

// ── Types of the code base ──────────────────────────────────────────────

/// Where the graph places the declaration of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDecl {
    pub file: String,
    /// 1-based line.
    pub line: u32,
    pub interface: bool,
}

/// Every type of the code base (classes, structs, records, interfaces,
/// enums, delegates) by simple name. A name borne by several types, or by
/// none, resolves to nothing.
#[derive(Debug, Clone, Default)]
pub struct TypeIndex {
    by_name: HashMap<String, Vec<TypeDecl>>,
}

impl TypeIndex {
    pub fn add(&mut self, name: &str, decl: TypeDecl) {
        self.by_name.entry(name.to_string()).or_default().push(decl);
    }

    fn unique(&self, name: &str) -> Option<&TypeDecl> {
        match self.by_name.get(name).map(Vec::as_slice) {
            Some([one]) => Some(one),
            _ => None,
        }
    }
}

/// What the declaration line(s) of a type say: `partial`, interface or not,
/// its bases (generic arguments and record arguments removed), its words.
struct Header {
    partial: bool,
    interface: bool,
    bases: Vec<String>,
    words: Vec<String>,
}

/// Read the declaration of `name` from its line up to its `{` (or the `;` of
/// a record without body).
fn type_header(sources: &Sources, decl: &TypeDecl, name: &str) -> Option<Header> {
    let lines = sources.code_lines(&decl.file)?;
    let from = (decl.line as usize).checked_sub(1)?;
    let mut text: Vec<char> = Vec::new();
    let mut depth = 0i32;
    'read: for line in lines.iter().skip(from).take(60) {
        for c in line.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' | ';' if depth <= 0 => break 'read,
                _ => {}
            }
            text.push(c);
        }
        text.push('\n');
    }
    // The name right after `class`, `struct`, `record` or `interface`.
    let found = uses_of(&text, name)
        .into_iter()
        .find_map(|(at, _)| match before(&text, at).0 {
            Before::Word(k)
                if matches!(k.as_str(), "class" | "struct" | "record" | "interface") =>
            {
                Some((at, k == "interface"))
            }
            _ => None,
        });
    let (at, interface) = found?;
    let words_of = |chars: &[char]| -> Vec<String> {
        chars
            .iter()
            .collect::<String>()
            .split(|c: char| !is_ident_char(c))
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let partial = words_of(&text[..at]).iter().any(|w| w == "partial");
    let mut i = skip_spaces(&text, at + name.chars().count());
    if text.get(i) == Some(&'<') {
        i = skip_spaces(&text, past_closing(&text, i, ('<', '>'))?);
    }
    if text.get(i) == Some(&'(') {
        i = skip_spaces(&text, past_closing(&text, i, ('(', ')'))?);
    }
    let mut bases = Vec::new();
    if text.get(i) == Some(&':') {
        let list = &text[i + 1..];
        let mut piece = String::new();
        let mut depth = 0i32;
        let mut k = 0;
        while k < list.len() {
            let c = list[k];
            if depth == 0 && c.is_alphabetic() && (k == 0 || !is_ident_char(list[k - 1])) {
                let word: String = list[k..]
                    .iter()
                    .take_while(|c| is_ident_char(**c))
                    .collect();
                if word == "where" {
                    break;
                }
            }
            match c {
                '<' | '(' => depth += 1,
                '>' | ')' => depth -= 1,
                ',' if depth == 0 => {
                    bases.push(std::mem::take(&mut piece));
                    k += 1;
                    continue;
                }
                _ => {}
            }
            piece.push(c);
            k += 1;
        }
        bases.push(piece);
        bases = bases
            .into_iter()
            .map(|b| {
                // `Base<T>(a, b)` -> `Base`; `global::X` -> `X`.
                let cut = b.find(['<', '(']).unwrap_or(b.len());
                let b = b[..cut].trim();
                b.strip_prefix("global::").unwrap_or(b).trim().to_string()
            })
            .filter(|b| !b.is_empty())
            .collect();
    }
    Some(Header {
        partial,
        interface,
        bases,
        words: words_of(&text[at..]),
    })
}

/// The namespace a file declares: empty for the global namespace, `None`
/// when it declares several (the nearest one is then unknown).
fn namespace_of_file(lines: &[String]) -> Option<String> {
    let mut found: Vec<String> = lines
        .iter()
        .filter_map(|l| {
            let rest = l.trim_start().strip_prefix("namespace")?;
            rest.starts_with(char::is_whitespace).then(|| {
                rest.trim_start()
                    .chars()
                    .take_while(|c| is_ident_char(*c) || *c == '.')
                    .collect::<String>()
            })
        })
        .collect();
    match found.len() {
        0 => Some(String::new()),
        1 => found.pop(),
        _ => None,
    }
}

/// Why the members that a direct call made in `class` can reach are not all
/// declared in the code base, or `None` when they are: the class is the only
/// type of its name, declared in `file` (when given), not `partial`, and each
/// of its bases is an interface or a class of the code base, declared in the
/// same namespace as the file that names it, whose own hierarchy obeys the
/// same rule. A base outside the code base (`System.Random`) may declare an
/// overload the call lands on; a base of the code base declared in another
/// namespace may not be the one the name denotes (`using System;` makes
/// `Random` the external one).
fn hierarchy_problem(
    sources: &Sources,
    types: &TypeIndex,
    class: &str,
    file: Option<&str>,
    callee_name: &str,
    seen: &mut Vec<String>,
) -> Option<String> {
    if seen.len() > 16 || seen.iter().any(|s| s == class) {
        return Some(format!("hiérarchie de {class} trop profonde ou circulaire"));
    }
    seen.push(class.to_string());
    let Some(decl) = types.unique(class) else {
        return Some(format!(
            "{class} : aucun ou plusieurs types de ce nom dans le dépôt"
        ));
    };
    if let Some(f) = file {
        if path_key(f) != path_key(&decl.file) {
            return Some(format!(
                "{class} n'est pas déclarée dans le fichier de l'appelant"
            ));
        }
    }
    // The caller's own file is checked with the call itself.
    if file.is_none()
        && sources
            .code_lines(&decl.file)
            .is_some_and(|lines| has_unicode_escape(&lines))
    {
        return Some(format!(
            "échappement Unicode (\\u…) dans le fichier de {class} : un identifiant peut s'y écrire autrement"
        ));
    }
    if file.is_none()
        && sources
            .code_lines(&decl.file)
            .is_some_and(|lines| has_conditional_compilation(&lines))
    {
        return Some(format!(
            "compilation conditionnelle (#if) dans le fichier de {class} : sa déclaration compilée n'est pas lue"
        ));
    }
    let Some(h) = type_header(sources, decl, class) else {
        return Some(format!("déclaration de {class} illisible"));
    };
    if h.partial {
        return Some(format!(
            "{class} est partielle : ses autres parties ne sont pas lues"
        ));
    }
    if file.is_some() && h.words.iter().any(|w| w == callee_name) {
        return Some(format!(
            "« {callee_name} » figure dans la déclaration de {class} (paramètre de constructeur principal ?)"
        ));
    }
    let namespace = sources
        .code_lines(&decl.file)
        .and_then(|lines| namespace_of_file(&lines));
    for base in &h.bases {
        let resolved = if base.contains('.') {
            None
        } else {
            types.unique(base)
        };
        match resolved {
            None => {
                return Some(format!(
                    "{class} hérite de {base}, type hors du dépôt ou non résolu"
                ))
            }
            Some(d)
                if namespace.is_none()
                    || sources
                        .code_lines(&d.file)
                        .and_then(|lines| namespace_of_file(&lines))
                        != namespace =>
            {
                return Some(format!(
                    "{class} hérite de {base} : le type du dépôt de ce nom n'est pas déclaré dans le même espace de noms, le nom peut désigner un type externe"
                ))
            }
            // A class does not reach the members of its interfaces by a
            // direct call; an interface reaches those of its bases.
            Some(d) if d.interface && !h.interface => {}
            Some(_) => {
                if let Some(p) = hierarchy_problem(sources, types, base, None, callee_name, seen) {
                    return Some(p);
                }
            }
        }
    }
    None
}

// ── Verifying a call-graph edge ─────────────────────────────────────────

/// The check of one call-graph edge `caller -> callee`.
#[derive(Debug, Clone)]
pub struct EdgeProof {
    pub caller: String,
    pub callee: String,
    /// The caller's body contains a call to the callee's name.
    pub call_found: bool,
    /// …and one of those calls provably lands on the callee: a direct call
    /// between two methods of one C# class whose hierarchy is read.
    pub target_proven: bool,
    /// Why the target is not proven.
    pub unproven: Vec<String>,
    /// Other code-base methods bearing the callee's name.
    pub homonyms: usize,
    /// Declarations of that name in the callee's own file, overloads
    /// included (overloads share one graph node).
    pub declarations_in_file: usize,
    /// Files whose content differs from what was indexed (or whose digest is
    /// unknown): the graph's edge cannot be trusted against them.
    pub unfresh_files: Vec<String>,
}

impl EdgeProof {
    pub fn ok(&self) -> bool {
        self.call_found
            && self.target_proven
            && self.homonyms == 0
            && self.declarations_in_file == 1
            && self.unfresh_files.is_empty()
    }

    pub fn problem(&self) -> Option<String> {
        if self.ok() {
            return None;
        }
        let mut why = Vec::new();
        if !self.unfresh_files.is_empty() {
            why.push(format!(
                "fichier modifié depuis l'indexation, index périmé ({})",
                self.unfresh_files.join(", ")
            ));
        }
        if !self.call_found {
            why.push(
                "appel (hors commentaire et chaîne) non retrouvé dans le corps de l'appelant"
                    .to_string(),
            );
        }
        if !self.target_proven && !self.unproven.is_empty() {
            why.push(format!("cible non prouvée : {}", self.unproven.join(" ; ")));
        }
        if self.homonyms > 0 {
            why.push(format!(
                "{} autre(s) méthode(s) du même nom dans le code",
                self.homonyms
            ));
        }
        if self.declarations_in_file > 1 {
            why.push(format!(
                "{} déclarations du même nom dans le fichier de la cible (surcharges comprises)",
                self.declarations_in_file
            ));
        } else if self.declarations_in_file == 0 {
            why.push("déclaration de la cible non retrouvée dans son fichier".to_string());
        }
        Some(format!(
            "{} → {} : {}",
            self.caller,
            self.callee,
            why.join(" ; ")
        ))
    }
}

/// The enclosing classes of an edge's two ends, and the types of the code
/// base to read the caller's class hierarchy.
#[derive(Debug, Clone, Copy)]
pub struct ClassInfo<'a> {
    pub caller: Option<&'a str>,
    pub callee: Option<&'a str>,
    pub types: &'a TypeIndex,
}

/// Members every C# type inherits from `object` (or a record synthesizes): a
/// direct call may land on them whatever the class declares.
const OBJECT_MEMBERS: &[&str] = &[
    "Equals",
    "GetHashCode",
    "GetType",
    "ToString",
    "MemberwiseClone",
    "ReferenceEquals",
    "Finalize",
    "Deconstruct",
    "PrintMembers",
];

fn extension(path: &str) -> String {
    path.rsplit_once('.')
        .map_or("", |(_, e)| e)
        .to_ascii_lowercase()
}

/// `\u0065`: C# lets an identifier be written with Unicode escapes
/// (`N\u0065xt` is `Next`), which a reading by text does not match. In
/// stripped code, strings and chars are blank: what is left is an identifier.
fn has_unicode_escape(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("\\u") || l.contains("\\U"))
}

/// `#if` / `#elif` / `#else`: the code read is not necessarily the code
/// compiled.
fn has_conditional_compilation(lines: &[String]) -> bool {
    lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("#if") || t.starts_with("#elif") || t.starts_with("#else")
    })
}

/// `[Conditional("…")]` on the callee: its calls may be compiled out.
fn conditional_attribute(lines: &[String], callee: &GraphNode) -> bool {
    let Some(start) = callee
        .properties
        .start_line
        .and_then(|s| (s as usize).checked_sub(1))
    else {
        return false;
    };
    let start = start.min(lines.len());
    let mut from = start;
    while from > 0 && {
        let t = lines[from - 1].trim();
        t.is_empty() || t.starts_with('[')
    } {
        from -= 1;
    }
    let mut to = start;
    while to < lines.len() && to < start + 5 && !has_token(&lines[to], &callee.properties.name) {
        to += 1;
    }
    lines[from..(to + 1).min(lines.len())]
        .iter()
        .any(|l| has_token(l, "Conditional") || has_token(l, "ConditionalAttribute"))
}

/// What keeps a direct call `Name(…)` from proving that it lands on the
/// callee. Empty when the call is between two methods of one C# class, in
/// one file, whose hierarchy is read in the code base.
fn direct_call_problems(
    sources: &Sources,
    caller: &GraphNode,
    callee: &GraphNode,
    callee_file: &[String],
    info: ClassInfo<'_>,
) -> Vec<String> {
    let name = &callee.properties.name;
    let (from, to) = (&caller.properties.file_path, &callee.properties.file_path);
    for path in [from, to] {
        let ext = extension(path);
        if ext != "cs" {
            return vec![format!(
                "vérification des appels limitée au C# (fichier .{ext})"
            )];
        }
    }
    if path_key(from) != path_key(to) || info.caller.is_none() || info.caller != info.callee {
        return vec![
            "appel non qualifié vers une méthode qui n'est pas dans la même classe du même fichier (classe de base, autre classe ou import possibles)"
                .to_string(),
        ];
    }
    let mut why = Vec::new();
    if callee.label == NodeLabel::Constructor {
        why.push("la cible est un constructeur".to_string());
    }
    if OBJECT_MEMBERS.contains(&name.as_str()) {
        why.push(format!(
            "« {name} » est aussi un membre hérité d'object : l'appel peut viser celui-ci"
        ));
    }
    if has_unicode_escape(callee_file) {
        why.push(
            "échappement Unicode (\\u…) dans le code du fichier : un identifiant peut s'y écrire autrement"
                .to_string(),
        );
    }
    if has_conditional_compilation(callee_file) {
        why.push(
            "compilation conditionnelle (#if) dans le fichier : le code compilé n'est pas lu"
                .to_string(),
        );
    }
    if conditional_attribute(callee_file, callee) {
        why.push(
            "la cible porte [Conditional] : l'appel peut être retiré à la compilation".to_string(),
        );
    }
    if let Some(class) = info.caller {
        if let Some(p) = hierarchy_problem(
            sources,
            info.types,
            class,
            Some(from),
            name,
            &mut Vec::new(),
        ) {
            why.push(p);
        }
    }
    why
}

/// Why a call through a receiver proves nothing.
fn receiver_problem(receiver: &str) -> String {
    match receiver {
        "this" => "appel via this : une méthode d'extension hors du dépôt peut recevoir l'appel".to_string(),
        "base" => "appel via base : la cible est une méthode d'une classe de base".to_string(),
        "expression" => "appel sur une expression : type du récepteur non résolu".to_string(),
        r => format!(
            "appel via un récepteur dont le type n'est pas prouvé ({r}) : variable, champ, propriété ou nom de classe, d'un type externe ou non résolu possible"
        ),
    }
}

/// Verify one edge against the sources. `same_name` is how many nodes of the
/// graph bear the callee's name (itself included); `info` carries the
/// enclosing classes of the two methods, when they have one.
///
/// Only one kind of call is ever proven: a direct call `Name(…)` from a
/// method to a method of the same C# class, in the same file, when the class
/// hierarchy is read in the code base and the caller's body uses the name in
/// no other way. A call through a receiver (`this.`, a variable, a field, a
/// property, a class name, an expression) proves nothing: its target depends
/// on a type this reading does not resolve.
pub fn verify_edge(
    sources: &Sources,
    caller: &GraphNode,
    callee: &GraphNode,
    same_name: usize,
    info: ClassInfo<'_>,
) -> EdgeProof {
    let callee_name = &callee.properties.name;
    let caller_file = sources
        .code_lines(&caller.properties.file_path)
        .unwrap_or_default();
    let callee_file = sources
        .code_lines(&callee.properties.file_path)
        .unwrap_or_default();
    let (mut call_found, mut direct, mut hidden) = (false, false, false);
    let mut receivers: Vec<String> = Vec::new();
    if let Some((from, to)) = caller
        .properties
        .start_line
        .zip(caller.properties.end_line)
        .and_then(|(s, e)| {
            let from = (s as usize).saturating_sub(1);
            let to = (e as usize).min(caller_file.len());
            (from < to).then_some((from, to))
        })
    {
        let body = joined(&caller_file[from..to]);
        for (at, u) in uses_of(&body, callee_name) {
            match u {
                Use::DirectCall => {
                    call_found = true;
                    direct = true;
                }
                Use::Member { call: true } => {
                    call_found = true;
                    let r = receiver_before(&body, at);
                    if !receivers.contains(&r) {
                        receivers.push(r);
                    }
                }
                Use::Member { call: false } => {}
                // A local, a parameter, a delegate or a local function of
                // that name hides the method from a direct call.
                Use::Declaration | Use::Other => hidden = true,
            }
        }
    }
    let mut unproven: Vec<String> = Vec::new();
    if hidden {
        unproven.push(format!(
            "le nom « {callee_name} » est aussi déclaré ou employé autrement que comme appel direct dans le corps de l'appelant (variable locale, paramètre, délégué ou fonction locale)"
        ));
    }
    if direct {
        unproven.extend(direct_call_problems(
            sources,
            caller,
            callee,
            &callee_file,
            info,
        ));
    } else {
        unproven.extend(receivers.iter().map(|r| receiver_problem(r)));
    }
    let declarations_in_file = declaration_count(&callee_file, callee_name);
    EdgeProof {
        caller: caller.properties.name.clone(),
        callee: callee_name.clone(),
        call_found,
        target_proven: direct && unproven.is_empty(),
        unproven,
        homonyms: same_name.saturating_sub(1),
        declarations_in_file,
        unfresh_files: {
            let mut files = vec![
                caller.properties.file_path.clone(),
                callee.properties.file_path.clone(),
            ];
            files.dedup();
            files
                .into_iter()
                .filter(|f| sources.freshness(f) != Freshness::Current)
                .collect()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The types declared in in-memory sources, as the graph lists them
    /// (name, file, line of the declaration).
    fn types_of(s: &Sources) -> &'static TypeIndex {
        let mut t = TypeIndex::default();
        for path in s.known_files() {
            let lines = s.code_lines(&path).unwrap_or_default();
            for (i, line) in lines.iter().enumerate() {
                let words: Vec<&str> = line
                    .split(|c: char| !is_ident_char(c))
                    .filter(|w| !w.is_empty())
                    .collect();
                for w in words.windows(2) {
                    // One node per name and file, as the graph's identifiers.
                    let known = t
                        .by_name
                        .get(w[1])
                        .is_some_and(|d| d.iter().any(|d| d.file == path));
                    if matches!(w[0], "class" | "struct" | "record" | "interface") && !known {
                        t.add(
                            w[1],
                            TypeDecl {
                                file: path.clone(),
                                line: i as u32 + 1,
                                interface: w[0] == "interface",
                            },
                        );
                    }
                }
            }
        }
        Box::leak(Box::new(t))
    }

    fn ci(s: &Sources, caller: &'static str, callee: &'static str) -> ClassInfo<'static> {
        ClassInfo {
            caller: Some(caller),
            callee: Some(callee),
            types: types_of(s),
        }
    }

    const CS: &str = "using System;\nclass A\n{\n    [Fact]\n    private void Tested() { }\n    private static string EnsureDot(string x) => x;\n    public override string ToString() => \"a\";\n    private int Helper() { return 1; }\n}\n";

    #[test]
    fn declaration_reads_visibility_override_and_attribute() {
        let s = Sources::from_map(&[("A.cs", CS)]);
        let d = |line| declaration_of(&s, "A.cs", line).unwrap();
        assert!(d(5).private && d(5).has_attribute, "{:?}", d(5));
        assert!(d(6).private && !d(6).has_attribute);
        assert!(d(7).public && d(7).is_override);
        assert!(d(8).private);
        assert_eq!(declaration_of(&s, "Missing.cs", 1), None);
    }

    #[test]
    fn evidence_is_strong_only_for_a_private_unmentioned_symbol() {
        let s = Sources::from_map(&[("A.cs", CS)]);
        let d = |line| declaration_of(&s, "A.cs", line);
        assert_eq!(dead_evidence(Some(0), d(8)), DeadEvidence::Strong);
        // Attribute above: a test framework may call it.
        assert_eq!(dead_evidence(Some(0), d(5)), DeadEvidence::Medium);
        // Override: the base class calls it.
        assert_eq!(dead_evidence(Some(0), d(7)), DeadEvidence::Medium);
        // Name cited elsewhere (a delegate, a call the graph missed).
        assert_eq!(dead_evidence(Some(2), d(6)), DeadEvidence::Weak);
        assert_eq!(dead_evidence(None, d(8)), DeadEvidence::Unchecked);
    }

    fn lines_of(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn declarations_are_told_from_calls() {
        let lines = lines_of(
            "public bool Execute(string[] a) { return true; }\n    if (!preProcessor.Execute(args)) { return 1; }\n    var ok = new Execute(1);\n    return Execute(a);\nprivate int Execute(int x) => x;\n    await Execute(a);\n",
        );
        assert_eq!(declaration_count(&lines, "Execute"), 2);
        assert_eq!(declaration_count(&lines, "Missing"), 0);
    }

    #[test]
    fn overloads_are_counted_whatever_the_layout() {
        // Overloads share one graph node: only their count in the file tells
        // that a direct call may land on another one.
        let count = |src: &str| declaration_count(&lines_of(src), "Next");
        assert_eq!(
            count("public int\n    Next(int n)\n{ return n; }\npublic int Next(string s) { return 1; }"),
            2,
            "signature sur deux lignes"
        );
        assert_eq!(count("Task<int>\n  Next(int x)\n{ return x; }"), 1);
        assert_eq!(
            count("(int, int) Next(int x) { return (x, x); }"),
            1,
            "tuple"
        );
        assert_eq!(count("int? Next(int x) => x;"), 1, "nullable");
        assert_eq!(count("T Next<T>(T x) where T : class { return x; }"), 1);
        assert_eq!(count("static extern int? Next(int x);"), 1, "extern");
        // Calls, whatever comes before them, are not declarations.
        assert_eq!(count("if (x) Next(1);"), 0);
        assert_eq!(count("return n * Next(n - 1);"), 0);
        assert_eq!(count("var r = cond ? Next(1) : 0;"), 0);
        assert_eq!(count("var r = new Next(1);"), 0);
        assert_eq!(count("x => Next(x)"), 0);
    }

    fn node(name: &str, path: &str, start: u32, end: u32) -> GraphNode {
        use code_explorer_core::graph::types::{NodeLabel, NodeProperties};
        GraphNode {
            id: format!("Method:{path}:{name}"),
            label: NodeLabel::Method,
            properties: NodeProperties {
                name: name.into(),
                file_path: path.into(),
                start_line: Some(start),
                end_line: Some(end),
                ..Default::default()
            },
        }
    }

    #[test]
    fn an_edge_is_proven_by_the_callers_body_and_a_unique_name() {
        let src = "class B {\n  void A() {\n    Target();\n  }\n  void Target() { }\n}\n";
        let s = Sources::from_map(&[("B.cs", src)]);
        let caller = node("A", "B.cs", 2, 4);
        let callee = node("Target", "B.cs", 5, 5);
        let proof = verify_edge(&s, &caller, &callee, 1, ci(&s, "B", "B"));
        assert!(proof.ok(), "{:?}", proof.problem());
        // Another method of the code base bears the name: ambiguous.
        let ambiguous = verify_edge(&s, &caller, &callee, 3, ci(&s, "B", "B"));
        assert!(!ambiguous.ok());
        assert!(ambiguous
            .problem()
            .unwrap()
            .contains("2 autre(s) méthode(s)"));
        // The call is not in the body.
        let elsewhere = verify_edge(&s, &node("A", "B.cs", 2, 2), &callee, 1, ci(&s, "B", "B"));
        assert!(elsewhere
            .problem()
            .unwrap()
            .contains("non retrouvé dans le corps"));
    }

    #[test]
    fn same_name_declared_twice_in_the_target_file_is_ambiguous() {
        let src = "class P { bool Execute(int a) { return true; } }\nclass Q { bool Execute(int a) { return false; } }\nclass R { void Run() { Execute(1); } }\n";
        let s = Sources::from_map(&[("X.cs", src)]);
        let proof = verify_edge(
            &s,
            &node("Run", "X.cs", 3, 3),
            &node("Execute", "X.cs", 2, 2),
            1,
            ci(&s, "R", "P"),
        );
        assert!(proof.call_found);
        assert_eq!(proof.declarations_in_file, 2);
        assert!(!proof.ok());
    }

    #[test]
    fn comments_and_strings_are_blanked_but_lines_and_columns_stay() {
        let src = "int a = 1; // Pong(n - 1) was removed\nvar s = \"Pong(1)\";\n/* Pong(2)\n   Pong(3) */ int b = Real(4);\nchar c = '(';\n";
        let out = strip_comments_and_strings(src, "cs");
        assert_eq!(out.lines().count(), src.lines().count());
        for (a, b) in src.lines().zip(out.lines()) {
            assert_eq!(a.chars().count(), b.chars().count(), "{a:?} / {b:?}");
        }
        assert!(!out.contains("Pong"), "{out}");
        assert!(out.contains("Real(4)"), "{out}");
        // C# verbatim strings span lines and escape quotes by doubling.
        let verbatim =
            strip_comments_and_strings("var q = @\"a \"\"Pong(\"\"\n Pong(\";\nGo();\n", "cs");
        assert!(!verbatim.contains("Pong"), "{verbatim}");
        assert!(verbatim.contains("Go()"), "{verbatim}");
        // Python: hash comments and triple-quoted docstrings.
        let py = strip_comments_and_strings(
            "def f():\n    \"\"\"calls g()\n    g()\"\"\"\n    # g()\n    h()\n",
            "py",
        );
        assert!(!py.contains("g()"), "{py}");
        assert!(py.contains("h()"), "{py}");
        // C#: an interpolated string whose hole holds strings does not
        // swallow the code after it; a raw string spans lines.
        let cs = strip_comments_and_strings(
            "var s = $\"{(a ? \"XX1\" : \"YY2\")}\"; Func<int, int> Next = Make(\"ZZ3\");\nvar r = \"\"\"\n  Next(1) \" \n  \"\"\";\nGo($@\"{{{w}}}\n\"\"QQ4\"\"\");\n",
            "cs",
        );
        assert!(cs.contains("Func<int, int> Next = Make("), "{cs}");
        assert!(!cs.contains("Next(1)"), "{cs}");
        assert!(
            !["XX1", "YY2", "ZZ3", "QQ4", "w"]
                .iter()
                .any(|t| cs.contains(t)),
            "{cs}"
        );
        assert!(cs.contains("Go("), "{cs}");
        // A Rust lifetime is not a literal.
        let rs = strip_comments_and_strings("fn f<'a>(x: &'a str) { call(x); }\n", "rs");
        assert!(rs.contains("call(x)"), "{rs}");
    }

    #[test]
    fn a_call_that_is_only_a_comment_or_a_string_is_not_a_call() {
        let src = "class B {\n  void A() {\n    // Target() was removed\n    var s = \"Target(\";\n    return;\n  }\n  void Target() { }\n}\n";
        let s = Sources::from_map(&[("B.cs", src)]);
        let proof = verify_edge(
            &s,
            &node("A", "B.cs", 2, 6),
            &node("Target", "B.cs", 7, 7),
            1,
            ci(&s, "B", "B"),
        );
        assert!(!proof.call_found, "un commentaire n'est pas un appel");
        assert!(proof.problem().unwrap().contains("hors commentaire"));
        // The same body with a real call is proven.
        let real = "class B {\n  void A() {\n    Target();\n  }\n  void Target() { }\n}\n";
        let s = Sources::from_map(&[("B.cs", real)]);
        assert!(verify_edge(
            &s,
            &node("A", "B.cs", 2, 4),
            &node("Target", "B.cs", 5, 5),
            1,
            ci(&s, "B", "B")
        )
        .ok());
    }

    #[test]
    fn a_file_edited_since_the_index_proves_nothing() {
        let before = "class B {\n  void A() {\n    Target();\n  }\n  void Target() { }\n}\n";
        let after =
            "class B {\n  void A() {\n    return; // Target();\n  }\n  void Target() { }\n}\n";
        let digests: HashMap<String, String> =
            [("B.cs".to_string(), index_digest(before.as_bytes()))].into();
        let fresh = Sources::from_map(&[("B.cs", before)]).with_index_digests(digests.clone());
        let stale = Sources::from_map(&[("B.cs", after)]).with_index_digests(digests);
        assert_eq!(fresh.freshness("B.cs"), Freshness::Current);
        assert_eq!(stale.freshness("B.cs"), Freshness::Modified);
        assert_eq!(stale.freshness("Other.cs"), Freshness::Unknown);
        let (caller, callee) = (node("A", "B.cs", 2, 4), node("Target", "B.cs", 5, 5));
        assert!(verify_edge(&fresh, &caller, &callee, 1, ci(&fresh, "B", "B")).ok());
        let proof = verify_edge(&stale, &caller, &callee, 1, ci(&stale, "B", "B"));
        assert!(!proof.ok());
        assert!(proof
            .problem()
            .unwrap()
            .contains("modifié depuis l'indexation"));
        let report = stale.index_report();
        assert!(report.digests_available);
        assert_eq!(
            (report.compared, report.modified),
            (1, vec!["B.cs".to_string()])
        );
    }

    /// The edge `Ping -> Next` of class `Calculator` (file `Calculator.cs`):
    /// each method runs from its `public` signature to the `}` at the
    /// signature's indentation. `files` are the other files of the code base.
    fn ping_next(src: &str, files: &[(&str, &str)]) -> EdgeProof {
        let lines: Vec<&str> = src.lines().collect();
        let indent = |l: &str| l.len() - l.trim_start().len();
        let method = |needle: &str| -> (u32, u32) {
            let start = lines
                .iter()
                .rposition(|l| l.contains(needle) && l.contains("public"))
                .unwrap_or_else(|| panic!("{needle} absent de\n{src}"));
            let end = (start + 1..lines.len())
                .find(|&i| lines[i].trim() == "}" && indent(lines[i]) == indent(lines[start]))
                .unwrap_or_else(|| panic!("fin de {needle} absente\n{src}"));
            (start as u32 + 1, end as u32 + 1)
        };
        let (ping, next) = (method("Ping("), method(" Next("));
        let mut all: Vec<(&str, &str)> = vec![("Calculator.cs", src)];
        all.extend_from_slice(files);
        let s = Sources::from_map(&all);
        verify_edge(
            &s,
            &node("Ping", "Calculator.cs", ping.0, ping.1),
            &node("Next", "Calculator.cs", next.0, next.1),
            1,
            ci(&s, "Calculator", "Calculator"),
        )
    }

    /// `class Calculator` whose `Ping` body is `body`, plus a field `other`
    /// typed with the class itself.
    fn calc(decl: &str, body: &str) -> String {
        format!("{decl}\n{{\n    public int Ping(int n)\n    {{\n        {body}\n    }}\n    Calculator other;\n    public int Next(int n)\n    {{\n        return Ping(n);\n    }}\n}}\n")
    }

    const EXTERNAL: &str = "class Calculator\n{\n    public int Ping(int n)\n    {\n        return service.Next(n);\n    }\n    private System.Random service = new System.Random();\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";

    #[test]
    fn a_call_through_an_external_receiver_does_not_prove_the_internal_target() {
        // The reviewer's case: `service` is a System.Random, `Next` is Random's.
        let proof = ping_next(EXTERNAL, &[]);
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        assert!(!proof.ok());
        let why = proof.problem().unwrap();
        assert!(why.contains("type n'est pas prouvé (service)"), "{why}");
        assert!(why.contains("externe ou non résolu"), "{why}");
    }

    #[test]
    fn only_a_direct_call_in_the_same_class_proves_its_target() {
        let call = |body: &str| ping_next(&calc("class Calculator", body), &[]);
        assert!(call("return Next(n);").ok(), "appel direct, même classe");
        assert!(call("return Next (n);").ok(), "espace avant la parenthèse");
        assert!(call("if (n > 0) Next(n - 1);\n        return n * Next(n);").ok());
        assert!(call("return n > 0 ? Next(n - 1) : 0;").ok());
        // Reprise 7 narrows the proof: every receiver depends on a type this
        // reading does not resolve, so none proves the target any more, not
        // even a variable or a field typed with the class itself.
        for (body, shown) in [
            ("return this.Next(n);", "this"),
            ("return other.Next(n);", "(other)"),
            ("return Calculator.Next(n);", "(Calculator)"),
            ("return base.Next(n);", "base"),
            ("return Make().Next(n);", "expression"),
            ("return a.b.Next(n);", "expression"),
            ("return stranger.Next(n);", "(stranger)"),
            ("return other?.Next(n) ?? 0;", "(other)"),
        ] {
            let proof = call(body);
            assert!(
                proof.call_found && !proof.target_proven,
                "{body}\n{proof:?}"
            );
            let why = proof.problem().unwrap();
            assert!(why.contains(shown), "{body}\n{why}");
        }
        // A receiver call beside a direct one does not spoil the direct one.
        assert!(call("return other.Next(n) + Next(n);").ok());
    }

    #[test]
    fn an_interface_typed_receiver_or_another_class_is_not_the_callee() {
        let src = "class Calculator\n{\n    IService service;\n    public int Ping(int n)\n    {\n        return service.Next(n);\n    }\n}\nclass Impl\n{\n    public int Next(int n) { return 0; }\n}\n";
        let s = Sources::from_map(&[("C.cs", src)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "C.cs", 4, 7),
            &node("Next", "C.cs", 11, 11),
            1,
            ci(&s, "Calculator", "Impl"),
        );
        assert!(!proof.target_proven, "{proof:?}");
        // A bare call from another class (inheritance, static import) is not proven either.
        let bare = "class A { void Ping() { Next(); } }\nclass B { void Next() { } }\n";
        let s = Sources::from_map(&[("D.cs", bare)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "D.cs", 1, 1),
            &node("Next", "D.cs", 2, 2),
            1,
            ci(&s, "A", "B"),
        );
        assert!(!proof.target_proven);
        assert!(proof.problem().unwrap().contains("pas dans la même classe"));
    }

    #[test]
    fn a_namespace_qualified_type_is_not_a_local_class_of_the_same_name() {
        // The reviewer's case: a local `Random` and a `System.Random` field.
        let src = "class Random\n{\n    private System.Random service = new System.Random();\n    public int Ping(int n)\n    {\n        return service.Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let edge = |src: &str| {
            let s = Sources::from_map(&[("Random.cs", src)]);
            verify_edge(
                &s,
                &node("Ping", "Random.cs", 4, 7),
                &node("Next", "Random.cs", 8, 11),
                1,
                ci(&s, "Random", "Random"),
            )
        };
        let proof = edge(src);
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        // Reprise 7: the same field typed with the local class proves nothing
        // either (a receiver is never resolved).
        let local = src.replace(
            "System.Random service = new System.Random()",
            "Random service = new Random()",
        );
        let proof = edge(&local);
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("(service)"));
    }

    #[test]
    fn a_variable_named_like_the_class_does_not_make_a_static_call() {
        let body = |decl: &str| {
            format!("class Calculator\n{{\n    public int Ping(int n)\n    {{\n        {decl}\n        return Calculator.Next(n);\n    }}\n    public int Next(int n)\n    {{\n        return Ping(n);\n    }}\n}}\n")
        };
        // The reviewer's case: the local `Calculator` is a `System.Random`;
        // an untyped local; and, since reprise 7, a call through the class
        // name with no such variable, or `Color Color`: a member inherited
        // from anywhere may bear that name, so none of them proves the target.
        for decl in [
            "System.Random Calculator = new System.Random();",
            "var Calculator = Make();",
            "",
            "Calculator Calculator = new Calculator();",
        ] {
            let proof = ping_next(&body(decl), &[]);
            assert!(
                proof.call_found && !proof.target_proven,
                "{decl}\n{proof:?}"
            );
        }
    }

    const CALLS_THROUGH_THE_CLASS_NAME: &str = "class Calculator : Base\n{\n    public int Ping(int n)\n    {\n        return Calculator.Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";

    #[test]
    fn a_member_declared_in_another_file_with_an_external_type_proves_nothing() {
        // `Base.Calculator` is a `System.Random` (reprises 4 and 6), however
        // it is laid out; `Calculator : Base` calls `Calculator.Next(n)`.
        for base in [
            "class Base\n{\n    protected System.Random Calculator = new System.Random(42);\n}\n",
            "class Base\n{\n    protected System.Random Calculator\n    { get; } = new System.Random(42);\n}\n",
            "class Base\n{\n    protected System.Random Calculator { get; } = new System.Random(42);\n}\n",
            "class Base\n{\n    protected System.Random Other = null, Calculator = new System.Random(42);\n}\n",
            "class Base\n{\n    protected System.Random\n        Calculator\n        => new System.Random(42);\n}\n",
            // Reprise 7: a member typed with the class itself, or no member at
            // all, proves nothing either.
            "class Base\n{\n    protected Calculator Calculator = null;\n}\n",
            "class Base\n{\n}\n",
        ] {
            let proof = ping_next(CALLS_THROUGH_THE_CLASS_NAME, &[("Base.cs", base)]);
            assert!(proof.call_found && !proof.target_proven, "{base}\n{proof:?}");
            let why = proof.problem().unwrap();
            assert!(why.contains("externe ou non résolu"), "{why}");
        }
    }

    #[test]
    fn a_local_delegate_hides_the_method_it_shares_a_name_with() {
        // The reviewer's case: `Next` is a local `Func<int,int>` in `Ping`.
        let hidden = "class Calculator\n{\n    public int Ping(int n)\n    {\n        System.Func<int, int> Next = x => x + 1;\n        return Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let proof = ping_next(hidden, &[]);
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("variable locale"));
        // A parameter, a lambda parameter, an untyped local, a local
        // function, a pattern or a deconstruction of that name hide it too,
        // on one line or several.
        for (signature, body) in [
            ("int n, System.Func<int, int> Next", "return Next(n);"),
            ("int n", "return Run(Next => Next(n));"),
            ("int n", "var Next = Make();\n        return Next(n);"),
            (
                "int n",
                "return Next(n);\n        static int\n            Next(int x) => x + 1;",
            ),
            (
                "int n",
                "System.Func<int, int>\n            Next = x => x;\n        return Next(n);",
            ),
            (
                "int n",
                "if (o is System.Func<int, int> Next) { return Next(n); }\n        return 0;",
            ),
            (
                "int n",
                "var (Next, _) = (Make(), 0);\n        return Next(n);",
            ),
            ("int n", "Use(out var Next);\n        return Next(n);"),
        ] {
            let src = format!("class Calculator\n{{\n    public int Ping({signature})\n    {{\n        {body}\n    }}\n    public int Next(int n)\n    {{\n        return Ping(n);\n    }}\n}}\n");
            let proof = ping_next(&src, &[]);
            assert!(!proof.target_proven, "{body}\n{proof:?}");
            assert!(
                proof.problem().unwrap().contains("variable locale"),
                "{body}"
            );
        }
    }

    #[test]
    fn a_class_whose_hierarchy_leaves_the_code_base_proves_no_direct_call() {
        // Reprise 7: `Next(n)` with an int lands on `System.Random.Next(int)`
        // when the class only declares `Next(string)` (compiled and run).
        let src = |decl: &str| {
            format!("{decl}\n{{\n    public int Ping(int n)\n    {{\n        return Next(n);\n    }}\n    public int Next(string s)\n    {{\n        return Ping(s.Length);\n    }}\n}}\n")
        };
        let refused = |decl: &str, files: &[(&str, &str)], why: &str| {
            let proof = ping_next(&src(decl), files);
            assert!(
                proof.call_found && !proof.target_proven,
                "{decl}\n{proof:?}"
            );
            let text = proof.problem().unwrap();
            assert!(text.contains(why), "{decl}\n{text}");
        };
        refused(
            "public class Calculator : System.Random",
            &[],
            "hérite de System.Random, type hors du dépôt ou non résolu",
        );
        refused("public class Calculator : Random", &[], "hérite de Random");
        refused(
            "public class Calculator : System.IDisposable",
            &[],
            "hérite de System.IDisposable",
        );
        // Two levels up: a base of the code base that inherits an external type.
        refused(
            "public class Calculator : Base",
            &[("Base.cs", "public class Base : System.Random\n{\n}\n")],
            "Base hérite de System.Random",
        );
        // The base's file compiles one of two declarations.
        refused(
            "public class Calculator : Base",
            &[(
                "Base.cs",
                "#if NEVER\npublic class Base\n#else\npublic class Base : System.Random\n#endif\n{\n}\n",
            )],
            "compilation conditionnelle (#if) dans le fichier de Base",
        );
        // Reprise 7, H13: `using System;` makes `Random` System.Random in
        // namespace `Other`, although the code base has an `App.Random`.
        let other_ns = "using System;\nnamespace Other\n{\n    public class Calculator : Random\n    {\n        public int Ping(int n)\n        {\n            return Next(n);\n        }\n        public int Next(string s)\n        {\n            return Ping(s.Length);\n        }\n    }\n}\n";
        let app_random = (
            "Random.cs",
            "namespace App\n{\n    public class Random\n    {\n    }\n}\n",
        );
        let proof = ping_next(other_ns, &[app_random]);
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("même espace de noms"));
        // The same base declared in the caller's namespace is the one named.
        let same_ns = other_ns.replace("namespace Other", "namespace App");
        assert!(ping_next(&same_ns, &[app_random]).target_proven);
        // Another part of a partial class may add a base or a member.
        refused("public partial class Calculator", &[], "partielle");
        // A primary-constructor parameter of that name.
        refused(
            "public class Calculator(System.Func<int, int> Next)",
            &[],
            "figure dans la déclaration",
        );
        // Two types answer to the class name.
        refused(
            "public class Calculator",
            &[("Other.cs", "namespace Other { class Calculator { } }\n")],
            "plusieurs types",
        );
        // Bases of the code base: an interface, a class with no base.
        for (decl, files) in [
            (
                "public class Calculator : IWalker",
                vec![(
                    "IWalker.cs",
                    "public interface IWalker\n{\n    int Run(int n);\n}\n",
                )],
            ),
            (
                "public class Calculator : IWalker",
                vec![(
                    "IWalker.cs",
                    "public interface IWalker : System.IDisposable\n{\n}\n",
                )],
            ),
            (
                "public class Calculator : Base<int>",
                vec![("Base.cs", "public abstract class Base<T>\n{\n}\n")],
            ),
            ("public sealed class Calculator", vec![]),
        ] {
            let proof = ping_next(&src(decl), &files);
            assert!(proof.target_proven, "{decl}\n{proof:?}");
        }
    }

    #[test]
    fn code_the_compiler_may_drop_proves_nothing() {
        let inactive = "class Calculator\n{\n    public int Ping(int n)\n    {\n#if NEVER\n        return Next(n);\n#else\n        return n;\n#endif\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let proof = ping_next(inactive, &[]);
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("#if"));
        let conditional = "class Calculator\n{\n    public int Ping(int n)\n    {\n        Next(n);\n        return n;\n    }\n    [System.Diagnostics.Conditional(\"NEVER\")]\n    public void Next(int n)\n    {\n        Ping(n);\n    }\n}\n";
        let s = Sources::from_map(&[("Calculator.cs", conditional)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "Calculator.cs", 3, 7),
            &node("Next", "Calculator.cs", 8, 12),
            1,
            ci(&s, "Calculator", "Calculator"),
        );
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("Conditional"));
        // An identifier written with a Unicode escape (`N\u0065xt` is `Next`)
        // can hide the method from a reading by text.
        let escaped = "class Calculator\n{\n    public int Ping(int n)\n    {\n        System.Func<int, int> N\\u0065xt = x => x;\n        return Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let proof = ping_next(escaped, &[]);
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("Unicode"));
        // A member every type inherits from `object`.
        let object = "class Calculator\n{\n    public int Ping(int n)\n    {\n        return ToString(\"x\").Length;\n    }\n    public string ToString(string f)\n    {\n        return f + Ping(1);\n    }\n}\n";
        let s = Sources::from_map(&[("Calculator.cs", object)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "Calculator.cs", 3, 6),
            &node("ToString", "Calculator.cs", 7, 10),
            1,
            ci(&s, "Calculator", "Calculator"),
        );
        assert!(!proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("object"));
    }

    #[test]
    fn overloads_in_the_target_file_keep_the_edge_unproven() {
        // Reprise 7: `Ping` calls `Next(int)`, which does not call back; the
        // graph's single `Next` node is the `Next(string)` overload.
        let src = "public class Calculator\n{\n    public int Ping(int n)\n    {\n        return Next(n);\n    }\n    public int\n        Next(int n)\n    {\n        return n;\n    }\n    public int Next(string s)\n    {\n        return Ping(s.Length);\n    }\n}\n";
        let proof = ping_next(src, &[]);
        assert_eq!(proof.declarations_in_file, 2, "{proof:?}");
        assert!(!proof.ok());
        assert!(proof.problem().unwrap().contains("surcharges comprises"));
    }

    #[test]
    fn only_csharp_calls_are_verified() {
        for (path, src, caller, callee) in [
            (
                "a.py",
                "class A:\n    def ping(self, n):\n        return nxt(n)\n    def nxt(self, n):\n        return 0\n",
                (2, 3),
                (4, 5),
            ),
            (
                "A.java",
                "class A {\n  int ping(int n) {\n    return nxt(n);\n  }\n  int nxt(int n) { return 0; }\n}\n",
                (2, 4),
                (5, 5),
            ),
        ] {
            let s = Sources::from_map(&[(path, src)]);
            let proof = verify_edge(
                &s,
                &node("ping", path, caller.0, caller.1),
                &node("nxt", path, callee.0, callee.1),
                1,
                ci(&s, "A", "A"),
            );
            assert!(proof.call_found && !proof.target_proven, "{path}\n{proof:?}");
            assert!(proof.problem().unwrap().contains("limitée au C#"), "{path}");
        }
    }
}
