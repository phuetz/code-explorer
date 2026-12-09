use std::path::Path;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use code_explorer_ingest::phases::file_type::detect_language_for_path;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

async fn analyze(path: &str, source: &str) -> KnowledgeGraph {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(path), source).unwrap();
    run_pipeline(
        dir.path(),
        None,
        PipelineOptions {
            skip_git: true,
            include_docs: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph
}

fn assert_symbol(graph: &KnowledgeGraph, name: &str, label: NodeLabel, language: &str) {
    assert!(
        graph.iter_nodes().any(|node| {
            node.label == label
                && node.properties.name == name
                && node
                    .properties
                    .language
                    .is_some_and(|lang| lang.as_str() == language)
        }),
        "missing {language} symbol {label:?} {name}"
    );
}

fn assert_call(graph: &KnowledgeGraph, from: &str, to: &str) {
    assert!(
        graph.iter_relationships().any(|edge| {
            edge.rel_type == RelationshipType::Calls
                && graph.get_node(&edge.source_id).unwrap().properties.name == from
                && graph.get_node(&edge.target_id).unwrap().properties.name == to
        }),
        "missing call from {from} to {to}"
    );
}

fn assert_not_indexed(graph: &KnowledgeGraph, path: &str) {
    assert_eq!(graph.node_count(), 0, "indexed disabled language: {path}");
}

#[test]
fn feature_switches_control_extension_detection() {
    for (path, lang, enabled) in [
        ("build.SH", SupportedLanguage::Bash, cfg!(feature = "bash")),
        (
            "build.bash",
            SupportedLanguage::Bash,
            cfg!(feature = "bash"),
        ),
        (
            "Main.scala",
            SupportedLanguage::Scala,
            cfg!(feature = "scala"),
        ),
        ("Main.sc", SupportedLanguage::Scala, cfg!(feature = "scala")),
        ("schema.sql", SupportedLanguage::Sql, cfg!(feature = "sql")),
        ("main.tf", SupportedLanguage::Hcl, cfg!(feature = "hcl")),
        ("vars.tfvars", SupportedLanguage::Hcl, cfg!(feature = "hcl")),
        ("service.hcl", SupportedLanguage::Hcl, cfg!(feature = "hcl")),
    ] {
        assert_eq!(
            detect_language_for_path(Path::new(path), path),
            enabled.then_some(lang),
            "{path}"
        );
    }

    for path in ["main.dart"] {
        assert_eq!(detect_language_for_path(Path::new(path), path), None);
    }
}

#[tokio::test]
async fn hcl_indexes_top_level_terraform_blocks_without_nested_fakes() {
    let graph = analyze(
        "infra.tf",
        r#"variable "region" { type = string }
resource "aws_instance" "web" {
  ami = var.region
  dynamic "ingress" {
    for_each = []
    content { description = "not a top level block" }
  }
}
data "aws_ami" "base" { most_recent = true }
module "network" { source = "./network" }
locals { owner = "example" }
output "address" { value = aws_instance.web.id }
"#,
    )
    .await;
    if !cfg!(feature = "hcl") {
        assert_not_indexed(&graph, "infra.tf");
        return;
    }
    assert_symbol(&graph, "var.region", NodeLabel::Variable, "hcl");
    assert_symbol(&graph, "aws_instance.web", NodeLabel::CodeElement, "hcl");
    assert_symbol(&graph, "data.aws_ami.base", NodeLabel::CodeElement, "hcl");
    assert_symbol(&graph, "module.network", NodeLabel::Module, "hcl");
    assert_symbol(&graph, "local.owner", NodeLabel::Variable, "hcl");
    assert_symbol(&graph, "output.address", NodeLabel::Variable, "hcl");
    let resource = graph
        .iter_nodes()
        .find(|node| node.properties.name == "aws_instance.web")
        .unwrap();
    assert_eq!(
        (resource.properties.start_line, resource.properties.end_line),
        (Some(2), Some(8))
    );
    assert!(graph.iter_relationships().any(|edge| {
        edge.rel_type == RelationshipType::Defines && edge.target_id == resource.id
    }));
    assert!(graph.iter_nodes().all(|node| {
        !node.properties.name.contains("ingress") && !node.properties.name.contains("content")
    }));
    assert!(graph
        .iter_relationships()
        .all(|edge| edge.rel_type != RelationshipType::Calls));
}

#[tokio::test]
async fn hcl_does_not_invent_resources_from_templates_or_incomplete_blocks() {
    let graph = analyze(
        "infra.tf",
        r#"locals {
  script = <<EOT
resource "fake_type" "fake_name" {}
EOT
}
resource "aws_instance" "real" {
  dynamic "network_interface" {
    for_each = []
    content { device_index = 0 }
  }
}
resource "incomplete" {}
"#,
    )
    .await;
    if !cfg!(feature = "hcl") {
        assert_not_indexed(&graph, "infra.tf");
        return;
    }
    assert_symbol(&graph, "local.script", NodeLabel::Variable, "hcl");
    assert_symbol(&graph, "aws_instance.real", NodeLabel::CodeElement, "hcl");
    for forbidden in ["fake_type", "fake_name", "network_interface", "incomplete"] {
        assert!(
            graph
                .iter_nodes()
                .all(|node| !node.properties.name.contains(forbidden)),
            "spurious HCL declaration: {forbidden}"
        );
    }
}

#[tokio::test]
async fn bash_functions_and_calls() {
    // Excerpt from Code Explorer's build-release.sh.
    let graph = analyze(
        "build-release.sh",
        r#"#!/usr/bin/env bash
info()  { echo -e "${CYAN}[INFO]${NC}  $*"; }
info "Checking prerequisites..."
"#,
    )
    .await;
    if !cfg!(feature = "bash") {
        assert_not_indexed(&graph, "build-release.sh");
        return;
    }
    assert_symbol(&graph, "info", NodeLabel::Function, "bash");
    assert_call(&graph, "build-release.sh", "info");
}

#[tokio::test]
async fn scala_definitions_and_calls() {
    // Adapted from Path.scala in os-lib 0.11.3 (MIT).
    let graph = analyze(
        "Path.scala",
        r#"package os
trait PathChunk { def ups: Int }
object PathChunk {
  def segmentsFromString(s: String): Array[String] = s.split('/')
  def segmentsFromStringLiteralValidation(literal: String): Array[String] =
    segmentsFromString(literal)
}
"#,
    )
    .await;
    if !cfg!(feature = "scala") {
        assert_not_indexed(&graph, "Path.scala");
        return;
    }
    assert_symbol(&graph, "os", NodeLabel::Namespace, "scala");
    assert_symbol(&graph, "PathChunk", NodeLabel::Trait, "scala");
    assert_symbol(&graph, "PathChunk", NodeLabel::Module, "scala");
    assert_symbol(&graph, "segmentsFromString", NodeLabel::Method, "scala");
    assert_call(
        &graph,
        "segmentsFromStringLiteralValidation",
        "segmentsFromString",
    );
}

#[tokio::test]
async fn sql_definitions_and_calls() {
    // Definition and invocation from PostgreSQL 17's fuzzystrmatch extension.
    let graph = analyze(
        "fuzzystrmatch.sql",
        r#"CREATE FUNCTION metaphone (text,int) RETURNS text
AS 'MODULE_PATHNAME','metaphone'
LANGUAGE C IMMUTABLE STRICT PARALLEL SAFE;
SELECT metaphone('GUMBO', 4);
CREATE TABLE example (name text);
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "fuzzystrmatch.sql");
        return;
    }
    assert_symbol(&graph, "metaphone", NodeLabel::Function, "sql");
    assert_call(&graph, "fuzzystrmatch.sql", "metaphone");
    assert!(graph
        .iter_nodes()
        .any(|node| { node.label == NodeLabel::DbEntity && node.properties.name == "example" }));
}

#[tokio::test]
async fn sql_multiline_functions_own_calls_to_schema_qualified_targets() {
    let graph = analyze(
        "billing.sql",
        r#"CREATE FUNCTION public.apply_tax(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
CREATE FUNCTION other.apply_tax(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
CREATE FUNCTION invoice_total(p int)
RETURNS int
LANGUAGE sql
BEGIN ATOMIC
    SELECT public.apply_tax(p);
END;
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "billing.sql");
        return;
    }

    let caller = graph
        .iter_nodes()
        .find(|node| node.properties.name == "invoice_total")
        .unwrap();
    assert_eq!(
        (caller.properties.start_line, caller.properties.end_line),
        (Some(3), Some(8)),
        "SQL declaration range"
    );
    let targets: Vec<_> = graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::Calls && edge.source_id == caller.id)
        .map(|edge| edge.target_id.as_str())
        .collect();
    assert_eq!(targets, ["Function:billing.sql:public.apply_tax"]);
}

#[tokio::test]
async fn sql_qualified_top_level_calls_use_the_requested_schema() {
    let graph = analyze(
        "billing.sql",
        r#"CREATE FUNCTION public.Apply_Tax(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
CREATE FUNCTION other.apply_tax(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
SELECT public.apply_tax(1);
SELECT missing.apply_tax(1);
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "billing.sql");
        return;
    }
    assert_symbol(&graph, "Apply_Tax", NodeLabel::Function, "sql");
    let targets: Vec<_> = graph
        .iter_relationships()
        .filter(|edge| {
            edge.rel_type == RelationshipType::Calls && edge.source_id == "File:billing.sql"
        })
        .map(|edge| edge.target_id.as_str())
        .collect();
    assert_eq!(targets, ["Function:billing.sql:public.apply_tax"]);
}

#[tokio::test]
async fn sql_calls_in_dollar_quoted_bodies_come_from_the_function() {
    let graph = analyze(
        "billing.sql",
        r#"CREATE FUNCTION apply_tax(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
CREATE FUNCTION invoice_total(p int)
RETURNS int
LANGUAGE plpgsql
AS $$
BEGIN
    RETURN apply_tax(p);
END;
$$;
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "billing.sql");
        return;
    }

    let caller = graph
        .get_node("Function:billing.sql:invoice_total")
        .unwrap();
    assert_eq!(
        (caller.properties.start_line, caller.properties.end_line),
        (Some(2), Some(9))
    );
    assert_call(&graph, "invoice_total", "apply_tax");
}

#[tokio::test]
async fn scala_members_are_scoped_to_their_owners() {
    let graph = analyze(
        "Registry.scala",
        r#"trait Lookup { def find(k: String): String }
object Registry {
  def get(k: String): String = k
  def read(k: String): String = get(k)
}
class Other {
  def get(k: String): String = k
  def read(k: String): String = get(k)
}
"#,
    )
    .await;
    if !cfg!(feature = "scala") {
        assert_not_indexed(&graph, "Registry.scala");
        return;
    }
    for (owner, member) in [
        (
            "Trait:Registry.scala:Lookup",
            "Method:Registry.scala:Lookup.find",
        ),
        (
            "Module:Registry.scala:Registry",
            "Method:Registry.scala:Registry.get",
        ),
        (
            "Class:Registry.scala:Other",
            "Method:Registry.scala:Other.get",
        ),
    ] {
        assert!(
            graph.iter_relationships().any(|edge| {
                edge.rel_type == RelationshipType::HasMethod
                    && edge.source_id == owner
                    && edge.target_id == member
            }),
            "missing owner {owner} for {member}"
        );
    }
    for owner in ["Registry", "Other"] {
        let caller = format!("Method:Registry.scala:{owner}.read");
        let target = format!("Method:Registry.scala:{owner}.get");
        assert!(
            graph.iter_relationships().any(|edge| {
                edge.rel_type == RelationshipType::Calls
                    && edge.source_id == caller
                    && edge.target_id == target
            }),
            "missing scoped call for {owner}"
        );
    }
}

#[tokio::test]
async fn scala_foreign_receivers_do_not_resolve_to_same_file_homonyms() {
    let graph = analyze(
        "Registry.scala",
        r#"object Registry {
  def get(k: String): String = k
  def byCallback(get: () => String): String = get()
}
class User {
  def read(cache: java.util.Map[String, String]) = cache.get("a")
  def flush(data: java.io.OutputStream): Unit = data.flush()
}
"#,
    )
    .await;
    if !cfg!(feature = "scala") {
        assert_not_indexed(&graph, "Registry.scala");
        return;
    }
    assert!(
        graph
            .iter_relationships()
            .all(|edge| edge.rel_type != RelationshipType::Calls),
        "foreign receiver linked to a local homonym"
    );
}

fn calls_from<'g>(graph: &'g KnowledgeGraph, source: &str) -> Vec<&'g str> {
    let mut targets: Vec<_> = graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::Calls && edge.source_id == source)
        .map(|edge| edge.target_id.as_str())
        .collect();
    targets.sort_unstable();
    targets
}

fn lines(graph: &KnowledgeGraph, id: &str) -> (Option<u32>, Option<u32>) {
    let node = graph.get_node(id).unwrap_or_else(|| panic!("missing {id}"));
    (node.properties.start_line, node.properties.end_line)
}

#[tokio::test]
async fn sql_parse_errors_do_not_stretch_functions_over_later_statements() {
    // PostgreSQL 17, src/test/regress/sql/plpgsql.sql (PostgreSQL License):
    // the grammar does not know `FOR r IN c LOOP` and swallows what follows.
    let graph = analyze(
        "plpgsql.sql",
        r#"create or replace function forc_bad() returns void as $$
declare
  c refcursor;
begin
  for r in c loop
    raise notice '%', r.i;
  end loop;
end;
$$ language plpgsql;

-- test RETURN QUERY EXECUTE

create or replace function return_dquery()
returns setof int as $$
begin
  return query execute 'select * from (values(10),(20)) f';
  return query execute 'select * from (values($1),($2)) f' using 40,50;
end;
$$ language plpgsql;

select * from return_dquery();
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "plpgsql.sql");
        return;
    }
    assert_eq!(
        lines(&graph, "Function:plpgsql.sql:forc_bad"),
        (Some(1), Some(9))
    );
    assert_eq!(
        lines(&graph, "Function:plpgsql.sql:return_dquery"),
        (Some(13), Some(19))
    );
    assert!(calls_from(&graph, "Function:plpgsql.sql:forc_bad").is_empty());
    assert_eq!(
        calls_from(&graph, "File:plpgsql.sql"),
        ["Function:plpgsql.sql:return_dquery"]
    );
}

#[tokio::test]
async fn sql_functions_after_a_misparsed_body_are_still_indexed() {
    let graph = analyze(
        "loops.sql",
        r#"CREATE FUNCTION first_fn(n int) RETURNS int AS $body$
DECLARE
  s int := 0;
BEGIN
  FOR i IN 1..n LOOP
    s := s + i;
  END LOOP;
  RETURN s;
END
$body$ LANGUAGE plpgsql;
CREATE FUNCTION second_fn(n int) RETURNS int LANGUAGE sql AS $$ SELECT n $$;
SELECT second_fn(1);
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "loops.sql");
        return;
    }
    assert_eq!(
        lines(&graph, "Function:loops.sql:first_fn"),
        (Some(1), Some(10))
    );
    assert_eq!(
        lines(&graph, "Function:loops.sql:second_fn"),
        (Some(11), Some(11))
    );
    assert_eq!(
        calls_from(&graph, "File:loops.sql"),
        ["Function:loops.sql:second_fn"]
    );
}

#[tokio::test]
async fn sql_unqualified_calls_reach_the_public_schema_only() {
    let graph = analyze(
        "t.sql",
        r#"CREATE FUNCTION public.helper(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
CREATE FUNCTION audit.trace(p int) RETURNS int LANGUAGE sql AS $$ SELECT p $$;
SELECT helper(1);
SELECT trace(1);
"#,
    )
    .await;
    if !cfg!(feature = "sql") {
        assert_not_indexed(&graph, "t.sql");
        return;
    }
    assert_eq!(
        calls_from(&graph, "File:t.sql"),
        ["Function:t.sql:public.helper"]
    );
}

#[tokio::test]
async fn scala_pattern_generator_and_lambda_bindings_shadow_methods() {
    let graph = analyze(
        "P.scala",
        r#"object P {
  def handler(): Int = 1
  def dispatch(x: Option[() => Int]): Int = x match {
    case Some(handler) => handler()
    case None => 0
  }
  def each(xs: List[() => Int]) = for (handler <- xs) yield handler()
  def tup(t: (() => Int, Int)) = { val (handler, _) = t; handler() }
  def lam(xs: List[() => Int]) = xs.map(handler => handler())
  def typed(xs: List[() => Int]) = xs.map { (handler: () => Int) => handler() }
  def direct(): Int = handler()
}
"#,
    )
    .await;
    if !cfg!(feature = "scala") {
        assert_not_indexed(&graph, "P.scala");
        return;
    }
    let callers: Vec<_> = graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::Calls)
        .map(|edge| (edge.source_id.as_str(), edge.target_id.as_str()))
        .collect();
    assert_eq!(
        callers,
        [("Method:P.scala:P.direct", "Method:P.scala:P.handler")]
    );
}

#[tokio::test]
async fn scala_anonymous_classes_and_inherited_members_keep_their_owners() {
    let graph = analyze(
        "Server.scala",
        r#"package object util {
  def log(m: String): Unit = ()
}
class Base { def log(m: String): Unit = () }
class Child extends Base {
  def go(): Unit = log("x")
}
class Server {
  val task = new Runnable {
    def run(): Unit = ()
  }
  def start(): Unit = run()
}
object Outer {
  def helper(): Int = 1
  class Plain { def a(): Int = helper() }
  class Derived extends java.lang.Thread { def b(): Int = helper() }
}
"#,
    )
    .await;
    if !cfg!(feature = "scala") {
        assert_not_indexed(&graph, "Server.scala");
        return;
    }
    let owners: std::collections::BTreeSet<_> = graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::HasMethod)
        .filter(|edge| edge.target_id.contains("log") || edge.target_id.contains("run"))
        .map(|edge| (edge.source_id.as_str(), edge.target_id.as_str()))
        .collect();
    assert_eq!(
        owners.into_iter().collect::<Vec<_>>(),
        [
            ("Class:Server.scala:Base", "Method:Server.scala:Base.log"),
            ("Module:Server.scala:util", "Method:Server.scala:util.log"),
        ]
    );
    assert_eq!(
        calls_from(&graph, "Method:Server.scala:Child.go"),
        ["Method:Server.scala:Base.log"]
    );
    assert!(calls_from(&graph, "Method:Server.scala:Server.start").is_empty());
    assert_eq!(
        calls_from(&graph, "Method:Server.scala:Outer.Plain.a"),
        ["Method:Server.scala:Outer.helper"]
    );
    assert!(calls_from(&graph, "Method:Server.scala:Outer.Derived.b").is_empty());
}
