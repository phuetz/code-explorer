use code_explorer_core::graph::types::RelationshipType;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::fs;

#[tokio::test]
async fn static_calls_in_the_same_package_and_unnamed_package() {
    let temp = tempfile::tempdir().unwrap();
    for (path, content) in [
        ("src/demo/Calc.java", "package demo; public class Calc { public static int computeTotal(int n) { return n; } }"),
        ("src/demo/App.java", "package demo; public class App { public int buildInvoice() { return Calc.computeTotal(1); } }"),
        ("loose/Calc.java", "public class Calc { public static int compute_total(int n) { return n; } }"),
        ("loose/App.java", "public class App { public int buildLoose() { return Calc.compute_total(1); } }"),
        ("other/Calc.java", "package other; public class Calc { public static int computeTotal(int n) { return n; } }"),
    ] {
        let path = temp.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let graph = run_pipeline(
        temp.path(),
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph;
    for (source, target) in [
        (
            "Method:src/demo/App.java:buildInvoice",
            "Method:src/demo/Calc.java:computeTotal",
        ),
        (
            "Method:loose/App.java:buildLoose",
            "Method:loose/Calc.java:compute_total",
        ),
    ] {
        assert!(
            graph
                .iter_relationships()
                .any(|r| r.rel_type == RelationshipType::Calls
                    && r.source_id == source
                    && r.target_id == target),
            "missing {source} -> {target}"
        );
    }
    assert!(!graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:src/demo/App.java:buildInvoice"
            && r.target_id == "Method:other/Calc.java:computeTotal"));
}
