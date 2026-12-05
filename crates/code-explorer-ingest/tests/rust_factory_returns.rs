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
mod recall;
mod lifetime;
mod deferred;
"#;
const RECALL: &str = r#"
pub struct Local;
impl Local { pub fn new() -> Self { Local } pub fn ping(&self) -> Option<u8> { None } pub fn pong(&self) {} pub fn ok(&self) -> bool { true } }

// C1 : receveur typé, appelé dans la valeur d'un `if let`
pub fn c1_iflet_value(l: &Local) { if let Some(_x) = l.ping() {} }
// C2 : même receveur, dans le corps du `if let` qui le consulte
pub fn c2_iflet_body(l: &Local) { if let Some(_x) = l.ping() { l.pong(); } }
// C3 : `while let`
pub fn c3_whilelet(l: &Local) { while let Some(_x) = l.ping() { break; } }
// C4 : garde de `match`
fn wildcard_guard(l: &Local) { match () { _ if l.ok() => l.pong(), _ => {} } }
struct Binding { l: usize }
fn field_label(l: &Local, binding: Option<Binding>) {
    if let Some(Binding { l: _other }) = binding { l.pong(); }
}
pub fn c4_guard(l: &Local, o: u8) { match o { _n if l.ok() => l.pong(), _ => {} } }
// C5 : même code, dans un module de tests inline
#[cfg(test)]
mod tests {
    use super::Local;
    fn c5_inline_mod() { let l = Local::new(); l.pong(); }
}
// C6 : derive(Default)
#[derive(Default)]
pub struct Errs;
impl Errs { pub fn push(&mut self) {} }
pub fn c6_default() { let mut e = Errs::default(); e.push(); }
// C7 : async fn non attendue (faux positif)
pub struct Doc;
impl Doc { pub fn boxed(&self) {} }
pub async fn load() -> Doc { Doc }
pub trait Ext: Sized { fn boxed(self) {} }
impl<F: std::future::Future> Ext for F {}
pub fn c7_async() { load().boxed(); }
// C8 : témoin sans motif ni module
pub fn c8_control() { let l = Local::new(); l.pong(); }

trait Inspect { fn inspect(&self); }
impl Inspect for Local { fn inspect(&self) {} }
fn trait_method() { let x = Local::new(); x.inspect(); }
async fn awaited() { load().await.boxed(); }
async fn maybe_load() -> Option<Doc> { Some(Doc) }
async fn awaited_option() -> Option<()> { let d = maybe_load().await?; d.boxed(); Some(()) }
fn c12_shadow(l: &Local) { if let Some(l) = l.ping() { let _ = l; } else { l.pong(); } }

"#;
const LIFETIME: &str = r#"
pub struct Ctx<'a> { s: &'a str }
impl<'a> Ctx<'a> { pub fn new(s: &'a str) -> Ctx<'a> { Ctx { s } } pub fn default() -> Other { Other } pub fn enable(&mut self) {} }
use crate::product::Other;
pub fn other_constructor() { let mut c = Ctx::default(); c.enable(); }
pub fn c10_lifetime_impl() { let mut c = Ctx::new("x"); c.enable(); }
// C11 : motif `if let` qui lie un AUTRE nom ; seul l'appel consulté contient le receveur
pub struct W; impl W { pub fn get(&self) -> Option<u8> { None } }
pub fn c11_param(w: &W) { if let Some(v) = w.get() {} }

"#;
const DEFERRED: &str = r#"
struct Document;
impl Document {
    async fn new() -> Self { Document }
    fn finish(&self) {}
}
use crate::product::FutureExt;
mod child {
    use super::{Document, FutureExt};
    pub fn nested_pending() { let d = Document::new(); d.finish(); }
}
fn pending() { let d = Document::new(); d.finish(); }
async fn ready() { let d = Document::new().await; d.finish(); }
"#;
const PRODUCT: &str = r#"
pub trait FutureExt { fn finish(&self) {} }
impl<F: std::future::Future> FutureExt for F {}
pub struct HaystackBuilder;
impl HaystackBuilder { pub fn build_from_result(&self, _: usize) {} pub fn build(&self) {} }
#[derive(Clone)]
pub struct SearchWorker;
impl SearchWorker { pub fn search_path(&self, _: usize) {} pub fn is_some(&self) {} }
pub struct Other;
impl Other { pub fn enable(&mut self) {} }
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
        "[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(src.join("lib.rs"), SOURCE).unwrap();
    std::fs::write(src.join("product.rs"), PRODUCT).unwrap();
    std::fs::write(src.join("deferred.rs"), DEFERRED).unwrap();
    std::fs::write(src.join("recall.rs"), RECALL).unwrap();
    std::fs::write(src.join("lifetime.rs"), LIFETIME).unwrap();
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
            "lib.rs:local",
            vec![
                "lib.rs:Args.haystack_builder",
                "product.rs:HaystackBuilder.build_from_result",
            ],
        ),
        (
            "lib.rs:run",
            vec![
                "lib.rs:Args.search_worker",
                "product.rs:SearchWorker.search_path",
            ],
        ),
        (
            "lib.rs:chain",
            vec!["product.rs:Parser.new", "product.rs:Parser.parse"],
        ),
        (
            "lib.rs:copied",
            vec!["lib.rs:optional", "product.rs:SearchWorker.search_path"],
        ),
        (
            "lib.rs:printer",
            vec!["lib.rs:Args.path_printer_builder", "lib.rs:Printer.build"],
        ),
        (
            "lib.rs:different",
            vec!["lib.rs:Impostor.new", "product.rs:Parser.parse"],
        ),
        (
            "recall.rs:trait_method",
            vec!["recall.rs:Local.new", "recall.rs:Local.inspect"],
        ),
        ("recall.rs:c1_iflet_value", vec!["recall.rs:Local.ping"]),
        (
            "recall.rs:c2_iflet_body",
            vec!["recall.rs:Local.ping", "recall.rs:Local.pong"],
        ),
        (
            "recall.rs:wildcard_guard",
            vec!["recall.rs:Local.ok", "recall.rs:Local.pong"],
        ),
        ("recall.rs:field_label", vec!["recall.rs:Local.pong"]),
        ("recall.rs:c3_whilelet", vec!["recall.rs:Local.ping"]),
        (
            "recall.rs:c4_guard",
            vec!["recall.rs:Local.ok", "recall.rs:Local.pong"],
        ),
        (
            "recall.rs:c5_inline_mod",
            vec!["recall.rs:Local.new", "recall.rs:Local.pong"],
        ),
        ("recall.rs:c6_default", vec!["recall.rs:Errs.push"]),
        ("recall.rs:c7_async", vec!["recall.rs:load"]),
        (
            "recall.rs:awaited_option",
            vec!["recall.rs:maybe_load", "recall.rs:Doc.boxed"],
        ),
        (
            "recall.rs:c8_control",
            vec!["recall.rs:Local.new", "recall.rs:Local.pong"],
        ),
        (
            "recall.rs:awaited",
            vec!["recall.rs:load", "recall.rs:Doc.boxed"],
        ),
        (
            "lifetime.rs:c10_lifetime_impl",
            vec!["lifetime.rs:Ctx.new", "lifetime.rs:Ctx.enable"],
        ),
        (
            "lifetime.rs:other_constructor",
            vec!["lifetime.rs:Ctx.default"],
        ),
        ("lifetime.rs:c11_param", vec!["lifetime.rs:W.get"]),
        (
            "recall.rs:c12_shadow",
            vec!["recall.rs:Local.ping", "recall.rs:Local.pong"],
        ),
        (
            "deferred.rs:nested_pending",
            vec!["deferred.rs:Document.new"],
        ),
        ("deferred.rs:pending", vec!["deferred.rs:Document.new"]),
        (
            "deferred.rs:ready",
            vec!["deferred.rs:Document.new", "deferred.rs:Document.finish"],
        ),
        ("lib.rs:shadow", vec!["lib.rs:Args.haystack_builder"]),
        ("lib.rs:untried", vec!["lib.rs:optional"]),
        ("lib.rs:candidates", vec!["lib.rs:dual"]),
        ("lib.rs:ambiguous", vec!["lib.rs:ambiguous_factory"]),
        ("lib.rs:unknown", vec!["lib.rs:generic"]),
    ] {
        let source = format!("Function:src/{caller}");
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
