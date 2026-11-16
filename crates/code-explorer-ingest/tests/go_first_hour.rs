use code_explorer_core::graph::{types::RelationshipType, KnowledgeGraph};
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::{fs, path::PathBuf};

async fn fixture() -> (PathBuf, KnowledgeGraph) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ce-go-qualified-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(dir.join("paths")).unwrap();
    fs::create_dir_all(dir.join("other")).unwrap();
    fs::write(dir.join("go.mod"), "module example.org/demo\n\ngo 1.22\n").unwrap();
    fs::write(
        dir.join("main.go"),
        r#"package transform
import (
    "errors"
    fail "errors"
    route "example.org/demo/paths"
    "example.org/demo/other"
)
type Namespace struct {}
type Highlighter interface { Highlight(string) string }
func New() *Namespace { return &Namespace{} }
func (n *Namespace) Highlight(h Highlighter) string {
    _ = errors.New("bad")
    _ = fail.New("bad alias")
    return h.Highlight("code")
}
func Qualified() { route.AddLeadingSlash("x"); other.New() }
func (n *Namespace) Recur() { n.Recur() }
func Recurse() { Recurse() }
type Other struct {}
func (o *Other) Only() {}
func Unknown(x interface{ Only() }) { x.Only() }
func Shadow(route interface{ AddLeadingSlash(string) string }) { route.AddLeadingSlash("x") }
type Router interface { AddLeadingSlash(string) string }
func Loop(items []Router) {
    for _, route := range items { route.AddLeadingSlash("shadowed value") }
}
func RangeKey(items map[Router]int) {
    for route := range items { route.AddLeadingSlash("shadowed key") }
}
func AfterLoop(items []Router) {
    for _, route := range items { _ = route }
    route.AddLeadingSlash("package visible after loop")
}
func RangeExpression() {
    for _, route := range route.Routes() { _ = route }
}
func RangeAssigned(items []Router, route Router) {
    for _, route = range items { route.AddLeadingSlash("existing parameter") }
}
"#,
    )
    .unwrap();
    fs::write(
        dir.join("init.go"),
        "package transform\nfunc Init() { New() }\n",
    )
    .unwrap();
    fs::write(
        dir.join("more.go"),
        r#"package transform
import route "example.org/demo/paths"
func RangeCall(items []Router) {
    for _, route := range items { route.AddLeadingSlash("another file") }
}
"#,
    )
    .unwrap();
    fs::write(
        dir.join("paths/paths.go"),
        "package paths\nfunc AddLeadingSlash(s string) string { return s }\nfunc Routes() []any { return nil }\n",
    )
    .unwrap();
    fs::write(dir.join("other/other.go"), "package other\nfunc New() {}\n").unwrap();
    let result = run_pipeline(
        &dir,
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    (dir, result.graph)
}

#[tokio::test]
async fn go_first_hour_qualified_calls() {
    let (dir, graph) = fixture().await;
    let calls: Vec<_> = graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::Calls)
        .collect();
    let local_new: Vec<_> = calls
        .iter()
        .filter(|r| r.target_id == "Function:main.go:New")
        .collect();
    assert_eq!(
        local_new.len(),
        1,
        "only Init calls local New: {local_new:?}"
    );
    assert_eq!(local_new[0].source_id, "Function:init.go:Init");
    assert!(
        calls
            .iter()
            .all(|r| !(r.source_id == "Method:main.go:Highlight" && r.target_id == r.source_id)),
        "interface dispatch is not self recursion"
    );
    for (source, target) in [
        (
            "Function:main.go:Qualified",
            "Function:paths/paths.go:AddLeadingSlash",
        ),
        ("Function:main.go:Qualified", "Function:other/other.go:New"),
        ("Function:main.go:Recurse", "Function:main.go:Recurse"),
        ("Method:main.go:Recur", "Method:main.go:Recur"),
    ] {
        assert!(
            calls
                .iter()
                .any(|r| r.source_id == source && r.target_id == target),
            "missing {source} -> {target}"
        );
    }
    let hint = calls
        .iter()
        .find(|r| r.source_id == "Function:main.go:Unknown" && r.target_id == "Method:main.go:Only")
        .expect("keep unique untyped candidate as a hint");
    assert!(hint.confidence <= 0.35 && hint.reason.contains("untyped"));
    assert!(
        !calls
            .iter()
            .any(|r| r.source_id == "Function:main.go:Shadow"
                && r.target_id == "Function:paths/paths.go:AddLeadingSlash"),
        "a parameter shadows a package alias"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn go_range_shadowing_respects_loop_scope() {
    let (dir, graph) = fixture().await;
    let calls: Vec<_> = graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::Calls)
        .collect();
    for caller in [
        "Function:main.go:Loop",
        "Function:main.go:RangeKey",
        "Function:more.go:RangeCall",
        "Function:main.go:RangeAssigned",
    ] {
        assert!(
            !calls.iter().any(|r| r.source_id == caller
                && r.target_id == "Function:paths/paths.go:AddLeadingSlash"),
            "range binding shadows imported package: {caller}"
        );
    }
    for (caller, target) in [
        (
            "Function:main.go:AfterLoop",
            "Function:paths/paths.go:AddLeadingSlash",
        ),
        (
            "Function:main.go:RangeExpression",
            "Function:paths/paths.go:Routes",
        ),
    ] {
        let edge = calls.iter().find(|r| r.source_id == caller && r.target_id == target).unwrap_or_else(|| panic!("package must remain visible outside the range variable scope: {caller} -> {target}"));
        assert_eq!(edge.confidence, 0.95);
        assert!(edge.reason.contains("go-qualified-package"));
    }
    fs::remove_dir_all(dir).unwrap();
}
