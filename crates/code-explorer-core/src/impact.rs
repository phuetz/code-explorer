//! Shared impact analysis engine for CLI, MCP, and UI callers.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::graph::types::{NodeLabel, RelationshipType};
use crate::graph::KnowledgeGraph;
use crate::symbol::selection::select_symbol_with_test_filter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactTarget {
    pub id: String,
    pub name: String,
    pub label: NodeLabel,
    pub file_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactNode {
    pub id: String,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactDirectionResult {
    pub nodes: Vec<ImpactNode>,
    pub depth_counts: Vec<usize>,
}

impl ImpactDirectionResult {
    pub fn total(&self) -> usize {
        self.nodes.len()
    }

    pub fn node_ids_at_depth(&self, depth: usize) -> impl Iterator<Item = &str> {
        self.nodes
            .iter()
            .filter(move |node| node.depth == depth)
            .map(|node| node.id.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactAnalysis {
    pub target: ImpactTarget,
    pub seed_ids: Vec<String>,
    pub downstream: ImpactDirectionResult,
    pub upstream: ImpactDirectionResult,
}

/// Membership expansion is retained by default for compatibility: a caller
/// can choose a narrower call impact without losing the broader class use view.
#[derive(Debug, Clone, Copy)]
pub struct ImpactOptions {
    pub expand_owners: bool,
    pub exclude_tests: bool,
}

impl Default for ImpactOptions {
    fn default() -> Self {
        Self {
            expand_owners: true,
            exclude_tests: false,
        }
    }
}

pub fn analyze_impact(
    graph: &KnowledgeGraph,
    target: &str,
    max_depth: usize,
) -> Option<ImpactAnalysis> {
    analyze_impact_with_options(graph, target, max_depth, ImpactOptions::default())
}

pub fn analyze_impact_with_options(
    graph: &KnowledgeGraph,
    target: &str,
    max_depth: usize,
    options: ImpactOptions,
) -> Option<ImpactAnalysis> {
    let target_node = resolve_impact_target(graph, target, options.exclude_tests)?;
    let mut seed_ids = collect_impact_seed_ids(graph, &target_node);
    if options.exclude_tests {
        seed_ids.retain(|id| {
            graph
                .get_node(id)
                .is_some_and(|n| !crate::test_paths::is_test_symbol(&n.properties))
        });
    }
    let (forward, reverse) = build_impact_adjacency(graph, options);

    Some(ImpactAnalysis {
        downstream: bfs_impact(graph, &seed_ids, &forward, max_depth, false),
        upstream: bfs_impact(graph, &seed_ids, &reverse, max_depth, true),
        seed_ids,
        target: target_node,
    })
}

pub fn impact_node_priority(label: NodeLabel) -> usize {
    match label {
        NodeLabel::Controller => 0,
        NodeLabel::Class => 1,
        NodeLabel::Service => 2,
        NodeLabel::Method => 5,
        NodeLabel::File => 8,
        _ => 10,
    }
}

pub fn is_impact_traversal_edge(rel_type: RelationshipType) -> bool {
    // Keep membership edges traversable: impact often flows from a method to a
    // called class, then into that class's members, or upstream from a method
    // to its owning class. Skip only structural/noise relationships that make
    // impact walk duplicate or non-causal paths.
    !matches!(
        rel_type,
        RelationshipType::Contains
            | RelationshipType::StepInProcess
            | RelationshipType::Defines
            | RelationshipType::MemberOf
            | RelationshipType::BelongsToArea
    )
}

fn resolve_impact_target(
    graph: &KnowledgeGraph,
    target: &str,
    exclude_tests: bool,
) -> Option<ImpactTarget> {
    let node = select_symbol_with_test_filter(graph, target, None, exclude_tests).ok()??;
    Some(ImpactTarget {
        id: node.id.clone(),
        name: node.properties.name.clone(),
        label: node.label,
        file_path: node.properties.file_path.clone(),
    })
}

fn collect_impact_seed_ids(graph: &KnowledgeGraph, target: &ImpactTarget) -> Vec<String> {
    let mut seed_ids: Vec<String> = vec![target.id.clone()];
    if !matches!(
        target.label,
        NodeLabel::Class | NodeLabel::Service | NodeLabel::Interface | NodeLabel::Controller
    ) {
        return seed_ids;
    }

    let mut source_ids = vec![target.id.clone()];
    if target.label == NodeLabel::Controller {
        for node in graph.iter_nodes() {
            if node.label == NodeLabel::Class
                && node.properties.name == target.name
                && node.properties.file_path == target.file_path
            {
                source_ids.push(node.id.clone());
            }
        }
    }

    for rel in graph.iter_relationships() {
        if source_ids.contains(&rel.source_id)
            && matches!(
                rel.rel_type,
                RelationshipType::HasMethod
                    | RelationshipType::HasProperty
                    | RelationshipType::HasAction
            )
        {
            seed_ids.push(rel.target_id.clone());
        }
    }

    seed_ids
}

type ImpactAdjacency = HashMap<String, Vec<(String, RelationshipType)>>;

fn build_impact_adjacency(
    graph: &KnowledgeGraph,
    options: ImpactOptions,
) -> (ImpactAdjacency, ImpactAdjacency) {
    let mut forward: ImpactAdjacency = HashMap::new();
    let mut reverse: ImpactAdjacency = HashMap::new();

    for rel in graph.iter_relationships() {
        if !is_impact_traversal_edge(rel.rel_type) {
            continue;
        }
        if options.exclude_tests
            && [&rel.source_id, &rel.target_id].iter().any(|id| {
                graph
                    .get_node(id)
                    .is_some_and(|n| crate::test_paths::is_test_symbol(&n.properties))
            })
        {
            continue;
        }
        // Method-level IMPLEMENTS represents runtime dispatch from the
        // contract to its implementation. Type heritage keeps its direction.
        let method_dispatch = rel.rel_type == RelationshipType::Implements
            && graph
                .get_node(&rel.source_id)
                .is_some_and(|n| n.label == NodeLabel::Method)
            && graph
                .get_node(&rel.target_id)
                .is_some_and(|n| n.label == NodeLabel::Method);
        let (source, target) = if method_dispatch {
            (&rel.target_id, &rel.source_id)
        } else {
            (&rel.source_id, &rel.target_id)
        };
        forward
            .entry(source.clone())
            .or_default()
            .push((target.clone(), rel.rel_type));
        // Restrict only the reverse walk. Downstream traversal and class
        // target member seeds retain their existing behavior.
        if options.expand_owners
            || !matches!(
                rel.rel_type,
                RelationshipType::HasMethod
                    | RelationshipType::HasProperty
                    | RelationshipType::HasAction
            )
        {
            reverse
                .entry(target.clone())
                .or_default()
                .push((source.clone(), rel.rel_type));
        }
    }

    (forward, reverse)
}

fn bfs_impact(
    graph: &KnowledgeGraph,
    seed_ids: &[String],
    adjacency: &ImpactAdjacency,
    max_depth: usize,
    upstream: bool,
) -> ImpactDirectionResult {
    let mut visited: HashSet<(String, bool)> = HashSet::new();
    let mut reported: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize, bool)> = VecDeque::new();
    let mut nodes = Vec::new();
    let mut depth_counts = vec![0; max_depth];

    for seed in seed_ids {
        if visited.insert((seed.clone(), false)) {
            reported.insert(seed.clone());
            queue.push_back((seed.clone(), 0, false));
        }
    }

    while let Some((node_id, depth, arrived_from_call)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Some(neighbors) = adjacency.get(&node_id) else {
            continue;
        };
        for (neighbor, rel_type) in neighbors {
            // A module-level caller is a useful result, but its importers do not
            // call the target symbol merely by importing that module.
            if upstream
                && arrived_from_call
                && *rel_type == RelationshipType::Imports
                && graph
                    .get_node(neighbor)
                    .is_some_and(|node| node.label == NodeLabel::File)
            {
                continue;
            }
            if let Some(node) = graph.get_node(neighbor) {
                if node.label == NodeLabel::Community
                    || node.properties.file_path.contains("/obj/")
                    || node.properties.file_path.contains("\\obj\\")
                {
                    continue;
                }
            }

            let called_from_file = upstream
                && *rel_type == RelationshipType::Calls
                && graph
                    .get_node(neighbor)
                    .is_some_and(|node| node.label == NodeLabel::File);
            if !visited.insert((neighbor.clone(), called_from_file)) {
                continue;
            }
            let result_depth = depth + 1;
            if reported.insert(neighbor.clone()) {
                nodes.push(ImpactNode {
                    id: neighbor.clone(),
                    depth: result_depth,
                });
                if let Some(count) = depth_counts.get_mut(result_depth - 1) {
                    *count += 1;
                }
            }
            queue.push_back((neighbor.clone(), result_depth, called_from_file));
        }
    }

    ImpactDirectionResult {
        nodes,
        depth_counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::types::{GraphNode, GraphRelationship, NodeProperties};

    fn node(id: &str, label: NodeLabel, name: &str, file_path: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: file_path.to_string(),
                ..Default::default()
            },
        }
    }

    fn rel(
        id: &str,
        source_id: &str,
        target_id: &str,
        rel_type: RelationshipType,
    ) -> GraphRelationship {
        GraphRelationship {
            id: id.to_string(),
            source_id: source_id.to_string(),
            target_id: target_id.to_string(),
            rel_type,
            confidence: 1.0,
            reason: "test".to_string(),
            step: None,
        }
    }

    #[test]
    fn impact_walks_membership_edges_in_both_directions() {
        let mut graph = KnowledgeGraph::new();
        graph.add_node(node(
            "Function:src/caller.ts:start",
            NodeLabel::Function,
            "start",
            "src/caller.ts",
        ));
        graph.add_node(node(
            "Class:src/agent.ts:Agent",
            NodeLabel::Class,
            "Agent",
            "src/agent.ts",
        ));
        graph.add_node(node(
            "Method:src/agent.ts:executePlan",
            NodeLabel::Method,
            "executePlan",
            "src/agent.ts",
        ));
        graph.add_node(node(
            "Class:src/planner.ts:Planner",
            NodeLabel::Class,
            "Planner",
            "src/planner.ts",
        ));
        graph.add_node(node(
            "Method:src/planner.ts:createPlan",
            NodeLabel::Method,
            "createPlan",
            "src/planner.ts",
        ));
        graph.add_relationship(rel(
            "r_agent_method",
            "Class:src/agent.ts:Agent",
            "Method:src/agent.ts:executePlan",
            RelationshipType::HasMethod,
        ));
        graph.add_relationship(rel(
            "r_caller_agent",
            "Function:src/caller.ts:start",
            "Class:src/agent.ts:Agent",
            RelationshipType::Calls,
        ));
        graph.add_relationship(rel(
            "r_method_planner",
            "Method:src/agent.ts:executePlan",
            "Class:src/planner.ts:Planner",
            RelationshipType::Calls,
        ));
        graph.add_relationship(rel(
            "r_planner_method",
            "Class:src/planner.ts:Planner",
            "Method:src/planner.ts:createPlan",
            RelationshipType::HasMethod,
        ));

        let impact = analyze_impact(&graph, "executePlan", 5).unwrap();
        let upstream_ids: Vec<_> = impact
            .upstream
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect();
        let downstream_ids: Vec<_> = impact
            .downstream
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect();

        assert!(upstream_ids.contains(&"Class:src/agent.ts:Agent"));
        assert!(upstream_ids.contains(&"Function:src/caller.ts:start"));
        assert!(downstream_ids.contains(&"Class:src/planner.ts:Planner"));
        assert!(downstream_ids.contains(&"Method:src/planner.ts:createPlan"));
        assert_eq!(impact.upstream.total(), 2);
        assert_eq!(impact.downstream.total(), 2);
    }

    #[test]
    fn regression_exclude_tests_prunes_member_seeds_and_transit() {
        let mut graph = KnowledgeGraph::new();
        for (id, label, path) in [
            ("owner", NodeLabel::Class, "src/app.rs"),
            ("member", NodeLabel::Method, "src/app.rs"),
            ("inline", NodeLabel::Method, "src/app.rs"),
            ("test", NodeLabel::Function, "tests/app.rs"),
            ("prod", NodeLabel::Function, "src/app.rs"),
            ("beyond", NodeLabel::Function, "src/app.rs"),
        ] {
            let mut n = node(id, label, id, path);
            n.properties.is_test = (id == "inline").then_some(true);
            graph.add_node(n);
        }
        for (id, source, target, kind) in [
            ("a", "owner", "member", RelationshipType::HasMethod),
            ("b", "owner", "inline", RelationshipType::HasMethod),
            ("c", "prod", "member", RelationshipType::Calls),
            ("d", "test", "member", RelationshipType::Calls),
            ("e", "beyond", "test", RelationshipType::Calls),
        ] {
            graph.add_relationship(rel(id, source, target, kind));
        }
        let options = ImpactOptions {
            exclude_tests: true,
            ..ImpactOptions::default()
        };
        let impact = analyze_impact_with_options(&graph, "owner", 5, options).unwrap();
        assert!(!impact.seed_ids.contains(&"inline".into()));
        assert_eq!(
            impact
                .upstream
                .nodes
                .iter()
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>(),
            vec!["prod"]
        );
        assert!(analyze_impact_with_options(&graph, "test", 5, options).is_none());
        let unfiltered = analyze_impact(&graph, "owner", 5).unwrap();
        let explicit = analyze_impact_with_options(
            &graph,
            "owner",
            5,
            ImpactOptions {
                exclude_tests: false,
                ..options
            },
        )
        .unwrap();
        assert_eq!(unfiltered, explicit);
    }

    #[test]
    fn first_hour_method_impact_does_not_require_owner() {
        let mut graph = KnowledgeGraph::new();
        for (id, label, name) in [
            ("owner", NodeLabel::Class, "Owner"),
            ("method", NodeLabel::Method, "run"),
            ("caller", NodeLabel::Function, "caller"),
            ("consumer", NodeLabel::Function, "consumer"),
        ] {
            graph.add_node(node(id, label, name, "src/app.ts"));
        }
        graph.add_relationship(rel(
            "membership",
            "owner",
            "method",
            RelationshipType::HasMethod,
        ));
        graph.add_relationship(rel(
            "direct-call",
            "caller",
            "method",
            RelationshipType::Calls,
        ));
        graph.add_relationship(rel(
            "type-use",
            "consumer",
            "owner",
            RelationshipType::Calls,
        ));
        let impact = analyze_impact_with_options(
            &graph,
            "run",
            5,
            ImpactOptions {
                expand_owners: false,
                ..ImpactOptions::default()
            },
        )
        .unwrap();
        let ids: Vec<_> = impact
            .upstream
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect();
        assert_eq!(ids, vec!["caller"]);
        let legacy = analyze_impact(&graph, "run", 5).unwrap();
        assert_eq!(legacy.upstream.total(), 3);
        assert_eq!(impact.downstream, legacy.downstream);
        let owner = analyze_impact_with_options(
            &graph,
            "Owner",
            5,
            ImpactOptions {
                expand_owners: false,
                ..ImpactOptions::default()
            },
        )
        .unwrap();
        assert_eq!(owner.seed_ids.len(), 2);
        assert!(owner.upstream.nodes.iter().any(|n| n.id == "caller"));
    }

    #[test]
    fn class_targets_seed_member_methods() {
        let mut graph = KnowledgeGraph::new();
        graph.add_node(node(
            "Class:src/service.ts:Service",
            NodeLabel::Class,
            "Service",
            "src/service.ts",
        ));
        graph.add_node(node(
            "Method:src/service.ts:run",
            NodeLabel::Method,
            "run",
            "src/service.ts",
        ));
        graph.add_node(node(
            "Function:src/helper.ts:helper",
            NodeLabel::Function,
            "helper",
            "src/helper.ts",
        ));
        graph.add_relationship(rel(
            "r_has_method",
            "Class:src/service.ts:Service",
            "Method:src/service.ts:run",
            RelationshipType::HasMethod,
        ));
        graph.add_relationship(rel(
            "r_run_helper",
            "Method:src/service.ts:run",
            "Function:src/helper.ts:helper",
            RelationshipType::Calls,
        ));

        let impact = analyze_impact(&graph, "Service", 5).unwrap();
        assert_eq!(impact.seed_ids.len(), 2);
        assert_eq!(impact.downstream.total(), 1);
        assert_eq!(
            impact.downstream.nodes[0].id,
            "Function:src/helper.ts:helper"
        );
    }
}
