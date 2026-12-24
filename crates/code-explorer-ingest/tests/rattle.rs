use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use code_explorer_ingest::phases::file_type::detect_language_for_path;
use code_explorer_ingest::phases::parsing::rattle;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

static TEST_DIR_SEQ: AtomicUsize = AtomicUsize::new(0);

fn make_fixture_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("ce-rattle-{name}-{}-{seq}", std::process::id()));
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(full, content).unwrap();
    }
    root
}

async fn analyze_files(name: &str, files: &[(&str, &str)]) -> (PathBuf, KnowledgeGraph) {
    let dir = make_fixture_dir(name, files);
    let result = run_pipeline(
        &dir,
        None,
        PipelineOptions {
            skip_git: true,
            include_docs: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    (dir, result.graph)
}

fn has_symbol(graph: &KnowledgeGraph, name: &str, label: NodeLabel, lang: &str) -> bool {
    graph.iter_nodes().any(|n| {
        n.label == label
            && n.properties.name == name
            && n.properties.language.is_some_and(|l| l.as_str() == lang)
    })
}

fn has_edge(graph: &KnowledgeGraph, rel: RelationshipType, from_name: &str, to_name: &str) -> bool {
    graph.iter_relationships().any(|e| {
        e.rel_type == rel
            && graph
                .get_node(&e.source_id)
                .is_some_and(|s| s.properties.name == from_name)
            && graph
                .get_node(&e.target_id)
                .is_some_and(|t| t.properties.name == to_name)
    })
}

#[test]
fn detects_rt_as_rattle_and_keeps_rs_and_antt_distinct() {
    assert_eq!(
        detect_language_for_path(Path::new("src/lib.rt"), "src/lib.rt"),
        Some(SupportedLanguage::Rattle)
    );
    // Lowercase only, like the Rattle compiler: an uppercase `.RT` was
    // detected but its imports and calls were never resolved.
    assert_eq!(
        detect_language_for_path(Path::new("src/LIB.RT"), "src/LIB.RT"),
        None
    );
    assert_eq!(
        detect_language_for_path(Path::new("src/lib.rs"), "src/lib.rs"),
        Some(SupportedLanguage::Rust)
    );
    assert_eq!(
        detect_language_for_path(Path::new("specs/Lib.antt"), "specs/Lib.antt"),
        None
    );
}

#[tokio::test]
async fn uppercase_rt_is_not_indexed_as_a_partial_rattle_graph() {
    let files = [
        (
            "src/lib.RT",
            "pub mod math;\nuse crate::math::add;\npub fn run() -> u8 {\n    add(1, 2)\n}\n",
        ),
        (
            "src/math.RT",
            "pub fn add(a: u8, b: u8) -> u8\n    ensures { result ≡ a + b }\n{\n    a + b\n}\n",
        ),
    ];
    let (_dir, graph) = analyze_files("uppercase", &files).await;
    let rattle_nodes: Vec<_> = graph
        .iter_nodes()
        .filter(|n| n.properties.language == Some(SupportedLanguage::Rattle))
        .map(|n| n.id.clone())
        .collect();
    assert!(
        rattle_nodes.is_empty(),
        "unexpected Rattle nodes: {rattle_nodes:?}"
    );
    for name in ["run", "add"] {
        assert!(
            !graph
                .iter_nodes()
                .any(|n| n.label == NodeLabel::Function && n.properties.name == name),
            "`{name}` must not be indexed from an uppercase .RT file"
        );
    }
}

#[tokio::test]
async fn rattle_indexes_symbols_contracts_imports_and_calls() {
    let files = [
        (
            "src/lib.rt",
            r#"ghost { from Rattle.demo.specs use Spec };

pub mod math;
pub mod models;

use crate::math::add_bounded;
use crate::models::even::Even;

pub trait Score {
    ghost value: { Self → ℕ };
    fn score(&self) -> u8
        ensures { result ≡ value self.now };
}

pub enum State {
    Empty,
    Ready(u8),
}

pub type Amount = u8;
pub const LIMIT: u8 = 100;

pub fn run(a: u8, b: u8) -> u8
    requires small { a + b < 100 }
    ensures bounded { result ≡ a + b }
{
    let even = Even::new();
    let base = add_bounded(a, b);
    let _ = prove! { base + even.score() < 256 };
    base
}
"#,
        ),
        (
            "src/math.rt",
            r#"pub fn add_bounded(x: u8, y: u8) -> u8
    requires fits { x + y < 255 }
    ensures exact { result ≡ x + y }
    total_if { true }
    panics_only_if { ⊥ }
{
    helper_id(x) + y
}

fn helper_id(v: u8) -> u8 {
    v
}
"#,
        ),
        ("src/models/mod.rt", "pub mod even;\n"),
        (
            "src/models/even.rt",
            r#"use super::super::Score;

pub struct Even {
    pin n: u8,
    ghost is_even: { n % 2 ≡ 0 },
}

impl Even {
    pub fn new() -> Even
        ensures { result.n ≡ 0 }
    {
        Even { n: 0 }
    }
}

impl Score for Even as EvenScore {
    ghost value = { λ it. it.n };

    fn score(&self) -> u8
        ensures { result ≡ self.n }
    {
        let _r: &pin mut u8 = &pin mut self.n;
        self.n
    }
}
"#,
        ),
        (
            "specs/Lib.antt",
            "mod specs where\npub def helper_in_antt : ℕ = 42\n",
        ),
    ];

    let (_dir, graph) = analyze_files("full-crate", &files).await;

    // Core symbols extracted with Rattle language tag.
    for (name, label) in [
        ("math", NodeLabel::Module),
        ("models", NodeLabel::Module),
        ("Score", NodeLabel::Trait),
        ("State", NodeLabel::Enum),
        ("Amount", NodeLabel::TypeAlias),
        ("LIMIT", NodeLabel::Const),
        ("run", NodeLabel::Function),
        ("add_bounded", NodeLabel::Function),
        ("helper_id", NodeLabel::Function),
        ("Even", NodeLabel::Struct),
        ("new", NodeLabel::Function),
        ("score", NodeLabel::Function),
    ] {
        assert!(
            has_symbol(&graph, name, label, "rattle"),
            "missing rattle {label:?} '{name}'"
        );
    }

    // `.antt` spec file must NOT be indexed as Rattle.
    assert!(
        !graph
            .iter_nodes()
            .any(|n| n.properties.name == "helper_in_antt"),
        ".antt spec file should not be indexed as code symbols"
    );

    // Contract and ghost annotations exist and DECORATE their owning symbols.
    assert!(
        has_symbol(
            &graph,
            "run.requires.small",
            NodeLabel::Annotation,
            "rattle"
        ),
        "missing run.requires.small annotation"
    );
    assert!(
        has_symbol(
            &graph,
            "run.ensures.bounded",
            NodeLabel::Annotation,
            "rattle"
        ),
        "missing run.ensures.bounded annotation"
    );
    assert!(
        has_edge(
            &graph,
            RelationshipType::Decorates,
            "run.requires.small",
            "run"
        ),
        "missing DECORATES edge run.requires.small -> run"
    );
    assert!(
        has_symbol(
            &graph,
            "Even.ghost.is_even",
            NodeLabel::Annotation,
            "rattle"
        ),
        "missing Even.ghost.is_even annotation"
    );
    assert!(
        has_edge(
            &graph,
            RelationshipType::Decorates,
            "Even.ghost.is_even",
            "Even"
        ),
        "missing DECORATES edge Even.ghost.is_even -> Even"
    );

    // `impl` method nesting (`HasMethod`).
    assert!(
        has_edge(&graph, RelationshipType::HasMethod, "Even", "new"),
        "missing HasMethod Even -> new"
    );
    assert!(
        has_edge(&graph, RelationshipType::HasMethod, "Even", "score"),
        "missing HasMethod Even -> score"
    );

    // Cross-file imports (`.rt` -> `.rt`).
    assert!(
        has_edge(&graph, RelationshipType::Imports, "lib.rt", "math.rt"),
        "missing Imports edge lib.rt -> math.rt"
    );
    assert!(
        has_edge(&graph, RelationshipType::Imports, "lib.rt", "even.rt"),
        "missing Imports edge lib.rt -> even.rt"
    );

    // Calls within file and across files.
    assert!(
        has_edge(&graph, RelationshipType::Calls, "add_bounded", "helper_id"),
        "missing Calls edge add_bounded -> helper_id"
    );
    assert!(
        has_edge(&graph, RelationshipType::Calls, "run", "add_bounded"),
        "missing Calls edge run -> add_bounded"
    );
    assert!(
        has_edge(&graph, RelationshipType::Calls, "run", "new"),
        "missing Calls edge run -> Even::new"
    );
}

#[tokio::test]
async fn rattle_contract_expressions_do_not_create_spurious_calls_and_malformed_clause_does_not_panic(
) {
    let files = [(
        "src/lib.rt",
        r#"pub fn helper_id(x: u8) -> u8 {
    x
}

// Contract mentions helper_id(...) and prove! calls helper_id(...), neither
// should produce a runtime Calls edge from caller -> helper_id.
pub fn caller(x: u8) -> u8
    requires { helper_id(x) < 10 }
    ensures { result ≡ helper_id(x) }
{
    prove! { helper_id(x) < 10 };
    x
}

// Intentionally unclosed contract clause: ingestion must not panic and must
// still index subsequent well-formed functions.
pub fn unclosed(x: u8) -> u8
    requires { x < 10
{
    x
}

pub fn after_broken() -> u8 {
    1
}
"#,
    )];

    let (_dir, graph) = analyze_files("edge-cases", &files).await;

    assert!(has_symbol(
        &graph,
        "helper_id",
        NodeLabel::Function,
        "rattle"
    ));
    assert!(has_symbol(&graph, "caller", NodeLabel::Function, "rattle"));
    assert!(
        !has_edge(&graph, RelationshipType::Calls, "caller", "helper_id"),
        "AnTT contract / prove! mentions must not emit spurious Calls edges"
    );
    assert!(
        has_symbol(&graph, "after_broken", NodeLabel::Function, "rattle"),
        "expected parser recovery to keep indexing symbols after malformed clause"
    );
}

#[tokio::test]
async fn rattle_impl_method_calls_and_pin_closures_and_no_orphan_annotations() {
    let files = [(
        "src/lib.rt",
        r#"pub trait Score {
    ghost value: { Self → ℕ };
    fn score(&self) -> u8
        ensures { result ≡ value self.now };
}

pub trait Container {
    ghost tag: { ℕ };
}

pub struct Card {
    rank: u8,
}

pub struct Boxed<T> {
    inner: T,
}

pub type LocalAlias<T> = (u8, T);

impl<T> Container for LocalAlias<T> {
    ghost local_tag = { 2 };
}

impl Container for external::LocalAlias<u8> {
    ghost external_tag = { 3 };
}

impl Score for Card {
    ghost value = { λ it. it.rank };

    fn score(&self) -> u8 {
        self.rank
    }
}

impl Score for (u64, u8) {
    ghost value = { λ it. it.1 };

    fn score(&self) -> u8 {
        self.1
    }
}

impl<T> Container for Boxed<T> {
    ghost tag = { 1 };
}

pub struct Counter {
    n: u8,
}

fn bump(x: u8) -> u8 {
    x + 1
}

impl Counter {
    pub fn go(&self, x: u8) -> u8 {
        bump(x)
    }

    pub fn chain(&self, x: u8) -> u8 {
        self.go(x)
    }

    pub fn poll(&pin mut self) -> u8 {
        self.n
    }

    pub fn finish(pin self) {}
}

pub fn run_closure() -> u8 {
    let c = Counter { n: 1 };
    let call = |f: u8| f;
    call({
        let run = ||
            requires closure_ready { true }
            ensures closure_result { result ≡ 2 }
        {
            let _future = async move
                requires async_ready { true }
                ensures async_result { result ≡ 3 }
            {
                3
            };
            bump(c.n)
        };
        run()
    })
}
"#,
    )];

    let (_dir, graph) = analyze_files("impl-pin-closure-annotations", &files).await;

    let file_id = code_explorer_core::id::generate_id("File", "src/lib.rt");
    let go_id = code_explorer_core::id::generate_id("Function", "src/lib.rt:Counter.go");
    let chain_id = code_explorer_core::id::generate_id("Function", "src/lib.rt:Counter.chain");
    let bump_id = code_explorer_core::id::generate_id("Function", "src/lib.rt:bump");

    // Verify internal impl method CALLS edges originate from the method, never from File.
    assert!(
        graph
            .iter_relationships()
            .any(|e| e.rel_type == RelationshipType::Calls
                && e.source_id == go_id
                && e.target_id == bump_id),
        "expected CALLS Counter.go -> bump"
    );
    assert!(
        graph
            .iter_relationships()
            .any(|e| e.rel_type == RelationshipType::Calls
                && e.source_id == chain_id
                && e.target_id == go_id),
        "expected CALLS Counter.chain -> Counter.go"
    );
    assert!(
        !graph
            .iter_relationships()
            .any(|e| e.rel_type == RelationshipType::Calls
                && e.source_id == file_id
                && (e.target_id == bump_id || e.target_id == go_id)),
        "method calls must not be attributed to File node"
    );

    // Pin receivers parsed cleanly as functions on Counter.
    assert!(has_symbol(&graph, "poll", NodeLabel::Function, "rattle"));
    assert!(has_symbol(&graph, "finish", NodeLabel::Function, "rattle"));
    assert!(has_edge(
        &graph,
        RelationshipType::HasMethod,
        "Counter",
        "poll"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::HasMethod,
        "Counter",
        "finish"
    ));

    // Call inside untyped closure with clauses resolves to run_closure -> bump.
    assert!(
        has_edge(&graph, RelationshipType::Calls, "run_closure", "bump"),
        "expected CALLS run_closure -> bump inside untyped closure with contracts"
    );

    let source = files[0].1;
    for (header, clauses) in [
        (
            "let run = ||",
            ["requires.closure_ready", "ensures.closure_result"],
        ),
        (
            "let _future = async move",
            ["requires.async_ready", "ensures.async_result"],
        ),
    ] {
        let line = source
            .lines()
            .position(|text| text.trim() == header)
            .unwrap() as u32
            + 1;
        let owner = graph
            .iter_nodes()
            .find(|node| {
                node.label == NodeLabel::CodeElement && node.properties.start_line == Some(line)
            })
            .unwrap_or_else(|| panic!("missing expression owner at {header}"));
        for clause in clauses {
            let name = format!("{}.{clause}", owner.properties.name);
            assert!(has_symbol(&graph, &name, NodeLabel::Annotation, "rattle"));
            assert!(has_edge(
                &graph,
                RelationshipType::Decorates,
                &name,
                &owner.properties.name
            ));
            assert!(has_edge(&graph, RelationshipType::Defines, "lib.rt", &name));
        }
    }

    // Ghost declarations in `impl Trait for Type` / tuple / generic and bodyless trait method contracts.
    assert!(has_symbol(
        &graph,
        "Card.ghost.value",
        NodeLabel::Annotation,
        "rattle"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "Card.ghost.value",
        "Card"
    ));
    assert!(has_symbol(
        &graph,
        "Score.ghost.value",
        NodeLabel::Annotation,
        "rattle"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "Score.ghost.value",
        "Score"
    ));
    assert!(has_symbol(
        &graph,
        "Boxed.ghost.tag",
        NodeLabel::Annotation,
        "rattle"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "Boxed.ghost.tag",
        "Boxed"
    ));
    assert!(has_symbol(
        &graph,
        "LocalAlias",
        NodeLabel::TypeAlias,
        "rattle"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "LocalAlias.ghost.local_tag",
        "LocalAlias"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "Container.ghost.external_tag",
        "Container"
    ));
    assert!(has_symbol(
        &graph,
        "Score.score.ensures",
        NodeLabel::Annotation,
        "rattle"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Decorates,
        "Score.score.ensures",
        "Score"
    ));

    // Zero orphan annotations.
    let orphans: Vec<_> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::Annotation)
        .filter(|n| {
            !graph
                .iter_relationships()
                .any(|e| e.rel_type == RelationshipType::Decorates && e.source_id == n.id)
        })
        .map(|n| n.properties.name.clone())
        .collect();
    assert!(
        orphans.is_empty(),
        "unexpected orphan annotations: {orphans:?}"
    );
}

#[tokio::test]
async fn rust_behavior_remains_unchanged() {
    let files = [
        (
            "src/lib.rs",
            r#"pub mod math;
use crate::math::add;

pub struct Boxed {
    pub value: u8,
}

impl Boxed {
    pub fn new(value: u8) -> Self {
        Self { value }
    }

    pub fn go(&self, x: u8) -> u8 {
        add(self.value, x)
    }

    pub fn chain(x: u8) -> u8 {
        let item = Boxed::new(x);
        item.go(1)
    }
}

pub fn run(a: u8, b: u8) -> u8 {
    let item = Boxed::new(a);
    add(item.value, b)
}
"#,
        ),
        (
            "src/math.rs",
            r#"pub fn add(x: u8, y: u8) -> u8 {
    x + y
}
"#,
        ),
    ];

    let (_dir, graph) = analyze_files("rust-non-regression", &files).await;

    assert!(has_symbol(&graph, "Boxed", NodeLabel::Struct, "rust"));
    assert!(has_symbol(&graph, "new", NodeLabel::Function, "rust"));
    assert!(has_symbol(&graph, "go", NodeLabel::Function, "rust"));
    assert!(has_symbol(&graph, "chain", NodeLabel::Function, "rust"));
    assert!(has_symbol(&graph, "run", NodeLabel::Function, "rust"));
    assert!(has_symbol(&graph, "add", NodeLabel::Function, "rust"));
    assert!(has_edge(
        &graph,
        RelationshipType::HasMethod,
        "Boxed",
        "new"
    ));
    assert!(has_edge(
        &graph,
        RelationshipType::Imports,
        "lib.rs",
        "math.rs"
    ));
    assert!(has_edge(&graph, RelationshipType::Calls, "run", "add"));
    assert!(has_edge(&graph, RelationshipType::Calls, "run", "new"));
    let go_id = code_explorer_core::id::generate_id("Function", "src/lib.rs:Boxed.go");
    let chain_id = code_explorer_core::id::generate_id("Function", "src/lib.rs:Boxed.chain");
    let new_id = code_explorer_core::id::generate_id("Function", "src/lib.rs:Boxed.new");
    let add_id = code_explorer_core::id::generate_id("Function", "src/math.rs:add");
    assert!(
        graph
            .iter_relationships()
            .any(|e| e.rel_type == RelationshipType::Calls
                && e.source_id == go_id
                && e.target_id == add_id),
        "expected Rust CALLS Boxed.go -> add"
    );
    assert!(
        graph
            .iter_relationships()
            .any(|e| e.rel_type == RelationshipType::Calls
                && e.source_id == chain_id
                && e.target_id == new_id),
        "expected Rust CALLS Boxed.chain -> Boxed.new"
    );
    assert!(
        !graph.iter_nodes().any(|n| n.label == NodeLabel::Annotation),
        "plain Rust files must not gain Rattle contract annotations"
    );
}

fn count_syntax_errors(node: tree_sitter::Node) -> (usize, usize) {
    let mut errors = 0usize;
    let mut missing = 0usize;
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.is_missing() {
            missing += 1;
        } else if n.kind() == "ERROR" {
            errors += 1;
        }
        let mut cursor = n.walk();
        for child in n.children(&mut cursor) {
            stack.push(child);
        }
    }
    (errors, missing)
}

fn collect_rt_files(dir: &Path, out: &mut Vec<PathBuf>, links: &mut usize) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            // A symbolic link repeats a file measured at its real path (or
            // points outside the corpus): count it apart, measure it once.
            if entry.file_type().is_ok_and(|t| t.is_symlink()) {
                *links += 1;
                continue;
            }
            if p.is_dir() {
                collect_rt_files(&p, out, links);
            } else if p.extension().and_then(|e| e.to_str()) == Some("rt") {
                out.push(p);
            }
        }
    }
}

/// Run with:
/// `RATTLE_CORPUS_DIR=/path/to/rattle-corpus cargo test -p code-explorer-ingest --test rattle measure_real_rattle_corpus -- --ignored --nocapture`
#[test]
#[ignore = "requires downloaded Rattle .rt corpus via RATTLE_CORPUS_DIR"]
fn measure_real_rattle_corpus() {
    use std::io::Write;
    let corpus = std::env::var("RATTLE_CORPUS_DIR").expect("RATTLE_CORPUS_DIR not set");
    let root = PathBuf::from(corpus);
    let mut files = Vec::new();
    let mut links = 0usize;
    collect_rt_files(&root, &mut files, &mut links);
    files.sort();
    assert!(
        !files.is_empty(),
        "no .rt files found in {}",
        root.display()
    );

    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .unwrap();

    let mut raw_clean = 0usize;
    let mut raw_errors = 0usize;
    let mut raw_missing = 0usize;
    let mut san_clean = 0usize;
    let mut san_errors = 0usize;
    let mut san_missing = 0usize;
    let mut total_contracts = 0usize;
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut still_failing: Vec<(String, usize, usize, String)> = Vec::new();
    // Optional per-contract listing (`file<TAB>line<TAB>kind<TAB>name`) to
    // compare two revisions of the sanitizer file by file.
    let mut contracts_out = std::env::var_os("RATTLE_CONTRACTS_OUT").map(|p| {
        std::io::BufWriter::new(std::fs::File::create(p).expect("create RATTLE_CONTRACTS_OUT"))
    });

    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let src = std::fs::read_to_string(path).unwrap();

        let raw_tree = parser.parse(&src, None).unwrap();
        let (re, rm) = count_syntax_errors(raw_tree.root_node());
        raw_errors += re;
        raw_missing += rm;
        if !raw_tree.root_node().has_error() {
            raw_clean += 1;
        }

        let prep = rattle::prepare(&src);
        assert_eq!(
            prep.sanitized.len(),
            src.len(),
            "byte length mismatch in {rel}"
        );
        total_contracts += prep.contracts.len();
        for c in &prep.contracts {
            *by_kind.entry(c.kind.clone()).or_default() += 1;
            if let Some(out) = contracts_out.as_mut() {
                let name = c.name.as_deref().unwrap_or("-");
                writeln!(out, "{rel}\t{}\t{}\t{name}", c.start_line, c.kind).unwrap();
            }
        }

        let san_tree = parser.parse(&prep.sanitized, None).unwrap();
        let (se, sm) = count_syntax_errors(san_tree.root_node());
        san_errors += se;
        san_missing += sm;
        if !san_tree.root_node().has_error() {
            san_clean += 1;
        } else {
            // Capture the first ERROR snippet for diagnosis.
            let mut first = String::new();
            let mut stack = vec![san_tree.root_node()];
            while let Some(n) = stack.pop() {
                if n.kind() == "ERROR" || n.is_missing() {
                    let row = n.start_position().row + 1;
                    let line = src.lines().nth(row.saturating_sub(1)).unwrap_or("").trim();
                    first = format!("L{row}: {}", &line.chars().take(100).collect::<String>());
                    break;
                }
                let mut c = n.walk();
                let kids: Vec<_> = n.children(&mut c).collect();
                for ch in kids.into_iter().rev() {
                    stack.push(ch);
                }
            }
            still_failing.push((rel, se, sm, first));
        }
    }

    println!("=== Rattle Real Corpus Measurement ===");
    println!("Files: {} (symbolic links skipped: {links})", files.len());
    println!(
        "RAW tree-sitter-rust:       {raw_clean}/{} clean | ERROR={raw_errors} | MISSING={raw_missing}",
        files.len()
    );
    println!(
        "SANITIZED tree-sitter-rust: {san_clean}/{} clean | ERROR={san_errors} | MISSING={san_missing}",
        files.len()
    );
    println!("Extracted contracts/ghosts: {total_contracts} {by_kind:?}");
    if !still_failing.is_empty() {
        println!("Still failing files ({}):", still_failing.len());
        for (rel, se, sm, first) in &still_failing {
            println!("  {rel} (ERROR={se}, MISSING={sm}) -> {first}");
        }
    }
}

#[tokio::test]
async fn package_calls_follow_visible_rattle_imports_only() {
    let files = [
        ("crates/red/src/lib.rt", "pub fn stamp() {}\n"),
        ("crates/blue/src/lib.rt", "pub fn stamp() {}\n"),
        ("rust-engine/src/rt_core/red.rs", "pub fn stamp() {}\n"),
        (
            "crates/app/src/main.rt",
            r#"
use red::{stamp, stamp as mark};
fn paint() { stamp(); }
fn alias() { mark(); }
fn shadow() { use missing::stamp; stamp(); }
fn other() { blue::stamp(); }
fn conflict() { use red::stamp; use blue::stamp; stamp(); }
"#,
        ),
    ];
    let (_, graph) = analyze_files("packages", &files).await;
    let targets = |caller: &str| {
        graph
            .iter_relationships()
            .filter(|e| {
                e.rel_type == RelationshipType::Calls
                    && e.source_id.ends_with(&format!(":{caller}"))
            })
            .map(|e| e.target_id.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(targets("paint"), ["Function:crates/red/src/lib.rt:stamp"]);
    assert_eq!(targets("alias"), ["Function:crates/red/src/lib.rt:stamp"]);
    assert!(targets("shadow").is_empty());
    assert_eq!(targets("other"), ["Function:crates/blue/src/lib.rt:stamp"]);
    assert!(targets("conflict").is_empty());
    assert!(graph
        .iter_nodes()
        .any(|n| n.properties.name == "conflict" && n.properties.ambiguous_calls.is_some()));
    assert!(has_edge(
        &graph,
        RelationshipType::Imports,
        "main.rt",
        "lib.rt"
    ));
    assert!(!has_edge(
        &graph,
        RelationshipType::Imports,
        "main.rt",
        "red.rs"
    ));
}

#[tokio::test]
async fn imported_rattle_type_selects_its_own_constructor() {
    let (_, graph) = analyze_files(
        "constructors",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
pub struct Length;
impl Length { pub fn new() -> Self { Length } }
pub struct Weight;
impl Weight { pub fn new() -> Self { Weight } }
"#,
            ),
            (
                "crates/app/src/main.rt",
                "use units::Weight;\nfn weigh() { Weight::new(); }\n",
            ),
        ],
    )
    .await;
    let targets: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls && e.source_id.ends_with(":weigh"))
        .map(|e| e.target_id.as_str())
        .collect();
    assert_eq!(targets, ["Function:crates/units/src/lib.rt:Weight.new"]);
}

#[tokio::test]
async fn rattle_scopes_owners_and_visibility() {
    let (_, graph) = analyze_files(
        "scopes",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
pub struct Length;
impl Length { pub fn new() -> Self { Length } }
pub struct Weight;
impl Weight { pub fn new() -> Self { Weight } }
pub fn stamp() {}
fn hidden() {}
"#,
            ),
            (
                "crates/app/src/main.rt",
                r#"
use units::Weight;
use units as u;
use units::hidden;
fn shadow_type() { use missing::Weight; Weight::new(); }
fn shadow_alias() { use missing as u; u::stamp(); }
fn qualified() { units::Weight::new(); }
fn receiver() { let w: Weight; w.new(); }
fn private() { hidden(); }
fn glob() { use units::*; stamp(); }
fn alias_ok() { u::stamp(); }
"#,
            ),
            ("src/main.rt", "use units::stamp; fn root() { stamp(); }"),
            (
                "workspace/src/main.rt",
                "use units::stamp; fn member() { stamp(); }",
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| {
            (
                e.source_id.rsplit(':').next().unwrap(),
                e.target_id.as_str(),
            )
        })
        .collect();
    calls.sort();
    let stamp = "Function:crates/units/src/lib.rt:stamp";
    let new = "Function:crates/units/src/lib.rt:Weight.new";
    assert_eq!(
        calls,
        [
            ("alias_ok", stamp),
            ("member", stamp),
            ("qualified", new),
            ("receiver", new),
            ("root", stamp)
        ]
    );
}

#[tokio::test]
async fn cross_package_visibility() {
    let (_, graph) = analyze_files(
        "visibility",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
pub struct Weight;
impl Weight { fn new() -> Self { Weight } pub fn visible() {} }
struct Hidden;
impl Hidden { pub fn new() -> Self { Hidden } }
mod internal;
pub mod api;
pub(crate) mod restricted;
pub use internal::leak;
pub(crate) use api::inside;
pub use api::outside;
"#,
            ),
            (
                "crates/units/src/internal.rt",
                "pub fn secret() {} pub fn leak() {}",
            ),
            (
                "crates/units/src/restricted.rt",
                "pub fn restricted_fn() {}",
            ),
            ("crates/units/src/unknown.rt", "pub fn uncertain() {}"),
            (
                "crates/units/src/api.rt",
                "pub mod nested; pub fn inside() {} pub fn outside() {}",
            ),
            ("crates/units/src/api/nested.rt", "pub fn ok() {}"),
            (
                "crates/app/src/main.rt",
                r#"
use units::Weight;
use units::Hidden;
fn method() { Weight::new(); }
fn receiver() { let w: Weight; w.new(); }
fn private_type() { Hidden::new(); }
fn qualified() { units::Hidden::new(); }
fn private_module() { units::internal::secret(); }
fn restricted_module() { units::restricted::restricted_fn(); }
fn missing_module() { units::unknown::uncertain(); }
fn private_path() { units::leak(); }
fn restricted_use() { units::inside(); }
fn valid() { units::outside(); Weight::visible(); units::api::nested::ok(); }
"#,
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| {
            (
                e.source_id.rsplit(':').next().unwrap(),
                e.target_id.as_str(),
            )
        })
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            ("valid", "Function:crates/units/src/api.rt:outside"),
            ("valid", "Function:crates/units/src/api/nested.rt:ok"),
            ("valid", "Function:crates/units/src/lib.rt:Weight.visible")
        ]
    );
}

#[tokio::test]
async fn cross_package_modifiers() {
    let (_, graph) = analyze_files(
        "modifiers",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
pub async fn later() {}
pub unsafe fn raw() {}
pub const fn constant() {}
pub extern "C" fn foreign() {}
pub(crate) fn local() {}
pub(super) fn parent() {}
pub(in crate::units) fn restricted() {}
"#,
            ),
            (
                "crates/app/src/main.rt",
                r#"
fn call() {
    units::later(); units::raw(); units::constant(); units::foreign();
    units::local(); units::parent(); units::restricted();
}
"#,
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| e.target_id.rsplit(':').next().unwrap())
        .collect();
    calls.sort();
    assert_eq!(calls, ["constant", "foreign", "later", "raw"]);
}

#[tokio::test]
async fn cross_package_test_only_exports() {
    let (_, graph) = analyze_files(
        "test_exports",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
#[cfg(test)] pub fn helper() {}
#[cfg(test)] pub struct Mock;
impl Mock { pub fn make() {} }
pub struct Real;
#[cfg(test)] impl Real { pub fn fake() {} }
impl Real {
    #[cfg(test)] pub fn stub() {}
    pub fn live() {}
}
pub fn ready() {}
"#,
            ),
            (
                "crates/app/src/main.rt",
                r#"
use units::Real;
use units::Mock;
fn call() {
    units::helper(); Mock::make(); Real::fake(); Real::stub();
    Real::live(); units::ready();
}
"#,
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| e.target_id.rsplit(':').next().unwrap())
        .collect();
    calls.sort();
    assert_eq!(calls, ["Real.live", "ready"]);
}

#[tokio::test]
async fn cross_package_factory_visibility() {
    let (_, graph) = analyze_files("factories", &[
        ("crates/units/src/lib.rt", r#"
mod internal;
#[cfg(test)] pub struct Mock;
impl Mock { pub fn make() -> Self { Mock } pub fn run(&self) {} }
pub struct Real;
impl Real {
    pub fn make() -> Self { Real }
    fn secret(&self) {}
    pub(crate) fn restricted(&self) {}
    #[cfg(test)] pub fn stub(&self) {}
    fn hidden() -> Self { Real }
    fn next(&self) -> Self { Real }
    pub fn live(&self) {}
}
"#),
        ("crates/units/src/internal.rt", "pub struct Inner; impl Inner { pub fn make() -> Self { Inner } pub fn leak(&self) {} }"),
        ("crates/app/src/main.rt", r#"
use units::{Real, Mock};
use units::internal::Inner;
fn call() {
    let r = Real::make();
    r.secret(); r.restricted(); r.live();
    let m = Mock::make(); m.run();
    let i = Inner::make(); i.leak();
}
fn hidden() { let x = Real::hidden(); x.live(); }
fn chain(r: Real) { r.next().live(); }
#[test] fn check() { let r = Real::make(); r.stub(); }
"#),
    ]).await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls && e.target_id.contains("crates/units/"))
        .map(|e| {
            (
                e.source_id.rsplit(':').next().unwrap(),
                e.target_id.rsplit(':').next().unwrap(),
            )
        })
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            ("call", "Real.live"),
            ("call", "Real.make"),
            ("check", "Real.make")
        ]
    );
}

#[tokio::test]
async fn cross_package_reexport_does_not_bypass_private_constructor() {
    let (_, graph) = analyze_files("reexport_ctor", &[
        ("crates/units/src/lib.rt", "pub mod api; pub use api::Unit;"),
        ("crates/units/src/api.rt", "pub struct Unit; impl Unit { fn new() -> Self { Unit } pub fn default() -> Self { Unit } pub fn live(&self) {} }"),
        ("crates/app/src/main.rt", "use units::Unit; fn call() { let x = Unit::new(); x.live(); } fn valid() { let x = Unit::default(); x.live(); }"),
    ]).await;
    assert!(!has_edge(&graph, RelationshipType::Calls, "call", "live"));
    assert!(has_edge(&graph, RelationshipType::Calls, "valid", "live"));
}

#[tokio::test]
async fn cross_package_conditional_exports() {
    let (_, graph) = analyze_files("conditional", &[
        ("crates/units/src/lib.rt", r#"
pub mod mocks;
#[cfg(all(unix, test))] pub fn helper() {}
#[cfg(any(test, unix))] pub fn live() {}
"#),
        ("crates/units/src/mocks.rt", "#![cfg(test)]\npub mod nested; pub fn first() {} pub fn second() {}"),
        ("crates/units/src/mocks/nested.rt", "pub fn third() {}"),
        ("crates/app/src/main.rt", "fn call() { units::helper(); units::live(); units::mocks::first(); units::mocks::second(); units::mocks::nested::third(); }"),
    ]).await;
    let calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| e.target_id.rsplit(':').next().unwrap())
        .collect();
    assert_eq!(calls, ["live"]);
}

#[tokio::test]
async fn cross_package_nested_test_conditions() {
    let (_, graph) = analyze_files(
        "nested_conditions",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
#[cfg(any(all(test, unix), all(test, windows)))] pub fn helper() {}
#[cfg(any(test, unix))] pub fn live() {}
#[cfg(all(unix, any(test, windows)))] pub fn mixed() {}
"#,
            ),
            (
                "crates/app/src/main.rt",
                "fn call() { units::helper(); units::live(); units::mixed(); }",
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| e.target_id.rsplit(':').next().unwrap())
        .collect();
    calls.sort();
    assert_eq!(calls, ["live", "mixed"]);
}

#[tokio::test]
async fn cross_package_trait_factories() {
    let (_, graph) = analyze_files(
        "trait_factories",
        &[
            (
                "crates/units/src/lib.rt",
                r#"
pub mod api;
pub use api::{Derived, Manual, Masked};
pub mod shadow;
pub struct Stub;
#[cfg(test)] impl Default for Stub { fn default() -> Self { Stub } }
impl Stub { pub fn live(&self) {} }
#[derive(Default)] pub struct Unit;
impl Unit { pub fn live(&self) {} }
pub struct Real;
impl Default for Real { fn default() -> Self { Real } }
impl Clone for Real { fn clone(&self) -> Self { Real } }
impl Real { pub fn make() -> Self { Real } pub fn live(&self) {} }
"#,
            ),
            (
                "crates/units/src/api.rt",
                r#"
#[derive(Default)] pub struct Derived;
impl Derived { pub fn live(&self) {} }
pub struct Manual;
impl Default for Manual { fn default() -> Self { Manual } }
impl Manual { pub fn live(&self) {} }
#[derive(Default)] pub struct Masked;
impl Masked { fn default() -> Self { Masked } pub fn live(&self) {} }
"#,
            ),
            (
                "crates/units/src/shadow.rt",
                r#"
trait Default { fn default() -> Self; }
pub struct Shadow;
impl Default for Shadow { fn default() -> Self { Shadow } }
impl Shadow { pub fn live(&self) {} }
"#,
            ),
            (
                "crates/app/src/main.rt",
                r#"
use units::{Unit, Real, Derived, Manual, Masked, Stub};
use units::shadow::Shadow;
fn masked() { let x = Masked::default(); x.live(); }
fn shadow() { let x = Shadow::default(); x.live(); }
fn stub() { let x = Stub::default(); x.live(); }
fn derived() { let x = Unit::default(); x.live(); }
fn manual() { let x = Real::default(); x.live(); }
fn exported_derive() { let x = Derived::default(); x.live(); }
fn exported_impl() { let x = Manual::default(); x.live(); }
fn cloned() { let r = Real::make(); r.clone().live(); }
"#,
            ),
        ],
    )
    .await;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .map(|e| {
            (
                e.source_id.rsplit(':').next().unwrap(),
                e.target_id.rsplit(':').next().unwrap(),
            )
        })
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            ("cloned", "Real.clone"),
            ("cloned", "Real.live"),
            ("cloned", "Real.make"),
            ("derived", "Unit.live"),
            ("exported_derive", "Derived.live"),
            ("exported_impl", "Manual.default"),
            ("exported_impl", "Manual.live"),
            ("manual", "Real.default"),
            ("manual", "Real.live"),
        ]
    );
}
