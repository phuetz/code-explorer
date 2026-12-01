use code_explorer_core::graph::{KnowledgeGraph, RelationshipType};
use code_explorer_core::symbol::selection::select_symbol;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

async fn fixture() -> KnowledgeGraph {
    run_pipeline(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/graph_precision"),
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph
}
fn id(g: &KnowledgeGraph, name: &str) -> String {
    select_symbol(g, name, None).unwrap().unwrap().id.clone()
}
fn calls(g: &KnowledgeGraph, from: &str, to: &str) -> bool {
    let (from, to) = (id(g, from), id(g, to));
    g.iter_relationships()
        .any(|r| r.source_id == from && r.target_id == to && r.rel_type == RelationshipType::Calls)
}
#[tokio::test]
async fn python_members_require_receiver_evidence() {
    let g = fixture().await;
    assert!(calls(&g, "Jar.copy", "Jar.update"));
    assert!(calls(&g, "Jar.update", "Jar.set_cookie"));
    assert!(
        !calls(&g, "ordinary_updates", "Jar.update"),
        "dict and unresolved external receivers are not Jar"
    );
    assert!(!calls(&g, "Jar.update", "Jar.update"));
}
#[tokio::test]
async fn python_typing_guards_preserve_dependencies_and_runtime_cycles() {
    use code_explorer_ingest::phases::architecture::detect_circular_dependencies;
    use std::fs;

    let guard =
        "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from .adapters import Adapter\n";
    let cases = [
        ("standard import", guard.to_owned(), false),
        (
            "qualified guard",
            "import typing\nif typing.TYPE_CHECKING:\n    from .adapters import Adapter\n"
                .to_owned(),
            false,
        ),
        (
            "runtime import as well",
            format!("from .adapters import Adapter\n{guard}"),
            true,
        ),
        (
            "reassigned flag",
            guard.replace(
                "if TYPE_CHECKING:",
                "TYPE_CHECKING = True\nif TYPE_CHECKING:",
            ),
            true,
        ),
        (
            "else branch",
            guard.replace("if TYPE_CHECKING:", "if TYPE_CHECKING:\n    pass\nelse:"),
            true,
        ),
    ];
    for (name, model, cycle) in cases {
        let repo = tempfile::tempdir().unwrap();
        let pkg = repo.path().join("pkg");
        fs::create_dir(&pkg).unwrap();
        fs::write(pkg.join("__init__.py"), "").unwrap();
        fs::write(
            pkg.join("models.py"),
            format!("{model}\nclass Model:\n    pass\n"),
        )
        .unwrap();
        fs::write(
            pkg.join("adapters.py"),
            "from .models import Model\nclass Adapter:\n    pass\n",
        )
        .unwrap();
        let result = run_pipeline(
            repo.path(),
            None,
            PipelineOptions {
                skip_git: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let graph = result.graph;
        let edge = graph
            .iter_relationships()
            .find(|edge| {
                edge.rel_type == RelationshipType::Imports
                    && edge.source_id == "File:pkg/models.py"
                    && edge.target_id == "File:pkg/adapters.py"
            })
            .unwrap_or_else(|| panic!(" missing import edge for {name}"));
        assert_eq!(edge.reason == "type_only", !cycle, "{name}");
        assert_eq!(
            !detect_circular_dependencies(&graph).is_empty(),
            cycle,
            "{name}"
        );
    }
}

#[tokio::test]
async fn inherited_calls_use_file_namespace_and_generic_return_types() {
    let g = fixture().await;
    assert!(calls(&g, "Endpoint.Handle", "Message.CorrelationId"));
    assert!(calls(&g, "Endpoint.Handle", "Item.UpdateType"));
    assert!(calls(&g, "Endpoint.Handle", "IService.Add"));
    assert!(calls(&g, "Endpoint.ConcreteTest", "Service.Add"));
    assert!(!calls(&g, "Endpoint.ConcreteTest", "IService.Add"));
}

#[tokio::test]
async fn zero_incoming_is_unknown_and_reanalysis_clears_stale_dead_flags() {
    use code_explorer_core::graph::{GraphNode, GraphRelationship, NodeLabel, NodeProperties};
    use code_explorer_ingest::phases::dead_code::mark_dead_code;
    let mut g = KnowledgeGraph::new();
    g.add_node(GraphNode {
        id: "f".into(),
        label: NodeLabel::Function,
        properties: NodeProperties {
            name: "public_api".into(),
            file_path: "src/api.py".into(),
            is_dead_candidate: Some(true),
            ..Default::default()
        },
    });
    mark_dead_code(&mut g);
    assert_ne!(
        g.get_node("f").unwrap().properties.is_dead_candidate,
        Some(true),
        "zero incoming edges cannot prove dead code"
    );
    let p = serde_json::to_value(&g.get_node("f").unwrap().properties).unwrap();
    assert_eq!(p["livenessStatus"], "unknown");
    g.add_node(GraphNode {
        id: "caller".into(),
        label: NodeLabel::Function,
        properties: NodeProperties::default(),
    });
    g.add_relationship(GraphRelationship {
        id: "call".into(),
        source_id: "caller".into(),
        target_id: "f".into(),
        rel_type: RelationshipType::Calls,
        confidence: 0.9,
        reason: "typed receiver at api.py:1".into(),
        step: None,
    });
    mark_dead_code(&mut g);
    let p = serde_json::to_value(&g.get_node("f").unwrap().properties).unwrap();
    assert_eq!(p["livenessStatus"], "referenced");
    assert!(p["livenessReason"].as_str().unwrap().contains("call"));
}

#[tokio::test]
async fn python_builtin_set_is_not_an_implicit_bound_method() {
    let g = fixture().await;
    assert!(
        !calls(&g, "builtin_sets", "BuiltinHomonym.set"),
        "a bare builtin call cannot invoke an instance method without a receiver"
    );
}

#[tokio::test]
async fn python_package_reexports_follow_aliases_without_global_homonyms() {
    let g = fixture().await;
    let helper = "pyexports/helpers.py:url_for";
    for caller in ["via_package", "via_alias", "via_dotted_module", "via_named"] {
        assert!(
            calls(&g, caller, helper),
            "{caller} must follow the explicit import/reexport chain"
        );
        assert!(!calls(&g, caller, "pyother/__init__.py:url_for"));
    }
    assert!(calls(&g, "via_other", "pyother/__init__.py:url_for"));
    for caller in [
        "shadow_parameter",
        "shadow_assignment",
        "no_global_fallback",
        "cyclic_missing",
    ] {
        assert!(
            !calls(&g, caller, helper),
            "{caller} must not resolve through a global homonym"
        );
    }
}

#[tokio::test]
async fn go_package_documentation_explains_generic_conversion_methods() {
    let g = fixture().await;
    let node = g.get_node(&id(&g, "Converter.Convert")).unwrap();
    let desc = node.properties.description.as_deref().unwrap();
    assert!(desc.contains("Package documentation: // Package goldmark converts Markdown to HTML."));
    assert!(!desc.contains("Copyright"));
}

#[tokio::test]
async fn python_nested_homonymous_class_does_not_borrow_sibling_method() {
    let g = fixture().await;
    assert!(!calls(&g, "band_admin_without_form", "BandAdmin.get_form"));
}

#[tokio::test]
async fn python_callable_attribute_alias_requires_assignment_evidence() {
    let g = fixture().await;
    let has_alias = |caller: &str| {
        let source = id(&g, caller);
        g.iter_relationships().any(|r| {
            r.source_id == source
                && r.target_id == "Property:cookies.py:factory"
                && r.rel_type == RelationshipType::Calls
        })
    };
    assert!(has_alias("AliasOwner.call_factory"));
    assert!(!has_alias("AliasOwner.reassigned_factory"));
    assert!(!has_alias("AliasOwner.parameter_factory"));
}
