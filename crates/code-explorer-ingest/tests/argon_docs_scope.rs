use code_explorer_core::graph::RelationshipType;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

#[tokio::test]
async fn inline_test_attributes_do_not_form_architecture_or_business_flows() {
    let root = std::env::temp_dir().join(format!(
        "ce-argon-scope-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    std::fs::create_dir_all(root.join("src")).unwrap();
    let _cleanup = Cleanup(root.clone());
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
pub fn public_entry() { step_one(); test_connection(); }
fn test_connection() {}
fn step_one() { step_two(); }
fn step_two() { step_three(); }
fn step_three() {}
#[test]
fn smoke_case() { step_one(); }
#[cfg(test)]
mod checks { fn helper_case() { super::step_one(); } }
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/Suite.cs"),
        r#"
[TestClass]
public class Suite {
    [TestMethod] public void Smoke() { One(); }
    private void One() { Two(); }
    private void Two() { Three(); }
    private void Three() {}
}
"#,
    )
    .unwrap();
    let graph = run_pipeline(
        &root,
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph;
    for name in ["smoke_case", "helper_case", "Smoke", "One", "Two", "Three"] {
        let node = graph
            .iter_nodes()
            .find(|n| n.properties.name == name)
            .expect(name);
        assert_eq!(
            serde_json::to_value(&node.properties).unwrap()["isTest"],
            true,
            "missing AST test marker for {name}"
        );
        assert!(
            !graph.iter_relationships().any(|r| r.source_id == node.id
                && matches!(
                    r.rel_type,
                    RelationshipType::MemberOf | RelationshipType::StepInProcess
                )),
            "test {name} entered architecture/business flows"
        );
    }
    let entry = graph
        .iter_nodes()
        .find(|n| n.properties.name == "public_entry")
        .unwrap();
    let diagnostic = graph
        .iter_nodes()
        .find(|n| n.properties.name == "test_connection")
        .unwrap();
    assert!(
        graph.iter_relationships().any(|r| r.source_id == entry.id
            && r.target_id == diagnostic.id
            && r.rel_type == RelationshipType::Calls),
        "a production diagnostic name is not test evidence"
    );
    assert!(
        graph
            .iter_relationships()
            .any(|r| r.source_id == entry.id && r.rel_type == RelationshipType::StepInProcess),
        "production entry points must remain"
    );
}
