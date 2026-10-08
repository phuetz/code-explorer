//! Dead code detection phase: marks methods with no incoming Calls edges.

use std::collections::HashSet;

use code_explorer_core::config::third_party::{ThirdPartyIndex, ThirdPartyPolicy};
use code_explorer_core::graph::types::{NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;

/// Mark methods with no incoming Calls edges as dead code candidates.
///
/// Excluded from dead code detection:
/// - Entry points: ControllerAction, ApiEndpoint, ASP.NET lifecycle methods
/// - Constructors (typically instantiated via DI/reflection)
/// - Test methods (invoked by test frameworks, not by application code)
/// - Interface method declarations (abstract, no implementation)
/// - JS functions in views/scripts (event handlers bound in markup)
/// - Methods that correspond to a ControllerAction (dual-node pattern)
/// - Code in compiled output directories (obj/, bin/)
///
/// Vendored libraries, minified bundles and generated files (see
/// `config::third_party`) are skipped **when proven**, so an embedded jQuery
/// does not drown the application's own candidates; `policy` carries the
/// consultant's overrides (`--include-third-party`, `--include-file`,
/// `--exclude-file`).
pub fn mark_dead_code(graph: &mut KnowledgeGraph, policy: &ThirdPartyPolicy) {
    let third_party = ThirdPartyIndex::from_graph(graph, policy);
    // Also clears flags left by an earlier run, so the report can recompute
    // with the other setting without re-indexing.
    for node in graph.iter_nodes_mut() {
        node.properties.is_dead_candidate = None;
    }

    // Build set of method IDs that have at least one incoming Calls edge
    let mut has_incoming_call: HashSet<String> = HashSet::new();
    for rel in graph.iter_relationships() {
        if matches!(
            rel.rel_type,
            RelationshipType::Calls
                | RelationshipType::CallsAction
                | RelationshipType::CallsService
        ) {
            has_incoming_call.insert(rel.target_id.clone());
        }
    }

    // Build set of Interface node IDs to exclude their method declarations
    let interface_ids: HashSet<String> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::Interface)
        .map(|n| n.id.clone())
        .collect();

    // Build set of method IDs that belong to interfaces (via HasMethod edges)
    let mut interface_method_ids: HashSet<String> = HashSet::new();
    for rel in graph.iter_relationships() {
        if rel.rel_type == RelationshipType::HasMethod && interface_ids.contains(&rel.source_id) {
            interface_method_ids.insert(rel.target_id.clone());
        }
    }

    // Build set of (file_path, method_name) for ControllerAction/ApiEndpoint nodes.
    // When a controller method is detected, the pipeline creates BOTH a Method node
    // (from parsing) and a ControllerAction node (from ASP.NET enrichment).
    // The ControllerAction receives CallsAction edges from views, but the Method
    // doesn't — so we must exclude Methods that have a matching ControllerAction.
    let action_signatures: HashSet<(String, String)> = graph
        .iter_nodes()
        .filter(|n| {
            matches!(
                n.label,
                NodeLabel::ControllerAction | NodeLabel::ApiEndpoint
            )
        })
        .map(|n| (n.properties.file_path.clone(), n.properties.name.clone()))
        .collect();

    // Entry point method names that should never be flagged as dead
    let entry_point_names: HashSet<&str> = [
        // Standard entry points
        "Main",
        "main",
        "Dispose",
        // ASP.NET Application lifecycle
        "Application_Start",
        "Application_End",
        "Application_Error",
        "Application_BeginRequest",
        "Application_EndRequest",
        "Application_AuthenticateRequest",
        "Session_Start",
        "Session_End",
        // ASP.NET Core startup
        "Configuration",
        "ConfigureServices",
        "Configure",
        // ASP.NET MVC registration
        "RegisterRoutes",
        "RegisterBundles",
        "RegisterGlobalFilters",
        "RegisterAreas",
        // ASP.NET MVC filter overrides
        "OnAuthorization",
        "OnActionExecuting",
        "OnActionExecuted",
        "OnResultExecuting",
        "OnResultExecuted",
        "OnException",
    ]
    .into_iter()
    .collect();

    let is_test_file = |path: &str| -> bool {
        let lower = path.to_lowercase();
        // Match test directories and test file patterns, not substrings
        lower.contains("/test/")
            || lower.contains("\\test\\")
            || lower.contains("/tests/")
            || lower.contains("\\tests\\")
            || lower.contains(".test/")
            || lower.contains(".test\\")
            || lower.contains(".tests/")
            || lower.contains(".tests\\")
            || lower.contains(".test.")
            || lower.contains("_test.")
            || lower.ends_with("/test.cs")
            || lower.ends_with("\\test.cs")
            || lower.ends_with("_test.cs")
            || lower.ends_with(".test.cs")
            || lower.ends_with("/test.js")
            || lower.ends_with("\\test.js")
            || lower.ends_with("_test.js")
            || lower.ends_with(".test.js")
            || lower.ends_with("/test.ts")
            || lower.ends_with("\\test.ts")
            || lower.ends_with("_test.ts")
            || lower.ends_with(".test.ts")
            || lower.contains(".spec.")
            || lower.contains("_spec.")
    };

    // Exclude JS functions in views, scripts, and compiled output.
    // Uses .contains() instead of .ends_with() because inline scripts
    // have paths like "Views/Foo.cshtml#script-0".
    let is_script_or_view = |path: &str| -> bool {
        let lower = path.to_lowercase();
        // Don't exclude code-behind files (.cshtml.cs, .razor.cs)
        if lower.ends_with(".cs") || lower.ends_with(".ts") {
            return false;
        }
        lower.contains(".cshtml") || lower.contains(".razor")
            || lower.contains("#script-") // virtual embedded JS from Razor
            || lower.ends_with(".jsx")
            || lower.ends_with(".vue")
    };

    let is_compiled_output = |path: &str| -> bool {
        let lower = path.to_lowercase();
        lower.contains("/obj/")
            || lower.contains("\\obj\\")
            || lower.contains("/bin/")
            || lower.contains("\\bin\\")
    };

    // Collect method IDs to evaluate — exclude Constructors entirely since
    // they are typically instantiated via DI containers or reflection.
    let mut third_party_skipped = 0u32;
    let method_ids: Vec<(String, bool)> = graph
        .iter_nodes()
        .filter(|n| matches!(n.label, NodeLabel::Method | NodeLabel::Function))
        .map(|n| {
            let is_third_party = third_party.is_third_party(&n.properties.file_path);
            if is_third_party {
                third_party_skipped += 1;
            }
            let is_entry = entry_point_names.contains(n.properties.name.as_str());
            let is_test = is_test_file(&n.properties.file_path);
            let is_interface_method = interface_method_ids.contains(&n.id);
            let is_view_script = n.label == NodeLabel::Function
                && (is_script_or_view(&n.properties.file_path)
                    || is_compiled_output(&n.properties.file_path));
            // Methods in controllers that have a matching ControllerAction node
            let has_action = n.label == NodeLabel::Method
                && action_signatures
                    .contains(&(n.properties.file_path.clone(), n.properties.name.clone()));

            (
                n.id.clone(),
                is_entry
                    || is_test
                    || is_interface_method
                    || is_view_script
                    || has_action
                    || is_third_party,
            )
        })
        .collect();

    let mut dead_count = 0u32;
    let mut live_count = 0u32;
    let mut excluded_count = 0u32;

    for (method_id, is_excluded) in &method_ids {
        if *is_excluded {
            excluded_count += 1;
            continue;
        }
        if has_incoming_call.contains(method_id) {
            live_count += 1;
        } else if let Some(node) = graph.get_node_mut(method_id) {
            node.properties.is_dead_candidate = Some(true);
            dead_count += 1;
        }
    }

    tracing::debug!(
        dead_candidates = dead_count,
        live_methods = live_count,
        excluded_methods = excluded_count,
        third_party_skipped = third_party_skipped,
        total_methods = method_ids.len(),
        "Dead code detection complete"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::{GraphNode, NodeProperties};

    fn node(label: NodeLabel, path: &str, name: &str, tag: Option<&str>) -> GraphNode {
        GraphNode {
            id: format!("{}:{path}:{name}", label.as_str()),
            label,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: path.to_string(),
                third_party: tag.map(str::to_string),
                ..Default::default()
            },
        }
    }

    fn sample() -> KnowledgeGraph {
        let mut g = KnowledgeGraph::new();
        g.add_node(node(NodeLabel::File, "src/Orders.cs", "Orders.cs", None));
        // Proven (tagged at indexing time).
        g.add_node(node(
            NodeLabel::File,
            "Scripts/jquery-1.10.2.js",
            "jquery-1.10.2.js",
            Some("vendored"),
        ));
        g.add_node(node(
            NodeLabel::File,
            "src/Api.cs",
            "Api.cs",
            Some("generated"),
        ));
        // Name that looks like a library, no proof: application code.
        g.add_node(node(
            NodeLabel::File,
            "Scripts/bootstrap-customer.js",
            "bootstrap-customer.js",
            None,
        ));
        g.add_node(node(NodeLabel::Method, "src/Orders.cs", "Unused", None));
        g.add_node(node(NodeLabel::Method, "src/Api.cs", "GenUnused", None));
        g.add_node(node(
            NodeLabel::Function,
            "Scripts/jquery-1.10.2.js",
            "Callbacks",
            None,
        ));
        g.add_node(node(
            NodeLabel::Function,
            "Scripts/bootstrap-customer.js",
            "StartCustomerProcess",
            None,
        ));
        g
    }

    fn dead_names(g: &KnowledgeGraph) -> Vec<String> {
        let mut v: Vec<String> = g
            .iter_nodes()
            .filter(|n| n.properties.is_dead_candidate == Some(true))
            .map(|n| n.properties.name.clone())
            .collect();
        v.sort();
        v
    }

    fn include_all() -> ThirdPartyPolicy {
        ThirdPartyPolicy {
            include_all: true,
            ..Default::default()
        }
    }

    #[test]
    fn only_proven_third_party_files_are_left_out() {
        let mut g = sample();
        mark_dead_code(&mut g, &ThirdPartyPolicy::default());
        // `StartCustomerProcess` lives in a file merely named like a library.
        assert_eq!(dead_names(&g), vec!["StartCustomerProcess", "Unused"]);
    }

    #[test]
    fn include_third_party_restores_every_candidate() {
        let mut g = sample();
        mark_dead_code(&mut g, &include_all());
        assert_eq!(
            dead_names(&g),
            vec!["Callbacks", "GenUnused", "StartCustomerProcess", "Unused"]
        );
    }

    #[test]
    fn rerun_with_the_other_setting_clears_old_flags() {
        let mut g = sample();
        mark_dead_code(&mut g, &include_all());
        mark_dead_code(&mut g, &ThirdPartyPolicy::default());
        assert_eq!(dead_names(&g), vec!["StartCustomerProcess", "Unused"]);
    }

    #[test]
    fn the_consultant_can_keep_a_file_or_set_one_aside() {
        let mut g = sample();
        let policy = ThirdPartyPolicy {
            keep: vec!["src/Api.cs".into()],
            drop: vec!["Scripts/bootstrap-customer.js".into()],
            ..Default::default()
        };
        mark_dead_code(&mut g, &policy);
        assert_eq!(dead_names(&g), vec!["GenUnused", "Unused"]);
    }
}
