use code_explorer_core::graph::{KnowledgeGraph, RelationshipType};
use code_explorer_core::impact::analyze_impact;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::path::Path;

async fn fixture() -> KnowledgeGraph {
    run_pipeline(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/csharp_interfaces"),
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
fn method(graph: &KnowledgeGraph, owner: &str, name: &str) -> String {
    graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::HasMethod)
        .find(|r| {
            graph
                .get_node(&r.source_id)
                .is_some_and(|n| n.properties.name == owner)
                && graph
                    .get_node(&r.target_id)
                    .is_some_and(|n| n.properties.name == name)
        })
        .unwrap_or_else(|| panic!("missing {owner}.{name}"))
        .target_id
        .clone()
}
fn edge(graph: &KnowledgeGraph, src: &str, dst: &str, ty: RelationshipType) -> bool {
    graph
        .iter_relationships()
        .any(|r| r.source_id == src && r.target_id == dst && r.rel_type == ty)
}
#[tokio::test]
async fn csharp_interface_receivers_call_the_contract() {
    let g = fixture().await;
    let contract = method(&g, "ICaseService", "ModifyCase");
    for caller in [
        "Edit",
        "ViaProperty",
        "ViaParameter",
        "ViaLocal",
        "ViaConditional",
    ] {
        assert!(
            edge(
                &g,
                &method(&g, "CasesController", caller),
                &contract,
                RelationshipType::Calls
            ),
            "{caller} must CALL ICaseService.ModifyCase"
        );
    }
}
#[tokio::test]
async fn csharp_interface_dispatch_reaches_controller_upstream() {
    let g = fixture().await;
    let contract = method(&g, "ICaseService", "ModifyCase");
    let implementation = method(&g, "CaseService", "ModifyCase");
    assert!(
        edge(&g, &implementation, &contract, RelationshipType::Implements),
        "CaseService.ModifyCase must IMPLEMENT ICaseService.ModifyCase"
    );
    assert_ne!(
        g.get_node(&implementation)
            .unwrap()
            .properties
            .is_dead_candidate,
        Some(true),
        "a called contract's implementation must not be marked dead"
    );
    let impact = analyze_impact(&g, &implementation, 5).unwrap();
    assert!(
        impact
            .upstream
            .nodes
            .iter()
            .any(|n| n.id == method(&g, "CasesController", "Edit")),
        "upstream on the implementation must reach the controller action"
    );
}
#[tokio::test]
async fn csharp_internal_calls_resolve_to_the_owner() {
    let g = fixture().await;
    let caller = method(&g, "CaseService", "ModifyCase");
    for name in ["ValidateCase", "SaveCase"] {
        assert!(
            edge(
                &g,
                &caller,
                &method(&g, "CaseService", name),
                RelationshipType::Calls
            ),
            "ModifyCase must CALL {name}"
        );
    }
}
#[tokio::test]
async fn csharp_generic_interface_dispatch() {
    let g = fixture().await;
    let contract = method(&g, "IStore", "Find");
    assert!(
        edge(
            &g,
            &method(&g, "CasesController", "Read"),
            &contract,
            RelationshipType::Calls
        ),
        "Read must CALL IStore<string>.Find"
    );
    assert!(edge(
        &g,
        &method(&g, "CaseStore", "Find"),
        &contract,
        RelationshipType::Implements
    ));
}

#[tokio::test]
async fn csharp_same_file_owners_shadowing_and_explicit_this() {
    let g = fixture().await;
    let left = method(&g, "ILeft", "Execute");
    let right = method(&g, "IRight", "Execute");
    assert_ne!(
        left, right,
        "same-name members in one file must remain distinct"
    );
    let dispatch = method(&g, "OwnershipProbe", "Dispatch");
    assert!(edge(&g, &dispatch, &right, RelationshipType::Calls));
    assert!(!edge(&g, &dispatch, &left, RelationshipType::Calls));
    let shadow = method(&g, "OwnershipProbe", "Shadow");
    assert!(edge(&g, &shadow, &left, RelationshipType::Calls));
    assert!(edge(&g, &shadow, &right, RelationshipType::Calls));
    assert!(edge(
        &g,
        &method(&g, "LeftWorker", "Execute"),
        &left,
        RelationshipType::Implements
    ));
    assert!(edge(
        &g,
        &method(&g, "RightWorker", "Execute"),
        &right,
        RelationshipType::Implements
    ));
}
#[tokio::test]
async fn csharp_generic_parameter_substitution_and_ambiguous_overloads() {
    let g = fixture().await;
    let contract = method(&g, "IPayload", "Put");
    assert!(edge(
        &g,
        &method(&g, "PayloadProbe", "Write"),
        &contract,
        RelationshipType::Calls
    ));
    assert!(edge(
        &g,
        &method(&g, "PayloadStore", "Put"),
        &contract,
        RelationshipType::Implements
    ));
    let overloads: Vec<_> = g
        .iter_nodes()
        .filter(|n| n.properties.name == "Run")
        .collect();
    assert_eq!(overloads.len(), 2, "overload identities must not collapse");
    let caller = method(&g, "OverloadProbe", "Invoke");
    let integer = overloads.iter().find(|n| n.id.ends_with("(int)")).unwrap();
    let string = overloads
        .iter()
        .find(|n| n.id.ends_with("(string)"))
        .unwrap();
    assert!(edge(&g, &caller, &integer.id, RelationshipType::Calls));
    assert!(!edge(&g, &caller, &string.id, RelationshipType::Calls));
}

#[tokio::test]
async fn csharp_optional_and_explicit_implementation() {
    let g = fixture().await;
    let contract = method(&g, "IOptional", "Accept");
    assert!(edge(
        &g,
        &method(&g, "OptionalProbe", "InvokeOptional"),
        &contract,
        RelationshipType::Calls
    ));
    assert!(edge(
        &g,
        &method(&g, "OptionalWorker", "Accept"),
        &contract,
        RelationshipType::Implements
    ));
    assert!(edge(
        &g,
        &method(&g, "ExplicitWorker", "Execute"),
        &method(&g, "IExplicit", "Execute"),
        RelationshipType::Implements
    ));
    let no_guess = method(&g, "WrongNamespaceProbe", "NoGuess");
    assert!(!g
        .iter_relationships()
        .any(|r| r.source_id == no_guess && r.rel_type == RelationshipType::Calls));
    let downstream = analyze_impact(&g, &contract, 5).unwrap();
    assert!(downstream
        .downstream
        .nodes
        .iter()
        .any(|n| n.id == method(&g, "OptionalWorker", "Accept")));
}

fn members_named(graph: &KnowledgeGraph, owner: &str, name: &str) -> Vec<String> {
    graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::HasMethod)
        .filter(|r| {
            graph
                .get_node(&r.source_id)
                .is_some_and(|n| n.properties.name == owner)
                && graph
                    .get_node(&r.target_id)
                    .is_some_and(|n| n.properties.name == name)
        })
        .map(|r| r.target_id.clone())
        .collect()
}
#[tokio::test]
async fn review_generic_and_non_generic_types_remain_distinct() {
    let g = fixture().await;
    for name in ["IClientManager", "ClientManager"] {
        let nodes: Vec<_> = g
            .iter_nodes()
            .filter(|n| {
                n.properties.name == name
                    && matches!(
                        n.label,
                        code_explorer_core::graph::NodeLabel::Class
                            | code_explorer_core::graph::NodeLabel::Interface
                    )
            })
            .collect();
        assert_eq!(
            nodes.len(),
            2,
            "generic arity must distinguish {name} nodes"
        );
        assert_ne!(nodes[0].id, nodes[1].id);
    }
    let contracts = members_named(&g, "IClientManager", "GetAllClients");
    assert_eq!(contracts.len(), 1);
    let contract = &contracts[0];
    for caller in ["Invoke", "Inherited"] {
        assert!(
            edge(
                &g,
                &method(&g, "ClientController", caller),
                contract,
                RelationshipType::Calls
            ),
            "{caller} must retain its call to the non-generic contract"
        );
    }
    assert!(edge(
        &g,
        &method(&g, "ClientController", "Notify"),
        &method(&g, "IClientManager", "GetAllByUserId"),
        RelationshipType::Calls
    ));
    assert!(edge(
        &g,
        &method(&g, "ClientController", "Typed"),
        &method(&g, "IClientManager", "GetTyped"),
        RelationshipType::Calls
    ));
    let implementations = members_named(&g, "ClientManager", "GetAllClients");
    assert_eq!(implementations.len(), 2);
    for implementation in implementations {
        assert!(edge(
            &g,
            &implementation,
            contract,
            RelationshipType::Implements
        ));
        let impact = analyze_impact(&g, &implementation, 5).unwrap();
        assert!(impact
            .upstream
            .nodes
            .iter()
            .any(|n| n.id == method(&g, "ClientController", "Invoke")));
    }
}
#[tokio::test]
async fn review_same_arity_overloads_retain_callers() {
    let g = fixture().await;
    let contracts = members_named(&g, "IPriceService", "Price");
    assert_eq!(contracts.len(), 2);
    let integer = contracts.iter().find(|id| id.ends_with("(int)")).unwrap();
    let string = contracts
        .iter()
        .find(|id| id.ends_with("(string)"))
        .unwrap();
    let number = method(&g, "PriceController", "Number");
    let text = method(&g, "PriceController", "Text");
    assert!(
        edge(&g, &number, integer, RelationshipType::Calls),
        "integer literal must select Price(int)"
    );
    assert!(!edge(&g, &number, string, RelationshipType::Calls));
    assert!(
        edge(&g, &text, string, RelationshipType::Calls),
        "typed parameter must select Price(string)"
    );
    assert!(!edge(&g, &text, integer, RelationshipType::Calls));
    let shadow = method(&g, "PriceController", "Shadow");
    assert!(edge(&g, &shadow, integer, RelationshipType::Calls));
    assert!(!edge(&g, &shadow, string, RelationshipType::Calls));
    let uncertain = method(&g, "PriceController", "Uncertain");
    for contract in contracts {
        let rel = g
            .iter_relationships()
            .find(|r| {
                r.source_id == uncertain
                    && r.target_id == contract
                    && r.rel_type == RelationshipType::Calls
            })
            .expect("unknown argument must preserve possible contract targets");
        assert!(rel.confidence < 0.9);
        assert!(rel.reason.contains("overload-candidate"));
    }
}

#[tokio::test]
async fn review_generic_method_overloads_use_explicit_type_arguments() {
    let g = fixture().await;
    let methods = members_named(&g, "IFormatter", "Format");
    let generic = methods.iter().find(|id| id.contains("Format<T>")).unwrap();
    let concrete = methods
        .iter()
        .find(|id| id.ends_with("Format(string)"))
        .unwrap();
    let explicit = method(&g, "FormatController", "Explicit");
    assert!(edge(&g, &explicit, generic, RelationshipType::Calls));
    assert!(!edge(&g, &explicit, concrete, RelationshipType::Calls));
    let ordinary = method(&g, "FormatController", "Concrete");
    assert!(edge(&g, &ordinary, concrete, RelationshipType::Calls));
    assert!(!edge(&g, &ordinary, generic, RelationshipType::Calls));
    let implementations = members_named(&g, "Formatter", "Format");
    let implementation = implementations
        .iter()
        .find(|id| id.contains("Format<U>"))
        .unwrap();
    assert!(
        edge(&g, implementation, generic, RelationshipType::Implements),
        "renaming a method type parameter must not break IMPLEMENTS"
    );
}

#[tokio::test]
async fn review_namespace_imports_disambiguate_same_named_types() {
    let g = fixture().await;
    let methods = members_named(&g, "Helper", "Token");
    assert_eq!(methods.len(), 2);
    let imported = methods
        .iter()
        .find(|id| id.contains("ReviewImported.cs"))
        .unwrap();
    let other = methods
        .iter()
        .find(|id| id.contains("ReviewUnimported.cs"))
        .unwrap();
    let caller = method(&g, "ImportController", "RunImport");
    assert!(edge(&g, &caller, imported, RelationshipType::Calls));
    assert!(!edge(&g, &caller, other, RelationshipType::Calls));
}
