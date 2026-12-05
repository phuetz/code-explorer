use code_explorer_core::graph::RelationshipType;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::collections::BTreeSet;

const SOURCE: &str = r#"
mod product;
use product::{HaystackBuilder, SearchWorker, Parser};
struct Args;
impl Args {
    fn haystack_builder(&self) -> HaystackBuilder { HaystackBuilder }
    fn search_worker(&self, _: usize) -> Result<SearchWorker, ()> { Ok(SearchWorker) }
    fn path_printer_builder(&self) -> Printer { Printer }
}
struct Printer;
impl Printer { fn build(&self) {} }
fn optional() -> Option<SearchWorker> { Some(SearchWorker) }
fn local(args: &Args) { let b = args.haystack_builder(); b.build_from_result(1); }
fn run(args: &Args) -> Result<(), ()> {
    let w = args.search_worker(1)?;
    w.search_path(1);
    Ok(())
}
fn chain() { Parser::new().parse(1); }
fn untried() { let _ = optional().is_some(); }
#[cfg(unix)]
fn dual() -> Printer { Printer }
#[cfg(not(unix))]
fn dual() -> HaystackBuilder { HaystackBuilder }
fn candidates() { dual().build(); }
fn copied() -> Option<()> { let w = optional()?.clone(); w.search_path(1); Some(()) }
fn printer(args: &Args) { args.path_printer_builder().build(); }
trait Build { fn build(&self); }
fn generic<T>(x: T) -> T { x }
fn unknown<T: Build>(x: T) { let b = generic(x); b.build(); }
fn shadow(args: &Args, other: Printer) {
    let b = args.haystack_builder();
    let (b,) = (other,);
    b.build();
}
struct Impostor;
impl Impostor { fn new() -> Parser { Parser } fn parse(&self, _: usize) {} }
fn different() { Impostor::new().parse(1); }
mod left { pub struct Twin; impl Twin { pub fn visit(&self) {} } }
mod right { pub struct Twin; impl Twin { pub fn visit(&self) {} } }
#[cfg(unix)]
use left::Twin;
#[cfg(not(unix))]
use right::Twin;
fn ambiguous_factory() -> Twin { unreachable!() }
fn ambiguous() { ambiguous_factory().visit(); }
"#;
const PRODUCT: &str = r#"
pub struct HaystackBuilder;
impl HaystackBuilder { pub fn build_from_result(&self, _: usize) {} pub fn build(&self) {} }
#[derive(Clone)]
pub struct SearchWorker;
impl SearchWorker { pub fn search_path(&self, _: usize) {} pub fn is_some(&self) {} }
pub struct Parser;
impl Parser {
    pub fn new() -> Self { Self }
    pub fn parse(&self, _: usize) {}
}
"#;

#[tokio::test]
async fn factory_receivers_have_exact_call_targets() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    std::fs::write(src.join("lib.rs"), SOURCE).unwrap();
    std::fs::write(src.join("product.rs"), PRODUCT).unwrap();
    let graph = run_pipeline(
        dir.path(),
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph;
    let mut differences = Vec::new();
    for (caller, expected) in [
        (
            "local",
            vec![
                "lib.rs:Args.haystack_builder",
                "product.rs:HaystackBuilder.build_from_result",
            ],
        ),
        (
            "run",
            vec![
                "lib.rs:Args.search_worker",
                "product.rs:SearchWorker.search_path",
            ],
        ),
        (
            "chain",
            vec!["product.rs:Parser.new", "product.rs:Parser.parse"],
        ),
        (
            "copied",
            vec!["lib.rs:optional", "product.rs:SearchWorker.search_path"],
        ),
        (
            "printer",
            vec!["lib.rs:Args.path_printer_builder", "lib.rs:Printer.build"],
        ),
        (
            "different",
            vec!["lib.rs:Impostor.new", "product.rs:Parser.parse"],
        ),
        ("shadow", vec!["lib.rs:Args.haystack_builder"]),
        ("untried", vec!["lib.rs:optional"]),
        ("candidates", vec!["lib.rs:dual"]),
        ("ambiguous", vec!["lib.rs:ambiguous_factory"]),
        ("unknown", vec!["lib.rs:generic"]),
    ] {
        let source = format!("Function:src/lib.rs:{caller}");
        let actual: BTreeSet<_> = graph
            .iter_relationships()
            .filter(|e| e.source_id == source && e.rel_type == RelationshipType::Calls)
            .map(|e| {
                e.target_id
                    .as_str()
                    .strip_prefix("Function:src/")
                    .unwrap_or(&e.target_id)
            })
            .collect();
        let expected = expected.into_iter().collect();
        if actual != expected {
            differences.push(format!(
                "{caller}: actual {actual:?}, expected {expected:?}"
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
