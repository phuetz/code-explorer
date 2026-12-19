//! Stable symbol lookup shared by commands that accept a symbol argument.

use crate::config::languages::SupportedLanguage;
use crate::graph::types::{GraphNode, NodeLabel, RelationshipType};
use crate::graph::KnowledgeGraph;
use std::collections::HashMap;

/// Resolve a node ID, a `Type.member`, a `path/file.ext:member`, or a bare name.
/// A dotted input also matches a node whose displayed name is exactly that
/// text (`aws_vpc.main`, `var.region`, `deploy.prod`, `main.tf`), alongside
/// owner members. Only when nothing matches does it fall back to the
/// owner-qualified name stored in the node ID (`Jobs.run` for a Scala object
/// member, `audit.trace` for a schema-qualified SQL function).
/// Names and owners are case sensitive. Ties have a stable order; callers
/// must use `unique_symbol` before selecting a single target.
pub fn find_symbols<'a>(graph: &'a KnowledgeGraph, input: &str) -> Vec<&'a GraphNode> {
    if let Some(node) = graph.get_node(input) {
        return vec![node];
    }

    let normalized = input.replace('\\', "/");
    // Recognize old method IDs after a rebuild assigns an owner-qualified ID.
    let legacy_member = normalized.split_once(':').and_then(|(label, rest)| {
        let (file, name) = rest.rsplit_once(':')?;
        if name.contains('.') {
            return None;
        }
        let label = match (label, SupportedLanguage::from_filename(file)?) {
            ("Method", SupportedLanguage::JavaScript | SupportedLanguage::TypeScript) => {
                NodeLabel::Method
            }
            ("Function", SupportedLanguage::Rust | SupportedLanguage::Rattle) => {
                NodeLabel::Function
            }
            _ => return None,
        };
        Some((label, rest))
    });
    let (file, qualified) = legacy_member
        .map_or(normalized.as_str(), |(_, rest)| rest)
        .rsplit_once(':')
        .filter(|(path, _)| path.contains('/') || path.contains('.'))
        .map(|(path, name)| (Some(path), name))
        .unwrap_or((None, normalized.as_str()));
    let (owner, name) = qualified
        .rsplit_once('.')
        .filter(|(owner, name)| is_identifier(owner) && is_identifier(name))
        .map(|(owner, name)| (Some(owner), name))
        .unwrap_or((None, qualified));

    let in_file = |node: &GraphNode| {
        file.is_none_or(|path| {
            let node_path = node.properties.file_path.replace('\\', "/");
            node_path == path
                || (legacy_member.is_none() && node_path.ends_with(&format!("/{path}")))
        })
    };
    let mut matches: Vec<_> = graph
        .iter_nodes()
        .filter(|node| {
            if legacy_member.is_some_and(|(label, _)| node.label != label) {
                return false;
            }
            if !in_file(node) {
                return false;
            }
            if owner.is_some() && node.properties.name == qualified {
                return true;
            }
            if node.properties.name != name {
                return false;
            }
            owner.is_none_or(|owner| {
                graph.iter_relationships().any(|rel| {
                    rel.target_id == node.id
                        && matches!(
                            rel.rel_type,
                            RelationshipType::HasMethod | RelationshipType::Defines
                        )
                        && graph.get_node(&rel.source_id).is_some_and(|parent| {
                            parent.properties.name == owner
                                && matches!(
                                    parent.label,
                                    NodeLabel::Class
                                        | NodeLabel::Struct
                                        | NodeLabel::Interface
                                        | NodeLabel::Impl
                                        | NodeLabel::Controller
                                )
                        })
                })
            })
        })
        .collect();
    if matches.is_empty() && legacy_member.is_none() && qualified.contains('.') {
        matches = graph
            .iter_nodes()
            .filter(|node| in_file(node) && indexed_qualified_name(node) == Some(qualified))
            .collect();
    }

    let owners: HashMap<&str, (u8, &str)> = graph
        .iter_relationships()
        .filter(|rel| rel.rel_type == RelationshipType::HasMethod)
        .filter_map(|rel| {
            graph.get_node(&rel.source_id).map(|parent| {
                (
                    rel.target_id.as_str(),
                    (
                        if matches!(
                            parent.label,
                            NodeLabel::Class | NodeLabel::Struct | NodeLabel::Controller
                        ) {
                            0
                        } else {
                            1
                        },
                        parent.properties.name.as_str(),
                    ),
                )
            })
        })
        .collect();
    matches.sort_by(|a, b| {
        priority(a.label)
            .cmp(&priority(b.label))
            .then_with(|| {
                is_test_path(&a.properties.file_path).cmp(&is_test_path(&b.properties.file_path))
            })
            .then_with(|| {
                owners
                    .contains_key(b.id.as_str())
                    .cmp(&owners.contains_key(a.id.as_str()))
            })
            .then_with(|| owners.get(a.id.as_str()).cmp(&owners.get(b.id.as_str())))
            .then_with(|| a.properties.file_path.cmp(&b.properties.file_path))
            .then_with(|| a.properties.start_line.cmp(&b.properties.start_line))
            .then_with(|| a.id.cmp(&b.id))
    });
    matches
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolCandidate {
    pub id: String,
    pub name: String,
    pub label: String,
    pub file_path: String,
    pub start_line: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SymbolAmbiguity {
    pub input: String,
    pub candidates: Vec<SymbolCandidate>,
}

impl std::fmt::Display for SymbolAmbiguity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ambiguous symbol '{}'; use an exact ID:", self.input)?;
        for candidate in &self.candidates {
            write!(
                f,
                "\n  {} ({}, {}:{})",
                candidate.id,
                candidate.label,
                candidate.file_path,
                candidate.start_line.unwrap_or(0)
            )?;
        }
        Ok(())
    }
}
impl std::error::Error for SymbolAmbiguity {}

pub fn unique_symbol<'a>(
    input: &str,
    candidates: Vec<&'a GraphNode>,
) -> Result<Option<&'a GraphNode>, SymbolAmbiguity> {
    if candidates.len() <= 1 {
        return Ok(candidates.into_iter().next());
    }
    Err(SymbolAmbiguity {
        input: input.into(),
        candidates: candidates
            .into_iter()
            .map(|node| SymbolCandidate {
                id: node.id.clone(),
                name: node.properties.name.clone(),
                label: node.label.as_str().into(),
                file_path: node.properties.file_path.clone(),
                start_line: node.properties.start_line,
            })
            .collect(),
    })
}

pub fn select_symbol<'a>(
    graph: &'a KnowledgeGraph,
    input: &str,
    file: Option<&str>,
) -> Result<Option<&'a GraphNode>, SymbolAmbiguity> {
    select_symbol_with_test_filter(graph, input, file, false)
}

/// Filter recognised test symbols before ambiguity checking, including exact IDs.
pub fn select_symbol_with_test_filter<'a>(
    graph: &'a KnowledgeGraph,
    input: &str,
    file: Option<&str>,
    exclude_tests: bool,
) -> Result<Option<&'a GraphNode>, SymbolAmbiguity> {
    unique_symbol(
        input,
        find_symbols(graph, input)
            .into_iter()
            .filter(|node| !exclude_tests || !crate::test_paths::is_test_symbol(&node.properties))
            .filter(|node| {
                file.is_none_or(|path| {
                    node.properties.file_path.replace('\\', "/") == path.replace('\\', "/")
                })
            })
            .collect(),
    )
}

fn is_test_path(path: &str) -> bool {
    path.starts_with("tests/")
        || path.contains("/__tests__/")
        || path.contains(".test.")
        || path.contains(".spec.")
}

/// Owner-qualified name stored in a `Label:path:Qualified[@byte]` node ID.
fn indexed_qualified_name(node: &GraphNode) -> Option<&str> {
    let rest = node
        .id
        .strip_prefix(node.label.as_str())?
        .strip_prefix(':')?
        .strip_prefix(node.properties.file_path.as_str())?
        .strip_prefix(':')?;
    Some(
        rest.rsplit_once('@')
            .filter(|(_, offset)| !offset.is_empty() && offset.bytes().all(|b| b.is_ascii_digit()))
            .map_or(rest, |(qualified, _)| qualified),
    )
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn priority(label: NodeLabel) -> u8 {
    match label {
        NodeLabel::Controller => 0,
        NodeLabel::Class | NodeLabel::Struct => 1,
        NodeLabel::Service | NodeLabel::Interface => 2,
        NodeLabel::Method | NodeLabel::Function => 3,
        NodeLabel::ApiEndpoint | NodeLabel::Route => 4,
        NodeLabel::File => 8,
        _ => 10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::types::{GraphRelationship, NodeProperties};

    #[test]
    fn symbol_identity_is_case_sensitive_without_fuzzy_fallback() {
        let mut graph = KnowledgeGraph::new();
        for name in ["IsFQDN", "isFQDN"] {
            graph.add_node(GraphNode {
                id: name.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    ..Default::default()
                },
            });
        }
        assert_eq!(find_symbols(&graph, "isFQDN").len(), 1);
        assert_eq!(find_symbols(&graph, "isFQDN")[0].id, "isFQDN");
        assert!(find_symbols(&graph, "isfqdn").is_empty());
        assert!(find_symbols(&graph, "FQDN").is_empty());
    }

    #[test]
    fn qualified_name_file_and_id_select_the_same_homonym() {
        let mut graph = KnowledgeGraph::new();
        for (id, label, name, path) in [
            (
                "class:a",
                NodeLabel::Class,
                "AgentExecutor",
                "src/agent-executor.ts",
            ),
            (
                "method:a",
                NodeLabel::Method,
                "processUserMessage",
                "src/agent-executor.ts",
            ),
            (
                "class:b",
                NodeLabel::Class,
                "CodeBuddyAgent",
                "src/agent/codebuddy-agent.ts",
            ),
            (
                "method:b",
                NodeLabel::Method,
                "processUserMessage",
                "src/agent/codebuddy-agent.ts",
            ),
            (
                "interface:c",
                NodeLabel::Interface,
                "Agent",
                "src/types/agent.ts",
            ),
            (
                "method:c",
                NodeLabel::Method,
                "processUserMessage",
                "src/types/agent.ts",
            ),
        ] {
            graph.add_node(GraphNode {
                id: id.into(),
                label,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: path.into(),
                    ..Default::default()
                },
            });
        }
        for (source, target) in [
            ("class:a", "method:a"),
            ("class:b", "method:b"),
            ("interface:c", "method:c"),
        ] {
            graph.add_relationship(GraphRelationship {
                id: format!("{source}:{target}"),
                source_id: source.into(),
                target_id: target.into(),
                rel_type: RelationshipType::HasMethod,
                confidence: 1.0,
                reason: String::new(),
                step: None,
            });
        }
        assert_eq!(find_symbols(&graph, "processUserMessage")[0].id, "method:a");
        for input in [
            "AgentExecutor.processUserMessage",
            "src/agent-executor.ts:processUserMessage",
            "method:a",
        ] {
            assert_eq!(find_symbols(&graph, input)[0].id, "method:a");
        }
        assert_eq!(
            find_symbols(&graph, "CodeBuddyAgent.processUserMessage")[0].id,
            "method:b"
        );
    }

    #[test]
    fn dotted_markdown_file_name_remains_a_plain_name() {
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "file:chapter".into(),
            label: NodeLabel::File,
            properties: NodeProperties {
                name: "chapter-000.md".into(),
                file_path: "docs/chapter-000.md".into(),
                ..Default::default()
            },
        });
        assert_eq!(find_symbols(&graph, "chapter-000.md")[0].id, "file:chapter");
    }

    fn add(graph: &mut KnowledgeGraph, label: NodeLabel, path: &str, qualified: &str, name: &str) {
        graph.add_node(GraphNode {
            id: format!("{}:{path}:{qualified}", label.as_str()),
            label,
            properties: NodeProperties {
                name: name.into(),
                file_path: path.into(),
                ..Default::default()
            },
        });
    }

    fn link(graph: &mut KnowledgeGraph, rel_type: RelationshipType, source: &str, target: &str) {
        graph.add_relationship(GraphRelationship {
            id: format!("{source}->{target}"),
            source_id: source.into(),
            target_id: target.into(),
            rel_type,
            confidence: 1.0,
            reason: String::new(),
            step: None,
        });
    }

    fn ids(graph: &KnowledgeGraph, input: &str) -> Vec<String> {
        find_symbols(graph, input)
            .into_iter()
            .map(|node| node.id.clone())
            .collect()
    }

    #[test]
    fn terraform_addresses_resolve_by_their_displayed_name() {
        let mut graph = KnowledgeGraph::new();
        for (label, path, address) in [
            (
                NodeLabel::CodeElement,
                "modules/networking/main.tf",
                "aws_vpc.main",
            ),
            (
                NodeLabel::Variable,
                "modules/networking/variables.tf",
                "var.vpc_cidr",
            ),
            (NodeLabel::Module, "aws/main.tf", "module.vpc"),
            (NodeLabel::Variable, "aws/outputs.tf", "output.vpc_id"),
            (NodeLabel::Variable, "aws/main.tf", "local.tags"),
            (NodeLabel::Variable, "aws/main.tf", "local.region"),
            (
                NodeLabel::Variable,
                "modules/networking/main.tf",
                "local.region",
            ),
            (
                NodeLabel::CodeElement,
                "aws/main.tf",
                "data.aws_availability_zones.available",
            ),
        ] {
            add(&mut graph, label, path, address, address);
        }
        for address in [
            "aws_vpc.main",
            "var.vpc_cidr",
            "module.vpc",
            "output.vpc_id",
            "local.tags",
            "data.aws_availability_zones.available",
        ] {
            let found = find_symbols(&graph, address);
            assert_eq!(found.len(), 1, "{address}: {:?}", ids(&graph, address));
            assert_eq!(found[0].properties.name, address);
        }
        let vpc = "CodeElement:modules/networking/main.tf:aws_vpc.main";
        for input in [
            "modules/networking/main.tf:aws_vpc.main",
            "networking/main.tf:aws_vpc.main",
            "modules\\networking\\main.tf:aws_vpc.main",
            vpc,
        ] {
            assert_eq!(ids(&graph, input), [vpc], "{input}");
        }
        assert!(find_symbols(&graph, "aws/main.tf:aws_vpc.main").is_empty());
        assert!(find_symbols(&graph, "AWS_VPC.main").is_empty());
        assert!(find_symbols(&graph, "main").is_empty());

        // Homonyms in two files stay ambiguous until a file is named.
        let ambiguity = select_symbol(&graph, "local.region", None).unwrap_err();
        assert_eq!(ambiguity.candidates.len(), 2);
        assert_eq!(
            select_symbol(&graph, "aws/main.tf:local.region", None)
                .unwrap()
                .unwrap()
                .id,
            "Variable:aws/main.tf:local.region"
        );
        assert_eq!(
            select_symbol(&graph, "local.region", Some("modules/networking/main.tf"))
                .unwrap()
                .unwrap()
                .id,
            "Variable:modules/networking/main.tf:local.region"
        );
    }

    #[test]
    fn exact_dotted_name_joins_owner_members_without_replacing_them() {
        let mut graph = KnowledgeGraph::new();
        add(&mut graph, NodeLabel::Class, "app/var.py", "var", "var");
        add(
            &mut graph,
            NodeLabel::Method,
            "app/var.py",
            "var.vpc_cidr",
            "vpc_cidr",
        );
        link(
            &mut graph,
            RelationshipType::HasMethod,
            "Class:app/var.py:var",
            "Method:app/var.py:var.vpc_cidr",
        );
        add(
            &mut graph,
            NodeLabel::Variable,
            "variables.tf",
            "var.vpc_cidr",
            "var.vpc_cidr",
        );
        add(
            &mut graph,
            NodeLabel::File,
            "scripts/setup.sh",
            "",
            "setup.sh",
        );
        add(
            &mut graph,
            NodeLabel::Function,
            "scripts/setup.sh",
            "deploy.prod",
            "deploy.prod",
        );

        // The owner member keeps its rank; the exact name is a second candidate.
        assert_eq!(
            ids(&graph, "var.vpc_cidr"),
            [
                "Method:app/var.py:var.vpc_cidr",
                "Variable:variables.tf:var.vpc_cidr"
            ]
        );
        assert!(select_symbol(&graph, "var.vpc_cidr", None).is_err());
        assert_eq!(
            ids(&graph, "variables.tf:var.vpc_cidr"),
            ["Variable:variables.tf:var.vpc_cidr"]
        );
        assert_eq!(
            ids(&graph, "app/var.py:var.vpc_cidr"),
            ["Method:app/var.py:var.vpc_cidr"]
        );
        assert_eq!(ids(&graph, "setup.sh"), ["File:scripts/setup.sh:"]);
        assert_eq!(
            ids(&graph, "deploy.prod"),
            ["Function:scripts/setup.sh:deploy.prod"]
        );
    }

    #[test]
    fn owner_members_keep_their_resolution() {
        let mut graph = KnowledgeGraph::new();
        add(&mut graph, NodeLabel::Struct, "src/a.rs", "Point", "Point");
        add(&mut graph, NodeLabel::Property, "src/a.rs", "Point.x", "x");
        link(
            &mut graph,
            RelationshipType::Defines,
            "Struct:src/a.rs:Point",
            "Property:src/a.rs:Point.x",
        );
        add(&mut graph, NodeLabel::Struct, "src/b.rs", "Size", "Size");
        add(&mut graph, NodeLabel::Property, "src/b.rs", "Size.x", "x");
        link(
            &mut graph,
            RelationshipType::Defines,
            "Struct:src/b.rs:Size",
            "Property:src/b.rs:Size.x",
        );
        // A member whose owner is not a type is not reached through `Owner.member`.
        add(
            &mut graph,
            NodeLabel::Namespace,
            "src/c.rs",
            "Point",
            "Point",
        );
        add(&mut graph, NodeLabel::Function, "src/c.rs", "x", "x");
        link(
            &mut graph,
            RelationshipType::Defines,
            "Namespace:src/c.rs:Point",
            "Function:src/c.rs:x",
        );

        assert_eq!(ids(&graph, "Point.x"), ["Property:src/a.rs:Point.x"]);
        assert_eq!(ids(&graph, "Size.x"), ["Property:src/b.rs:Size.x"]);
        assert_eq!(ids(&graph, "src/b.rs:Size.x"), ["Property:src/b.rs:Size.x"]);
        assert!(find_symbols(&graph, "src/a.rs:Size.x").is_empty());
        assert!(find_symbols(&graph, "Missing.x").is_empty());
        assert_eq!(find_symbols(&graph, "x").len(), 3);
    }

    #[test]
    fn indexed_qualified_name_is_a_last_resort_for_dotted_input() {
        let mut graph = KnowledgeGraph::new();
        // Scala `object Jobs` with an overloaded `run`, and a `trait Greeter`.
        add(
            &mut graph,
            NodeLabel::Module,
            "src/Jobs.scala",
            "Jobs",
            "Jobs",
        );
        for qualified in ["Jobs.run", "Jobs.run@120"] {
            add(
                &mut graph,
                NodeLabel::Method,
                "src/Jobs.scala",
                qualified,
                "run",
            );
            link(
                &mut graph,
                RelationshipType::HasMethod,
                "Module:src/Jobs.scala:Jobs",
                &format!("Method:src/Jobs.scala:{qualified}"),
            );
        }
        add(
            &mut graph,
            NodeLabel::Trait,
            "src/Greeter.scala",
            "Greeter",
            "Greeter",
        );
        add(
            &mut graph,
            NodeLabel::Method,
            "src/Greeter.scala",
            "Greeter.greet",
            "greet",
        );
        add(
            &mut graph,
            NodeLabel::Method,
            "src/Outer.scala",
            "Outer.Inner.tick",
            "tick",
        );
        // SQL functions keep their schema in the ID only.
        add(
            &mut graph,
            NodeLabel::Function,
            "db/schema.sql",
            "public.helper",
            "helper",
        );
        add(
            &mut graph,
            NodeLabel::Function,
            "db/schema.sql",
            "audit.helper",
            "helper",
        );

        assert_eq!(
            ids(&graph, "Jobs.run"),
            [
                "Method:src/Jobs.scala:Jobs.run",
                "Method:src/Jobs.scala:Jobs.run@120"
            ]
        );
        assert_eq!(
            select_symbol(&graph, "Jobs.run", None)
                .unwrap_err()
                .candidates
                .len(),
            2
        );
        assert_eq!(
            ids(&graph, "Greeter.greet"),
            ["Method:src/Greeter.scala:Greeter.greet"]
        );
        assert_eq!(
            ids(&graph, "Outer.Inner.tick"),
            ["Method:src/Outer.scala:Outer.Inner.tick"]
        );
        assert_eq!(
            ids(&graph, "public.helper"),
            ["Function:db/schema.sql:public.helper"]
        );
        assert_eq!(
            ids(&graph, "db/schema.sql:audit.helper"),
            ["Function:db/schema.sql:audit.helper"]
        );
        assert!(find_symbols(&graph, "other.sql:audit.helper").is_empty());
        assert!(find_symbols(&graph, "Inner.tick").is_empty());
        assert!(find_symbols(&graph, "Jobs.run@120").is_empty());
        assert_eq!(find_symbols(&graph, "helper").len(), 2);

        // A type member found through its owner wins: the fallback stays unused.
        add(
            &mut graph,
            NodeLabel::Class,
            "src/JobsClass.scala",
            "Jobs",
            "Jobs",
        );
        add(
            &mut graph,
            NodeLabel::Method,
            "src/JobsClass.scala",
            "Jobs.run",
            "run",
        );
        link(
            &mut graph,
            RelationshipType::HasMethod,
            "Class:src/JobsClass.scala:Jobs",
            "Method:src/JobsClass.scala:Jobs.run",
        );
        assert_eq!(
            ids(&graph, "Jobs.run"),
            ["Method:src/JobsClass.scala:Jobs.run"]
        );
    }
}
