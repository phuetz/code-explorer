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
//! * a **cycle** is *verified* only if, for every edge, the caller's body
//!   really contains a call to that name and no other method of the code base
//!   (or of the same file) bears the same name.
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

const NOT_A_TYPE: &[&str] = &[
    "return", "new", "await", "else", "throw", "yield", "in", "is", "as", "not", "and", "or",
    "case", "when", "if", "while", "for", "foreach", "using", "lock", "typeof", "nameof", "sizeof",
    "default", "out", "ref", "do", "switch", "catch", "base", "this",
];

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Positions (byte offsets) where `name` appears as a whole word followed by
/// `(` (or `<` for generic calls), ignoring spaces.
fn call_sites(line: &str, name: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = line[from..].find(name) {
        let at = from + pos;
        let before_ok = line[..at]
            .chars()
            .next_back()
            .map_or(true, |c| !is_ident_char(c));
        let rest = &line[at + name.len()..];
        let after = rest.trim_start().chars().next();
        if before_ok && matches!(after, Some('(') | Some('<')) && !rest.starts_with(is_ident_char) {
            out.push(at);
        }
        from = at + name.len();
    }
    out
}

/// How many lines of `lines` *declare* something called `name`
/// (`<type> name(`), as opposed to calling it.
pub fn declaration_count(lines: &[String], name: &str) -> usize {
    lines
        .iter()
        .filter(|line| {
            call_sites(line, name).into_iter().any(|at| {
                let before = line[..at].trim_end();
                let word: String = before
                    .chars()
                    .rev()
                    .take_while(|c| {
                        is_ident_char(*c) || matches!(c, '<' | '>' | '[' | ']' | ',' | '.' | '?')
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                // A declaration has a type (or `function`/`def`) right before
                // the name, separated by a space; `.name(` and `new name(` do
                // not.
                before.len() < line[..at].len()
                    && !word.is_empty()
                    && !NOT_A_TYPE.contains(&word.as_str())
                    && !word.ends_with('.')
            })
        })
        .count()
}

/// The check of one call-graph edge `caller -> callee`.
#[derive(Debug, Clone)]
pub struct EdgeProof {
    pub caller: String,
    pub callee: String,
    /// The caller's body contains a call to the callee's name.
    pub call_found: bool,
    /// …and at least one of those calls provably lands on the callee: not
    /// through a receiver whose type is another class (`System.Random.Next`),
    /// an interface, or an expression.
    pub target_proven: bool,
    /// The receivers of the calls that could not be tied to the callee.
    pub unproven_receivers: Vec<String>,
    /// Other code-base methods bearing the callee's name.
    pub homonyms: usize,
    /// Declarations of that name in the callee's own file.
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
            && self.declarations_in_file <= 1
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
        if self.call_found && !self.target_proven {
            why.push(format!(
                "appel(s) via un récepteur dont le type n'est pas prouvé ({}) : la cible peut être une autre classe",
                self.unproven_receivers.join(", ")
            ));
        }
        if !self.call_found {
            why.push(
                "appel (hors commentaire et chaîne) non retrouvé dans le corps de l'appelant"
                    .to_string(),
            );
        }
        if self.homonyms > 0 {
            why.push(format!(
                "{} autre(s) méthode(s) du même nom dans le code",
                self.homonyms
            ));
        }
        if self.declarations_in_file > 1 {
            why.push(format!(
                "{} déclarations du même nom dans le fichier de la cible",
                self.declarations_in_file
            ));
        }
        Some(format!(
            "{} → {} : {}",
            self.caller,
            self.callee,
            why.join(" ; ")
        ))
    }
}

/// How a call site names its receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Qualifier {
    /// `Name(…)`: a call in the caller's own scope.
    Bare,
    This,
    Base,
    /// `new Name(…)`.
    New,
    /// `receiver.Name(…)` / `Type::Name(…)` with a plain identifier.
    Named(String),
    /// A chain or an expression: `a.b.Name(…)`, `f().Name(…)`.
    Expr,
}

fn qualifier_of(line: &str, at: usize) -> Qualifier {
    let before = line[..at].trim_end();
    let qualified = before
        .strip_suffix("?.")
        .or_else(|| before.strip_suffix('.'))
        .or_else(|| before.strip_suffix("::"));
    if let Some(rest) = qualified {
        let rest = rest.trim_end();
        let token: String = rest
            .chars()
            .rev()
            .take_while(|c| is_ident_char(*c))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if token.is_empty() || rest[..rest.len() - token.len()].ends_with(['.', ':']) {
            return Qualifier::Expr;
        }
        return match token.as_str() {
            "this" | "self" => Qualifier::This,
            "base" | "super" => Qualifier::Base,
            _ => Qualifier::Named(token),
        };
    }
    let word: String = before
        .chars()
        .rev()
        .take_while(|c| is_ident_char(*c))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if word == "new" {
        return Qualifier::New;
    }
    Qualifier::Bare
}

/// The type a variable is declared with in these lines (field, parameter,
/// local), exactly as written (`System.Random`, `Calculator`). `None` when it
/// is not declared, or declared with several different types.
fn declared_type(lines: &[String], variable: &str) -> Option<String> {
    let var = regex::escape(variable);
    let typed = regex::Regex::new(&format!(
        r"([A-Za-z_][\w.]*)(?:<[^;(){{}}]*>)?\??(?:\[\])*\s+{var}\s*(?:=|;|,|\)|\{{|=>)"
    ))
    .ok()?;
    let created = regex::Regex::new(&format!(r"\b{var}\s*=\s*new\s+([A-Za-z_][\w.]*)")).ok()?;
    let mut found: Vec<String> = Vec::new();
    for line in lines {
        for c in typed.captures_iter(line) {
            let ty = &c[1];
            if NOT_A_TYPE.contains(&ty) || ty == "var" || ty == "let" || ty == "const" {
                continue;
            }
            found.push(ty.to_string());
        }
        for c in created.captures_iter(line) {
            found.push(c[1].to_string());
        }
    }
    found.sort();
    found.dedup();
    (found.len() == 1).then(|| found.remove(0))
}

/// Does these lines declare a local variable, a parameter or a lambda
/// parameter called `name`? Such a name hides a method of the same name: a
/// bare `Next(n)` then calls the delegate, not the method.
fn declares_local(lines: &[String], name: &str) -> bool {
    let var = regex::escape(name);
    let decl = regex::Regex::new(&format!(
        r"([A-Za-z_][\w.]*)(?:<[^;(){{}}]*>)?\??(?:\[\])*\s+{var}\s*(?:=|;|,|\))"
    ));
    let lambda = regex::Regex::new(&format!(r"(?:\(|,|\s){var}\s*=>"));
    let (Ok(decl), Ok(lambda)) = (decl, lambda) else {
        return false;
    };
    lines.iter().any(|line| {
        decl.captures_iter(line)
            .any(|c| !NOT_A_TYPE.contains(&&c[1]) || &c[1] == "var")
            || lambda.is_match(line)
    })
}

/// The first `namespace X` of a file (block or file-scoped); empty for the
/// global namespace.
fn namespace_of(lines: &[String]) -> String {
    let re = regex::Regex::new(r"^\s*namespace\s+([A-Za-z_][\w.]*)").expect("static regex");
    lines
        .iter()
        .find_map(|l| re.captures(l).map(|c| c[1].to_string()))
        .unwrap_or_default()
}

fn imports(lines: &[String], namespace: &str) -> bool {
    !namespace.is_empty()
        && lines.iter().any(|l| {
            let t = l.trim();
            t.strip_prefix("using")
                .map(|r| r.trim().trim_end_matches(';').trim() == namespace)
                .unwrap_or(false)
        })
}

/// Enclosing classes of an edge's two ends, and how many classes bear the
/// callee's class name in the whole graph.
#[derive(Debug, Clone, Copy)]
pub struct ClassInfo<'a> {
    pub caller: Option<&'a str>,
    pub callee: Option<&'a str>,
    pub callee_class_count: usize,
}

/// Where the two ends of an edge live, read from their files.
struct Scopes<'a> {
    sources: &'a Sources,
    /// Path of the caller's file.
    caller_path: &'a str,
    /// Stripped lines of the caller's file.
    caller_file: &'a [String],
    /// Stripped lines of the caller's own body (signature included).
    caller_body: &'a [String],
    caller_ns: String,
    callee_ns: String,
    callee_imported_by_caller: bool,
}

impl Scopes<'_> {
    /// Does a type written `ty` in the caller's file provably denote the
    /// callee's class? A qualified name (`System.Random`) does only if it is
    /// the callee's own qualified name; a bare one only if the two files share
    /// a namespace (the nearer scope wins over imports), or the caller imports
    /// the callee's namespace and nothing else bears that class name. The
    /// last segment alone proves nothing: `System.Random` is not a local
    /// `Random`.
    fn names_callee_class(&self, ty: &str, info: &ClassInfo<'_>) -> bool {
        let Some(class) = info.callee else {
            return false;
        };
        if ty.contains('.') {
            return !self.callee_ns.is_empty() && ty == format!("{}.{}", self.callee_ns, class);
        }
        ty == class
            && (self.caller_ns == self.callee_ns
                || (self.callee_imported_by_caller && info.callee_class_count == 1))
    }
}

impl Scopes<'_> {
    /// Is `name` declared in **another** file of the code base (a field or a
    /// property of a base class, of a partial class…) as something else than
    /// the callee's class, or in a way that cannot be read? Then `name.Next()`
    /// is a call through that member, not through the class of the same name:
    /// an external type (`System.Random`) or an unresolved one never proves
    /// the callee.
    fn declared_elsewhere_as_another_type(&self, name: &str, info: &ClassInfo<'_>) -> bool {
        let here = path_key(self.caller_path);
        self.sources.known_files().iter().any(|path| {
            if path_key(path) == here {
                return false;
            }
            let Some(lines) = self.sources.code_lines(path) else {
                return false;
            };
            if !lines.iter().any(|l| l.contains(name)) {
                return false;
            }
            match declared_type(&lines, name) {
                Some(ty) => !self.names_callee_class(&ty, info),
                None => declares_local(&lines, name),
            }
        })
    }
}

/// Does this call provably land on the callee?
fn call_lands_on(
    q: &Qualifier,
    callee_name: &str,
    scopes: &Scopes<'_>,
    info: &ClassInfo<'_>,
    callee_is_ctor: bool,
) -> bool {
    let same_class = info.callee == info.caller && scopes.caller_ns == scopes.callee_ns;
    match q {
        // `Next(n)` where a local variable, parameter or delegate named
        // `Next` is in scope calls that, not the method.
        Qualifier::Bare => same_class && !declares_local(scopes.caller_body, callee_name),
        Qualifier::This => same_class,
        Qualifier::Base | Qualifier::Expr => false,
        Qualifier::New => callee_is_ctor && info.callee.is_some_and(|c| c == callee_name),
        Qualifier::Named(n) => {
            // `Calculator.Next(…)`: the class itself; `calc.Next(…)`: a
            // variable declared with the callee's class.
            // A name declared in the caller's file is a variable, whatever
            // else it spells (`System.Random Calculator; Calculator.Next(n)`):
            // its declared type decides, and an undecidable one proves nothing.
            match declared_type(scopes.caller_file, n) {
                Some(ty) => scopes.names_callee_class(&ty, info),
                None => {
                    !declares_local(scopes.caller_file, n)
                        && scopes.names_callee_class(n, info)
                        && !scopes.declared_elsewhere_as_another_type(n, info)
                }
            }
        }
    }
}

/// Verify one edge against the sources. `same_name` is how many nodes of the
/// graph bear the callee's name (itself included); `info` carries the
/// enclosing classes of the two methods, when they have one.
pub fn verify_edge(
    sources: &Sources,
    caller: &GraphNode,
    callee: &GraphNode,
    same_name: usize,
    info: ClassInfo<'_>,
) -> EdgeProof {
    let callee_name = &callee.properties.name;
    let callee_is_ctor = callee.label == NodeLabel::Constructor;
    let mut call_found = false;
    let mut target_proven = false;
    let mut unproven: Vec<String> = Vec::new();
    let caller_file = sources
        .code_lines(&caller.properties.file_path)
        .unwrap_or_default();
    let callee_file = sources
        .code_lines(&callee.properties.file_path)
        .unwrap_or_default();
    let callee_ns = namespace_of(&callee_file);
    let caller_ns = namespace_of(&caller_file);
    let callee_imported = imports(&caller_file, &callee_ns);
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
        let body = &caller_file[from..to];
        let scopes = Scopes {
            sources,
            caller_path: &caller.properties.file_path,
            caller_file: &caller_file,
            caller_body: body,
            caller_ns: caller_ns.clone(),
            callee_ns: callee_ns.clone(),
            callee_imported_by_caller: callee_imported,
        };
        for line in body {
            for at in call_sites(line, callee_name) {
                call_found = true;
                let q = qualifier_of(line, at);
                if call_lands_on(&q, callee_name, &scopes, &info, callee_is_ctor) {
                    target_proven = true;
                } else {
                    let shown = match q {
                        Qualifier::Named(n) => {
                            if scopes.declared_elsewhere_as_another_type(&n, &info) {
                                format!(
                                    "{n}, déclaré dans un autre fichier avec un autre type (type externe ou non résolu)"
                                )
                            } else {
                                n
                            }
                        }
                        Qualifier::Base => "base".to_string(),
                        Qualifier::Expr => "expression".to_string(),
                        Qualifier::Bare => format!(
                            "appel non qualifié « {callee_name} » : autre classe, autre espace de noms ou variable locale du même nom"
                        ),
                        Qualifier::This => "this (autre classe ou autre espace de noms)".to_string(),
                        Qualifier::New => "new".to_string(),
                    };
                    if !unproven.contains(&shown) {
                        unproven.push(shown);
                    }
                }
            }
        }
    }
    let declarations_in_file = declaration_count(&callee_file, callee_name);
    EdgeProof {
        caller: caller.properties.name.clone(),
        callee: callee_name.clone(),
        call_found,
        target_proven,
        unproven_receivers: unproven,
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

    fn ci(caller: &'static str, callee: &'static str) -> ClassInfo<'static> {
        ClassInfo {
            caller: Some(caller),
            callee: Some(callee),
            callee_class_count: 1,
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

    #[test]
    fn declarations_are_told_from_calls() {
        let lines: Vec<String> = [
            "public bool Execute(string[] a) { return true; }",
            "    if (!preProcessor.Execute(args)) { return 1; }",
            "    var ok = new Execute(1);",
            "    return Execute(a);",
            "private int Execute(int x) => x;",
            "    await Execute(a);",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(declaration_count(&lines, "Execute"), 2);
        assert_eq!(declaration_count(&lines, "Missing"), 0);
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
        let proof = verify_edge(&s, &caller, &callee, 1, ci("B", "B"));
        assert!(proof.ok(), "{:?}", proof.problem());
        // Another method of the code base bears the name: ambiguous.
        let ambiguous = verify_edge(&s, &caller, &callee, 3, ci("B", "B"));
        assert!(!ambiguous.ok());
        assert!(ambiguous
            .problem()
            .unwrap()
            .contains("2 autre(s) méthode(s)"));
        // The call is not in the body.
        let elsewhere = verify_edge(&s, &node("A", "B.cs", 2, 2), &callee, 1, ci("B", "B"));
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
            ci("R", "P"),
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
            ci("B", "B"),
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
            ci("B", "B")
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
        assert!(verify_edge(&fresh, &caller, &callee, 1, ci("B", "B")).ok());
        let proof = verify_edge(&stale, &caller, &callee, 1, ci("B", "B"));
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

    /// One caller in `Calculator`, one callee in `callee_class`.
    fn proof_for(src: &str, callee_class: &str) -> EdgeProof {
        let s = Sources::from_map(&[("C.cs", src)]);
        verify_edge(
            &s,
            &node("Ping", "C.cs", 3, 6),
            &node("Next", "C.cs", 8, 11),
            1,
            ClassInfo {
                caller: Some("Calculator"),
                callee: Some(callee_class),
                callee_class_count: 1,
            },
        )
    }

    const EXTERNAL: &str = "class Calculator\n{\n    public int Ping(int n)\n    {\n        return service.Next(n);\n    }\n    private System.Random service = new System.Random();\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";

    #[test]
    fn a_call_through_an_external_receiver_does_not_prove_the_internal_target() {
        // The reviewer's case: `service` is a System.Random, `Next` is Random's.
        let proof = proof_for(EXTERNAL, "Calculator");
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        assert!(!proof.ok());
        let why = proof.problem().unwrap();
        assert!(why.contains("type n'est pas prouvé (service)"), "{why}");
    }

    #[test]
    fn calls_that_name_their_target_are_proven() {
        let call = |body: &str| {
            let src = format!("class Calculator\n{{\n    public int Ping(int n)\n    {{\n        {body}\n    }}\n    Calculator other;\n    public int Next(int n)\n    {{\n        return 0;\n    }}\n}}\n");
            proof_for(&src, "Calculator")
        };
        assert!(
            call("return Next(n);").target_proven,
            "appel non qualifié, même classe"
        );
        assert!(call("return this.Next(n);").target_proven);
        assert!(
            call("return other.Next(n);").target_proven,
            "variable déclarée Calculator"
        );
        assert!(
            call("return Calculator.Next(n);").target_proven,
            "appel statique"
        );
        assert!(!call("return base.Next(n);").target_proven);
        assert!(!call("return Make().Next(n);").target_proven, "expression");
        assert!(
            !call("return a.b.Next(n);").target_proven,
            "chaîne de membres"
        );
        assert!(
            !call("return stranger.Next(n);").target_proven,
            "variable non déclarée"
        );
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
            ci("Calculator", "Impl"),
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
            ci("A", "B"),
        );
        assert!(!proof.target_proven);
    }

    #[test]
    fn declared_types_keep_their_qualification_and_refuse_ambiguity() {
        let lines: Vec<String> = [
            "private System.Random service = new System.Random();",
            "Calculator calc;",
            "var made = new Calculator();",
            "Foo twice; Bar twice;",
            "return service;",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            declared_type(&lines, "service").as_deref(),
            Some("System.Random"),
            "la qualification est conservée : System.Random n'est pas Random"
        );
        assert_eq!(declared_type(&lines, "calc").as_deref(), Some("Calculator"));
        assert_eq!(declared_type(&lines, "made").as_deref(), Some("Calculator"));
        assert_eq!(declared_type(&lines, "twice"), None, "deux types : ambigu");
        assert_eq!(declared_type(&lines, "ghost"), None);
    }

    /// `Ping` (class `Calc`, file `Calc.cs`) calls `Next` of class `callee`
    /// (file `Other.cs`).
    fn cross_file(
        caller_src: &str,
        callee_src: &str,
        callee: &'static str,
        count: usize,
    ) -> EdgeProof {
        let s = Sources::from_map(&[("Calc.cs", caller_src), ("Other.cs", callee_src)]);
        verify_edge(
            &s,
            &node("Ping", "Calc.cs", 1, 40),
            &node("Next", "Other.cs", 1, 40),
            1,
            ClassInfo {
                caller: Some("Calc"),
                callee: Some(callee),
                callee_class_count: count,
            },
        )
    }

    #[test]
    fn a_namespace_qualified_type_is_not_a_local_class_of_the_same_name() {
        // The reviewer's case: a local `Random` and a `System.Random` field.
        let src = "class Random\n{\n    private System.Random service = new System.Random();\n    public int Ping(int n)\n    {\n        return service.Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let s = Sources::from_map(&[("Random.cs", src)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "Random.cs", 4, 7),
            &node("Next", "Random.cs", 8, 11),
            1,
            ClassInfo {
                caller: Some("Random"),
                callee: Some("Random"),
                callee_class_count: 1,
            },
        );
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        // The same field typed with the local class (no qualification) is proven.
        let local = src.replace(
            "System.Random service = new System.Random()",
            "Random service = new Random()",
        );
        let s = Sources::from_map(&[("Random.cs", &local)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "Random.cs", 4, 7),
            &node("Next", "Random.cs", 8, 11),
            1,
            ClassInfo {
                caller: Some("Random"),
                callee: Some("Random"),
                callee_class_count: 1,
            },
        );
        assert!(proof.target_proven, "{proof:?}");
    }

    #[test]
    fn a_variable_named_like_the_class_does_not_make_a_static_call() {
        let edge = |src: &str| {
            let s = Sources::from_map(&[("Calculator.cs", src)]);
            verify_edge(
                &s,
                &node("Ping", "Calculator.cs", 3, 7),
                &node("Next", "Calculator.cs", 8, 11),
                1,
                ClassInfo {
                    caller: Some("Calculator"),
                    callee: Some("Calculator"),
                    callee_class_count: 1,
                },
            )
        };
        let body = |decl: &str| {
            format!("class Calculator\n{{\n    public int Ping(int n)\n    {{\n        {decl}\n        return Calculator.Next(n);\n    }}\n    public int Next(int n)\n    {{\n        return Ping(n);\n    }}\n}}\n")
        };
        // The reviewer's case: the local `Calculator` is a `System.Random`.
        let proof = edge(&body("System.Random Calculator = new System.Random();"));
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        // An untyped local of that name: undecidable, so nothing is proven.
        let proof = edge(&body("var Calculator = Make();"));
        assert!(!proof.target_proven, "{proof:?}");
        // A parameter-less static call with no such variable stays proven…
        assert!(edge(&body("")).target_proven);
        // …and a variable of the class's own type (`Color Color`) too.
        assert!(edge(&body("Calculator Calculator = new Calculator();")).target_proven);
    }

    #[test]
    fn a_member_declared_in_another_file_with_an_external_type_proves_nothing() {
        // The reviewer's case: `Base.Calculator` is a `System.Random`, and
        // `Calculator : Base` calls `Calculator.Next(n)`.
        let base =
            "class Base\n{\n    protected System.Random Calculator = new System.Random(42);\n}\n";
        let calc = "class Calculator : Base\n{\n    public int Ping(int n)\n    {\n        return Calculator.Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let edge = |files: &[(&str, &str)]| {
            let s = Sources::from_map(files);
            verify_edge(
                &s,
                &node("Ping", "Calculator.cs", 3, 6),
                &node("Next", "Calculator.cs", 7, 10),
                1,
                ci("Calculator", "Calculator"),
            )
        };
        let proof = edge(&[("Base.cs", base), ("Calculator.cs", calc)]);
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        let why = proof.problem().unwrap();
        assert!(why.contains("externe ou non résolu"), "{why}");
        // The same member typed with the class itself, or no such member
        // anywhere: the static call is the class's.
        let own = base.replace(
            "System.Random Calculator = new System.Random(42)",
            "Calculator Calculator = null",
        );
        assert!(edge(&[("Base.cs", &own), ("Calculator.cs", calc)]).target_proven);
        assert!(edge(&[("Calculator.cs", calc)]).target_proven);
        // An untyped declaration elsewhere cannot be read: nothing is proven.
        let var = base.replace(
            "System.Random Calculator = new System.Random(42)",
            "var Calculator = Make()",
        );
        assert!(!edge(&[("Base.cs", &var), ("Calculator.cs", calc)]).target_proven);
    }

    #[test]
    fn a_bare_type_name_is_resolved_through_namespaces() {
        let callee = "namespace Shop.Core\n{\n    class Calculator { public int Next(int n) { return n; } }\n}\n";
        let call = |ns: &str, using: &str| {
            format!("{using}namespace {ns}\n{{\n    class Calc\n    {{\n        Calculator calc;\n        public int Ping(int n)\n        {{\n            return calc.Next(n);\n        }}\n    }}\n}}\n")
        };
        // Same namespace: the nearer scope wins.
        assert!(cross_file(&call("Shop.Core", ""), callee, "Calculator", 2).target_proven);
        // Another namespace, nothing imported: could be any `Calculator`.
        assert!(!cross_file(&call("Shop.Web", ""), callee, "Calculator", 1).target_proven);
        // Imported, and nothing else is called `Calculator`: proven.
        assert!(
            cross_file(
                &call("Shop.Web", "using Shop.Core;\n"),
                callee,
                "Calculator",
                1
            )
            .target_proven
        );
        // Imported, but another class answers to the same name: ambiguous.
        assert!(
            !cross_file(
                &call("Shop.Web", "using Shop.Core;\n"),
                callee,
                "Calculator",
                2
            )
            .target_proven
        );
        // The callee's fully qualified name is proof by itself.
        let qualified =
            call("Shop.Web", "").replace("Calculator calc;", "Shop.Core.Calculator calc;");
        assert!(cross_file(&qualified, callee, "Calculator", 2).target_proven);
    }

    #[test]
    fn a_local_delegate_hides_the_method_it_shares_a_name_with() {
        // The reviewer's case: `Next` is a local `Func<int,int>` in `Ping`.
        let hidden = "class Calculator\n{\n    public int Ping(int n)\n    {\n        System.Func<int, int> Next = x => x + 1;\n        return Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n";
        let s = Sources::from_map(&[("C.cs", hidden)]);
        let edge = |src_lines: (u32, u32)| {
            verify_edge(
                &s,
                &node("Ping", "C.cs", src_lines.0, src_lines.1),
                &node("Next", "C.cs", 8, 11),
                1,
                ci("Calculator", "Calculator"),
            )
        };
        let proof = edge((3, 7));
        assert!(proof.call_found && !proof.target_proven, "{proof:?}");
        assert!(proof.problem().unwrap().contains("variable locale"));
        // A parameter or a lambda parameter of that name hides it too.
        for body in [
            "public int Ping(int n, System.Func<int, int> Next)\n    {\n        return Next(n);\n    }",
            "public int Ping(int n)\n    {\n        return Run(Next => Next(n));\n    }",
            "public int Ping(int n)\n    {\n        var Next = Make();\n        return Next(n);\n    }",
        ] {
            let src = format!("class Calculator\n{{\n    {body}\n    public int Next(int n) {{ return 0; }}\n}}\n");
            let s = Sources::from_map(&[("C.cs", &src)]);
            let proof = verify_edge(
                &s,
                &node("Ping", "C.cs", 3, 6),
                &node("Next", "C.cs", 7, 7),
                1,
                ci("Calculator", "Calculator"),
            );
            assert!(!proof.target_proven, "{body}\n{proof:?}");
        }
        // Without any such name the bare call is the method.
        let plain = "class Calculator\n{\n    public int Ping(int n)\n    {\n        return Next(n);\n    }\n    public int Next(int n) { return 0; }\n}\n";
        let s = Sources::from_map(&[("C.cs", plain)]);
        let proof = verify_edge(
            &s,
            &node("Ping", "C.cs", 3, 6),
            &node("Next", "C.cs", 7, 7),
            1,
            ci("Calculator", "Calculator"),
        );
        assert!(proof.target_proven, "{proof:?}");
    }
}
