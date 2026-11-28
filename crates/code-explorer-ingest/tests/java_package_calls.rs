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

#[tokio::test]
async fn chained_shadowed_and_nested_receivers_do_not_bind_to_a_homonym() {
    let temp = tempfile::tempdir().unwrap();
    for (path, content) in [
        ("shop/Order.java", "package shop; public class Order { public static OrderBuilder builder() { return null; } public int total() { return 1; } }"),
        ("shop/OrderBuilder.java", "package shop; public class OrderBuilder { public int total() { return 2; } }"),
        ("shop/Ids.java", "package shop; public class Ids { public static String next() { return null; } public int length() { return 1; } }"),
        ("shop/Geo.java", "package shop; public class Geo { public static class Math { public static int abs(int x) { return x; } } }"),
        ("shop/LOG.java", "package shop; public class LOG { public static void info(String s) {} }"),
        ("shop/App.java", "package shop; public class App { private java.util.logging.Logger LOG; public int run() { LOG.info(\"x\"); return Order.builder().total() + Ids.next().length() + Math.abs(-1); } }"),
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
    for target in [
        "Method:shop/Order.java:total",
        "Method:shop/Ids.java:length",
        "Method:shop/Geo.java:abs",
        "Method:shop/LOG.java:info",
    ] {
        assert!(
            !graph
                .iter_relationships()
                .any(|r| r.rel_type == RelationshipType::Calls
                    && r.source_id == "Method:shop/App.java:run"
                    && r.target_id == target),
            "false call to {target}"
        );
    }
    assert!(graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:shop/App.java:run"
            && r.target_id == "Method:shop/Order.java:builder"));
}

async fn check_java_form(calc_path: &str, calc: &str, app_path: &str, app: &str, method: &str) {
    let temp = tempfile::tempdir().unwrap();
    for (name, source) in [(calc_path, calc), (app_path, app)] {
        let path = temp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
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
    let source = format!("Method:{app_path}:buildInvoice");
    let target = format!("Method:{calc_path}:{method}");
    assert!(
        graph
            .iter_relationships()
            .any(|r| r.rel_type == RelationshipType::Calls
                && r.source_id == source
                && r.target_id == target),
        "missing {source} -> {target}"
    );
}

#[tokio::test]
async fn java_explicit_import() {
    check_java_form("src/main/java/util/Calc.java", "package util; public class Calc { public static int computeTotal(int n) { return n; } }", "src/main/java/app/App.java", "package app; import util.Calc; public class App { public int buildInvoice() { return Calc.computeTotal(1); } }", "computeTotal").await;
}
#[tokio::test]
async fn java_same_package() {
    check_java_form("demo/Calc.java", "package demo; public class Calc { public static int computeTotal(int n) { return n; } }", "demo/App.java", "package demo; public class App { public int buildInvoice() { return Calc.computeTotal(1); } }", "computeTotal").await;
}
#[tokio::test]
async fn java_default_package() {
    check_java_form(
        "Calc.java",
        "public class Calc { public static int computeTotal(int n) { return n; } }",
        "App.java",
        "public class App { public int buildInvoice() { return Calc.computeTotal(1); } }",
        "computeTotal",
    )
    .await;
}
#[tokio::test]
async fn java_snake_case() {
    check_java_form(
        "Calc.java",
        "public class Calc { public static int compute_total(int n) { return n; } }",
        "App.java",
        "public class App { public int buildInvoice() { return Calc.compute_total(1); } }",
        "compute_total",
    )
    .await;
}
#[tokio::test]
async fn java_local_instance() {
    check_java_form("Calc.java", "public class Calc { public int computeTotal(int n) { return n; } }", "App.java", "public class App { public int buildInvoice() { Calc c = new Calc(); return c.computeTotal(1); } }", "computeTotal").await;
}
#[tokio::test]
async fn java_field_instance() {
    check_java_form("Calc.java", "public class Calc { public int computeTotal(int n) { return n; } }", "App.java", "public class App { Calc c = new Calc(); public int buildInvoice() { return c.computeTotal(1); } }", "computeTotal").await;
}
#[tokio::test]
async fn java_static_import() {
    check_java_form("src/main/java/util/Calc.java", "package util; public class Calc { public static int computeTotal(int n) { return n; } }", "src/main/java/app/App.java", "package app; import static util.Calc.computeTotal; public class App { public int buildInvoice() { return computeTotal(1); } }", "computeTotal").await;
}

#[tokio::test]
async fn local_type_shadows_field_and_nested_lambda_is_not_guessed() {
    let temp = tempfile::tempdir().unwrap();
    for (path, content) in [
        ("Calc.java", "public class Calc { public int computeTotal(int n) { return n; } }"),
        ("Other.java", "public class Other { public int computeTotal(int n) { return n; } }"),
        ("App.java", "public class App { Calc c; public int buildInvoice() { Other c = new Other(); return c.computeTotal(1); } public void lambda() { java.util.function.Consumer<Other> f = (c) -> c.computeTotal(1); } }"),
    ] {
        fs::write(temp.path().join(path), content).unwrap();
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
    let source = "Method:App.java:buildInvoice";
    assert!(graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == source
            && r.target_id == "Method:Other.java:computeTotal"));
    assert!(!graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == source
            && r.target_id == "Method:Calc.java:computeTotal"));
    assert!(!graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:App.java:lambda"
            && r.target_id == "Method:Calc.java:computeTotal"));
}

#[tokio::test]
async fn inherited_overload_is_not_mistaken_for_declared_method() {
    let temp = tempfile::tempdir().unwrap();
    for (name, source) in [
        ("Base.java", "public class Base { public int format(String s) { return 1; } }"),
        ("Derived.java", "public class Derived extends Base { public int format(int n, int m) { return 2; } }"),
        ("App.java", "public class App { public int run() { Derived d = new Derived(); return d.format(\"x\"); } }"),
    ] { fs::write(temp.path().join(name), source).unwrap(); }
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
    assert!(!graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:App.java:run"
            && r.target_id == "Method:Derived.java:format"));
}

#[tokio::test]
async fn unambiguous_varargs_same_package_remain_resolved() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("Calc.java"),
        "public class Calc { public static int sum(int... n) { return 0; } }",
    )
    .unwrap();
    fs::write(
        temp.path().join("App.java"),
        "public class App { public int run() { return Calc.sum(1, 2, 3); } }",
    )
    .unwrap();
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
    assert!(graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:App.java:run"
            && r.target_id == "Method:Calc.java:sum"));
}

#[tokio::test]
async fn unambiguous_static_enum_method_remains_resolved() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("Color.java"),
        "public enum Color { RED; public static Color parse(String s) { return RED; } }",
    )
    .unwrap();
    fs::write(
        temp.path().join("App.java"),
        "public class App { public Color run() { return Color.parse(\"x\"); } }",
    )
    .unwrap();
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
    assert!(graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Calls
            && r.source_id == "Method:App.java:run"
            && r.target_id == "Method:Color.java:parse"));
}
