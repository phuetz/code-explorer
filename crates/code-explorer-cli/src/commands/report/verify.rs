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

use code_explorer_core::graph::types::GraphNode;

/// Lazy, cached access to the source files of the audited repository.
pub struct Sources {
    root: Option<PathBuf>,
    memory: HashMap<String, String>,
    cache: RefCell<HashMap<String, Option<Rc<Vec<String>>>>>,
}

impl Sources {
    /// Read from `root` on disk (files over 2 MB are ignored).
    pub fn from_dir(root: &Path) -> Self {
        Self {
            root: Some(root.to_path_buf()),
            memory: HashMap::new(),
            cache: RefCell::default(),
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
            cache: RefCell::default(),
        }
    }

    pub fn lines(&self, path: &str) -> Option<Rc<Vec<String>>> {
        let key = path.replace('\\', "/");
        if let Some(hit) = self.cache.borrow().get(&key) {
            return hit.clone();
        }
        let text = match &self.root {
            Some(root) => {
                let full = root.join(&key);
                match std::fs::metadata(&full) {
                    Ok(m) if m.len() <= 2 * 1024 * 1024 => std::fs::read(&full)
                        .ok()
                        .map(|b| String::from_utf8_lossy(&b).into_owned()),
                    _ => None,
                }
            }
            None => self.memory.get(&key).cloned(),
        };
        let lines = text.map(|t| Rc::new(t.lines().map(str::to_string).collect::<Vec<_>>()));
        self.cache.borrow_mut().insert(key, lines.clone());
        lines
    }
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
    let lines = sources.lines(path)?;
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
    /// Other code-base methods bearing the callee's name.
    pub homonyms: usize,
    /// Declarations of that name in the callee's own file.
    pub declarations_in_file: usize,
}

impl EdgeProof {
    pub fn ok(&self) -> bool {
        self.call_found && self.homonyms == 0 && self.declarations_in_file <= 1
    }

    pub fn problem(&self) -> Option<String> {
        if self.ok() {
            return None;
        }
        let mut why = Vec::new();
        if !self.call_found {
            why.push("appel non retrouvé dans le corps de l'appelant".to_string());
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

/// Verify one edge against the sources. `same_name` is how many nodes of the
/// graph bear the callee's name (itself included).
pub fn verify_edge(
    sources: &Sources,
    caller: &GraphNode,
    callee: &GraphNode,
    same_name: usize,
) -> EdgeProof {
    let callee_name = &callee.properties.name;
    let call_found = caller
        .properties
        .start_line
        .zip(caller.properties.end_line)
        .and_then(|(s, e)| {
            let lines = sources.lines(&caller.properties.file_path)?;
            let from = (s as usize).saturating_sub(1);
            let to = (e as usize).min(lines.len());
            (from < to).then(|| {
                lines[from..to]
                    .iter()
                    .any(|l| !call_sites(l, callee_name).is_empty())
            })
        })
        .unwrap_or(false);
    let declarations_in_file = sources
        .lines(&callee.properties.file_path)
        .map(|l| declaration_count(&l, callee_name))
        .unwrap_or(0);
    EdgeProof {
        caller: caller.properties.name.clone(),
        callee: callee_name.clone(),
        call_found,
        homonyms: same_name.saturating_sub(1),
        declarations_in_file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let proof = verify_edge(&s, &caller, &callee, 1);
        assert!(proof.ok(), "{:?}", proof.problem());
        // Another method of the code base bears the name: ambiguous.
        let ambiguous = verify_edge(&s, &caller, &callee, 3);
        assert!(!ambiguous.ok());
        assert!(ambiguous
            .problem()
            .unwrap()
            .contains("2 autre(s) méthode(s)"));
        // The call is not in the body.
        let elsewhere = verify_edge(&s, &node("A", "B.cs", 2, 2), &callee, 1);
        assert!(elsewhere.problem().unwrap().contains("appel non retrouvé"));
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
        );
        assert!(proof.call_found);
        assert_eq!(proof.declarations_in_file, 2);
        assert!(!proof.ok());
    }
}
