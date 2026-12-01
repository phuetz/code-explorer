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

/// Owners checked with javac --release 21 and javap -c. For flow-sensitive
/// bindings the index may abstain. A homonymous method is never acceptable.
#[tokio::test]
async fn java_shadowing_matches_bytecode_or_abstains() {
    let cases = [
        ("simple field", "int run() { return item.total(); }", "Order", true),
        ("enhanced for", "int run(Invoice[] all) { for (Invoice item : all) { return item.total(); } return 0; }", "Invoice", true),
        ("for initializer", "int run() { for (Invoice item = new Invoice();;) { return item.total(); } }", "Invoice", true),
        ("try resource", "int run() { try (Invoice item = new Invoice()) { return item.total(); } }", "Invoice", false),
        ("instanceof", "int run(Object o) { if (o instanceof Invoice item) return item.total(); return 0; }", "Invoice", false),
        ("catch", "int run() { try { return 0; } catch (Boom item) { return item.total(); } }", "Boom", false),
        ("switch block", "int run(int k) { switch(k) { case 1: Invoice item = new Invoice(); return item.total(); default: return 0; } }", "Invoice", false),
        ("switch pattern", "int run(Object o) { return switch(o) { case Invoice item -> item.total(); default -> 0; }; }", "Invoice", false),
        ("anonymous field", "Object run() { return new Object() { Invoice item; int go() { return item.total(); } }; }", "Invoice", false),
        ("anonymous capture", "Runnable make() { Invoice item = new Invoice(); return new Runnable() { public void run() { item.total(); } }; }", "Invoice", false),
        ("nested type", "static class Order { int total() { return 2; } } int run(Order o) { return o.total(); }", "App", true),
        ("type parameter", "int run() { return item.total(); }", "Invoice", false),
        ("static nested type", "static class Helper { static int total() { return 2; } } int run() { return Helper.total(); }", "App", true),
        ("inherited field", "int run() { return Item.total(); }", "Invoice", false),
        ("nested inherited field", "class Inner extends Base { int run() { return item.total(); } }", "Invoice", false),
        ("record pattern", "int run(Object o) { if (o instanceof Box(Invoice item)) return item.total(); return 0; }", "Invoice", false),
        ("flow after guard", "int run(Object o) { if (!(o instanceof Invoice item)) return 0; return item.total(); }", "Invoice", false),
    ];
    for (case, member, owner, required) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let header = match case {
            "type parameter" => "class App<Order extends Invoice> { Order item;",
            "inherited field" => "class App extends Base {",
            _ => "class App { Order item;",
        };
        let app = format!("{header} {member} }}");
        for (file, source) in [
            ("App", app.as_str()),
            ("Order", "class Order { int total() { return 1; } }"),
            ("Invoice", "class Invoice implements AutoCloseable { int total() { return 2; } public void close() {} }"),
            ("Boom", "class Boom extends RuntimeException { int total() { return 3; } }"),
            ("Helper", "class Helper { static int total() { return 4; } }"),
            ("Item", "class Item { static int total() { return 5; } }"),
            ("Base", "class Base { Invoice Item; Invoice item; }"),
            ("Box", "record Box(Invoice inner) {}"),
        ] {
            fs::write(tmp.path().join(format!("{file}.java")), source).unwrap();
        }
        let graph = run_pipeline(
            tmp.path(),
            None,
            PipelineOptions {
                skip_git: true,
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .graph;
        let targets: Vec<_> = graph
            .iter_relationships()
            .filter(|r| {
                r.rel_type == RelationshipType::Calls
                    && r.source_id.contains(":App.java")
                    && r.target_id.ends_with(":total")
            })
            .map(|r| &r.target_id)
            .collect();
        let expected = format!("Method:{owner}.java:total");
        assert!(
            targets.iter().all(|id| **id == expected),
            "{case}: {targets:?}, expected {expected} or no edge"
        );
        if required {
            assert_eq!(targets, [&expected], "{case}");
        }
    }
}

async fn total_edges(files: &[(&str, &str)]) -> Vec<(String, f64)> {
    edges_to(files, "total").await
}

/// CALLS edges from `shop/App.java` to any method named `name`.
async fn edges_to(files: &[(&str, &str)], name: &str) -> Vec<(String, f64)> {
    let tmp = tempfile::tempdir().unwrap();
    for (path, source) in files {
        let path = tmp.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    let graph = run_pipeline(
        tmp.path(),
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph;
    let mut edges: Vec<_> = graph
        .iter_relationships()
        .filter(|r| {
            r.rel_type == RelationshipType::Calls
                && r.source_id.contains("shop/App.java:")
                && r.target_id.ends_with(&format!(":{name}"))
        })
        .map(|r| (r.target_id.clone(), r.confidence))
        .collect();
    edges.sort_by(|a, b| a.0.cmp(&b.0));
    edges
}

/// Calls that 0.2.2 resolved and that the review found lost (P02 to P09,
/// P16). Expected owners checked with javac --release 21 and javap -c -p.
/// Each edge is required, at the stated confidence.
#[tokio::test]
async fn java_same_class_calls_are_required() {
    const ORDER: &str =
        "package shop; public class Order { public int total() { return 1; } public static int sum() { return 1; } }";
    const OWN: &str = "private int total() { return 1; } ";
    const OWN1: &str = "private int total(int x) { return x; } ";
    let class = |head: &str, body: &str| format!("package shop; {head} {{ {body} }}");
    let app = "public class App";
    let cases: Vec<(&str, String, &str, f64)> = vec![
        ("P00 same class", class(app, &format!("{OWN}int run() {{ return total(); }}")), "App", 0.85),
        ("P01 one parameter", class(app, &format!("{OWN1}int run() {{ return total(2); }}")), "App", 0.85),
        ("P02 implements Runnable", class("public class App implements Runnable", &format!("{OWN1}public void run() {{ total(2); }}")), "App", 0.85),
        // Thread is outside the index: an inherited overload stays possible.
        ("P03 extends Thread", class("public class App extends Thread", &format!("{OWN1}int go() {{ return total(2); }}")), "App", 0.5),
        ("P04 lambda", class(app, &format!("{OWN}Runnable run() {{ return () -> total(); }}")), "App", 0.85),
        ("P05 anonymous class", class(app, &format!("{OWN}Runnable run() {{ return new Runnable() {{ public void run() {{ total(); }} }}; }}")), "App", 0.85),
        ("P06 record", "package shop; public record App(int v) { int total() { return v; } int run() { return total(); } }".into(), "App", 0.85),
        ("P07 enum", "package shop; public enum App { A; int total() { return 1; } int run() { return total(); } }".into(), "App", 0.85),
        ("P08 interface default", "package shop; public interface App { default int total() { return 1; } default int run() { return total(); } }".into(), "App", 0.85),
        ("P09 static nested", class(app, "static class In { int total() { return 1; } int run() { return total(); } }"), "App", 0.85),
        ("P11 typed field", class(app, "Order item; int run() { return item.total(); }"), "Order", 0.85),
        ("P15 field in a lambda", class(app, "Order item; java.util.function.IntSupplier run() { return () -> item.total(); }"), "Order", 0.85),
        ("P16 overload", class(app, &format!("{OWN}private int total(int x) {{ return x; }} int run() {{ return total(); }}")), "App", 0.85),
    ];
    for (case, source, owner, confidence) in cases {
        let edges = total_edges(&[("shop/Order.java", ORDER), ("shop/App.java", &source)]).await;
        assert_eq!(
            edges,
            [(format!("Method:shop/{owner}.java:total"), confidence)],
            "{case}"
        );
    }
}

/// Scope traps around the restored lookups. Owners checked with
/// `javac --release 21` and `javap -c -p`: javap prints the qualifying type
/// (App, App$In, App$1); the expected owner is the class that declares the
/// method javac found. `None` means Code Explorer must abstain, including two
/// conservative abstentions where javac does bind (overload across files,
/// homonyms in one file).
#[tokio::test]
async fn java_enclosing_scope_lookups_follow_javac() {
    const BASE: &str = "package shop; public class Base { public int total() { return 7; } }";
    const OVER: &str = "package shop; public class Over { public int total(long x) { return 7; } }";
    type Case<'a> = (&'a str, &'a str, Option<(&'a str, f64)>);
    let cases: [Case; 8] = [
        // Inherited from an indexed superclass.
        ("inherited", "package shop; public class App extends Base { int run() { return total(); } }", Some(("Base", 0.85))),
        ("super call", "package shop; public class App extends Base { public int total() { return 1; } int run() { return super.total(); } }", Some(("Base", 0.85))),
        // The inner class inherits total(): javac binds to Base, not App.
        ("inner class inherits", "package shop; public class App { int total() { return 1; } class In extends Base { int run() { return total(); } } }", Some(("Base", 0.85))),
        ("anonymous subclass inherits", "package shop; public class App { int total() { return 1; } Object run() { return new Base() { int go() { return total(); } }; } }", Some(("Base", 0.85))),
        // Thread is outside the index and could declare total(): candidate.
        ("anonymous external", "package shop; public class App { int total() { return 1; } Thread run() { return new Thread() { public void run() { total(); } }; } }", Some(("App", 0.5))),
        // toString() of the anonymous class is Object's, not App's.

        // A record component declares an accessor that hides the outer method.
        ("record accessor", "package shop; public class App { int total() { return 1; } record R(int total) { int run() { return total(); } } }", None),
        // Same arity, different parameter types in two files: no guess.
        ("overload across files", "package shop; public class App extends Over { int total(int x) { return x; } int run() { return total(2); } }", None),
        // Two types of the file declare total(): one graph node for both.
        ("homonyms in one file", "package shop; public class App { int total() { return 1; } static class In { int total() { return 2; } int run() { return total(); } } }", None),
    ];
    for (case, app, expected) in cases {
        let edges = total_edges(&[
            ("shop/Base.java", BASE),
            ("shop/Over.java", OVER),
            ("shop/App.java", app),
        ])
        .await;
        let expected: Vec<_> = expected
            .map(|(owner, c)| (format!("Method:shop/{owner}.java:total"), c))
            .into_iter()
            .collect();
        assert_eq!(edges, expected, "{case}");
    }
}

/// Members follow JLS 8.4.8: a parameter type is what its own file binds the
/// name to, a package-access method is not inherited outside its package, a
/// static interface method is never inherited; a static import then applies.
/// Owners checked with javac --release 21, the run value and javap -c -p
/// (R1–R3: the three wrong 0.85 edges of the review; C1–C6: controls, C5–C6
/// comparing erasures; D1: a doubt left by a supertype outside the index).
#[tokio::test]
async fn java_members_follow_inheritance_rules_of_javac() {
    const P_ARG: (&str, &str) = ("p/Arg.java", "package p; public class Arg {}");
    const Q_ARG: (&str, &str) = ("q/Arg.java", "package q; public class Arg {}");
    const HELPERS: (&str, &str) = ("util/Helpers.java", "package util; public class Helpers { public static int count() { return 22; } public static int other() { return 23; } }");
    const BASE_P: (&str, &str) = ("a/Base.java", "package a; import p.Arg; public class Base { protected int total(Arg value) { return 11; } }");
    let app = |imports: &str, head: &str, body: &str| {
        format!("package shop; {imports} public class App {head} {{ {body} }}")
    };
    type Case<'a> = (
        &'a str,
        Vec<(&'a str, String)>,
        &'a str,
        Option<(&'a str, f64)>,
    );
    let own = |(p, s): (&'static str, &'static str)| (p, s.to_owned());
    let cases: Vec<Case> = vec![
        // javac calls Base.total(p.Arg) (11). App.total(q.Arg) is another
        // overload of the same arity: no guess.
        ("R1 homonymous parameter types", vec![own(P_ARG), own(Q_ARG), own(BASE_P),
            ("shop/App.java", app("import a.Base; import q.Arg;", "extends Base", "int total(Arg value) { return 21; } int run() { return total(new p.Arg()); }"))],
            "total", None),
        ("C1 same imported type overrides", vec![own(P_ARG), own(Q_ARG), own(BASE_P),
            ("shop/App.java", app("import a.Base; import p.Arg;", "extends Base", "protected int total(Arg value) { return 21; } int run() { return total(new p.Arg()); }"))],
            "total", Some(("shop/App.java", 0.85))),
        ("C2 qualified and imported names are one type", vec![own(P_ARG), own(Q_ARG),
            ("a/Base.java", "package a; public class Base { protected int total(p.Arg value) { return 11; } }".to_owned()),
            ("shop/App.java", app("import a.Base; import p.Arg;", "extends Base", "protected int total(Arg value) { return 21; } int run() { return total(new p.Arg()); }"))],
            "total", Some(("shop/App.java", 0.85))),
        // javac calls util.Helpers.count() (22): Base.count() is not a member.
        ("R2 package access from another package", vec![own(HELPERS),
            ("a/Base.java", "package a; public class Base { static int count() { return 12; } }".to_owned()),
            ("shop/App.java", app("import a.Base; import static util.Helpers.count;", "extends Base", "int run() { return count(); }"))],
            "count", Some(("util/Helpers.java", 0.85))),
        ("C3 package access in the same package", vec![own(HELPERS),
            ("shop/Base.java", "package shop; public class Base { static int count() { return 12; } }".to_owned()),
            ("shop/App.java", app("import static util.Helpers.count;", "extends Base", "int run() { return count(); }"))],
            "count", Some(("shop/Base.java", 0.85))),
        ("C4 protected from another package", vec![own(HELPERS),
            ("a/Base.java", "package a; public class Base { protected static int count() { return 12; } }".to_owned()),
            ("shop/App.java", app("import a.Base; import static util.Helpers.count;", "extends Base", "int run() { return count(); }"))],
            "count", Some(("a/Base.java", 0.85))),
        // javac calls util.Helpers.other() (23): HasStatic.other() is not inherited.
        ("R3 static interface method", vec![own(HELPERS),
            ("a/HasStatic.java", "package a; public interface HasStatic { static int other() { return 13; } }".to_owned()),
            ("shop/App.java", app("import a.HasStatic; import static util.Helpers.other;", "implements HasStatic", "int run() { return other(); }"))],
            "other", Some(("util/Helpers.java", 0.85))),
        // javac calls App.of(Object) (21): the method's own L, erased to
        // Object, hides the class's L (the Triple.of pattern); App hides Base.
        ("C5 generic static methods hide by erasure", vec![
            ("shop/Base.java", "package shop; public class Base<L> { static <L> int of(L x) { return 11; } }".to_owned()),
            ("shop/App.java", "package shop; public class App<L> extends Base<L> { static <L> int of(L x) { return 21; } int run() { return of(\"x\"); } }".to_owned())],
            "of", Some(("shop/App.java", 0.85))),
        // javac calls put(Number) on App (21): both type variables erase to Number.
        ("C6 bounded class type variables override", vec![
            ("shop/Base.java", "package shop; public class Base<T extends Number> { protected int put(T x) { return 11; } }".to_owned()),
            ("shop/App.java", "package shop; public class App<U extends Number> extends Base<U> { protected int put(U x) { return 21; } int run() { return put(null); } }".to_owned())],
            "put", Some(("shop/App.java", 0.85))),
        // javac calls App.total (21); Exception, outside the index, could
        // declare a member type String: a candidate, not a sure edge.
        ("D1 supertype outside the index", vec![
            ("shop/Base.java", "package shop; public class Base extends Exception { protected int total(String s) { return 11; } }".to_owned()),
            ("shop/App.java", app("", "extends Base", "protected int total(String s) { return 21; } int run() { return total(\"x\"); }"))],
            "total", Some(("shop/App.java", 0.5))),
    ];
    let mut wrong = Vec::new();
    for (case, files, name, expected) in cases {
        let files: Vec<(&str, &str)> = files.iter().map(|(p, s)| (*p, s.as_str())).collect();
        let edges = edges_to(&files, name).await;
        let expected: Vec<_> = expected
            .map(|(path, c)| (format!("Method:{path}:{name}"), c))
            .into_iter()
            .collect();
        if edges != expected {
            wrong.push(format!("{case}: got {edges:?}, expected {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Inside an anonymous `Object`, `toString()` is the anonymous class's own
/// member (inherited from Object), not the enclosing App's: no edge to App.
#[tokio::test]
async fn java_object_member_in_anonymous_class_is_not_the_outer_method() {
    const APP: &str = "package shop; public class App { public String toString() { return \"\"; } Object run() { return new Object() { int go() { return toString().length(); } }; } }";
    assert_eq!(edges_to(&[("shop/App.java", APP)], "toString").await, []);
}

/// Method members computed type by type (JLS 8.4.8): a concrete method
/// inherited from the superclass wins over a default method, an abstract one
/// does not, and a method overridden in a subinterface is not inherited. A
/// subclass does not inherit a private member type, nor a package-access one
/// of another package (JLS 8.5); member types of interfaces are public.
/// Fixtures shared by the graph test and the JDK oracle below. The result
/// printed by App identifies the implementation selected at run time.
type MemberCase = (
    &'static str,
    i32,
    Vec<(&'static str, &'static str)>,
    &'static str,
    Option<(&'static str, f64)>,
    Option<(&'static str, &'static str)>, // Grand.cost and Discount.cost descriptors
);

fn member_cases() -> Vec<MemberCase> {
    #[rustfmt::skip]
    let mut cases = vec![
        ("H1 a class method beats a default method", 11, vec![
            ("shop/Grand.java", "package shop; public class Grand { public int cost() { return 11; } }"),
            ("shop/Base.java", "package shop; public class Base extends Grand {}"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost() { return 22; } }"),
            ("shop/App.java", "package shop; public class App extends Base implements Discount { int run() { return cost(); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Grand.java", 0.85)), None),
        ("H2 class wins inside the superclass", 11, vec![
            ("shop/Grand.java", "package shop; public class Grand { public int cost() { return 11; } }"),
            ("shop/Base.java", "package shop; public class Base extends Grand implements Discount {}"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost() { return 22; } }"),
            ("shop/App.java", "package shop; public class App extends Base { int run() { return cost(); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Grand.java", 0.85)), None),
        ("H3 an abstract class method does not win", 33, vec![
            ("shop/Base.java", "package shop; public abstract class Base { public abstract int cost(); }"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost() { return 22; } }"),
            ("shop/App.java", "package shop; public abstract class App extends Base implements Discount { int run() { return cost(); } public static void main(String[] a) { System.out.println(new App() { public int cost() { return 33; } }.run()); } }"),
        ], "cost", None, None),
        ("H4 a sub-interface default overrides", 22, vec![
            ("shop/Discount.java", "package shop; public interface Discount { default int cost() { return 11; } }"),
            ("shop/Sale.java", "package shop; public interface Sale extends Discount { default int cost() { return 22; } }"),
            ("shop/App.java", "package shop; public class App implements Discount, Sale { int run() { return cost(); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Sale.java", 0.85)), None),
        ("H5 one default reached twice", 22, vec![
            ("shop/Discount.java", "package shop; public interface Discount { default int cost() { return 22; } }"),
            ("shop/Sale.java", "package shop; public interface Sale extends Discount {}"),
            ("shop/App.java", "package shop; public class App implements Sale, Discount { int run() { return cost(); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Discount.java", 0.85)), None),
        ("H6 private member type of the superclass", 31, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("a/Parent.java", "package a; public class Parent { private static class Arg extends p.Arg {} protected Arg make() { return new Arg(); } protected int total(Arg value) { return 31; } }"),
            ("shop/App.java", "package shop; import a.Parent; import p.Arg; public class App extends Parent { int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", None, None),
        ("H7 private member type as a bound", 31, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("a/Parent.java", "package a; public class Parent { private static class Arg extends p.Arg {} protected Arg make() { return new Arg(); } protected <T extends Arg> int total(T value) { return 31; } }"),
            ("shop/App.java", "package shop; import a.Parent; import p.Arg; public class App extends Parent { int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", None, None),
        ("H8 package-access member type of another package", 31, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("a/Parent.java", "package a; public class Parent { static class Arg extends p.Arg {} protected Arg make() { return new Arg(); } protected int total(Arg value) { return 31; } }"),
            ("shop/App.java", "package shop; import a.Parent; import p.Arg; public class App extends Parent { int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", None, None),
        ("H9 package-access member type of the same package", 42, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("shop/Parent.java", "package shop; public class Parent { static class Arg extends p.Arg {} protected Arg make() { return new Arg(); } protected int total(Arg value) { return 31; } }"),
            ("shop/App.java", "package shop; import p.Arg; public class App extends Parent { protected int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", Some(("shop/App.java", 0.85)), None),
        ("H10 protected member type is inherited", 42, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("a/Parent.java", "package a; public class Parent { protected static class Arg extends p.Arg {} protected Arg make() { return new Arg(); } protected int total(Arg value) { return 31; } }"),
            ("shop/App.java", "package shop; import a.Parent; import p.Arg; public class App extends Parent { protected int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", Some(("shop/App.java", 0.85)), None),
        ("H11 member type of an interface is public", 42, vec![
            ("p/Arg.java", "package p; public class Arg {}"),
            ("a/Priced.java", "package a; public interface Priced { class Arg extends p.Arg {} default Arg make() { return new Arg(); } default int total(Arg value) { return 31; } }"),
            ("shop/App.java", "package shop; import a.Priced; import p.Arg; public class App implements Priced { public int total(Arg value) { return 42; } int run() { return total(make()); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", Some(("shop/App.java", 0.85)), None),
        ("H12 class type argument not substituted (documented limit)", 52, vec![
            ("shop/Base.java", "package shop; public class Base<T> { protected int total(T value) { return 51; } }"),
            ("shop/App.java", "package shop; public class App extends Base<String> { @Override protected int total(String value) { return 52; } int run() { return total(\"article\"); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "total", None, None),
        ("H13 class varargs beats an array default", 11, vec![
            ("shop/Grand.java", "package shop; public class Grand { public int cost(int... parts) { return 11; } }"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost(int[] parts) { return 22; } }"),
            ("shop/App.java", "package shop; public class App extends Grand implements Discount { int run() { return cost(new int[] { 1, 2 }); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Grand.java", 0.85)), Some(("([I)I", "([I)I"))),
        ("H14 class array beats a varargs default", 11, vec![
            ("shop/Grand.java", "package shop; public class Grand { public int cost(int[] parts) { return 11; } }"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost(int... parts) { return 22; } }"),
            ("shop/App.java", "package shop; public class App extends Grand implements Discount { int run() { return cost(new int[] { 1, 2 }); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/Grand.java", 0.85)), Some(("([I)I", "([I)I"))),
        ("H15 declared array overrides inherited varargs", 42, vec![
            ("shop/Base.java", "package shop; public class Base { public int cost(int... parts) { return 31; } }"),
            ("shop/App.java", "package shop; public class App extends Base { @Override public int cost(int[] parts) { return 42; } int run() { return cost(new int[] { 1 }); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/App.java", 0.85)), None),
        ("H16 declared Object[] overrides generic varargs", 42, vec![
            ("shop/Base.java", "package shop; public class Base { public <T> int cost(T... parts) { return 31; } }"),
            ("shop/App.java", "package shop; public class App extends Base { @Override public int cost(Object[] parts) { return 42; } int run() { return cost(new Object[] { 1 }); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", Some(("shop/App.java", 0.85)), None),
        ("H17 int varargs and long array stay two overloads", 11, vec![
            ("shop/Grand.java", "package shop; public class Grand { public int cost(int... parts) { return 11; } }"),
            ("shop/Discount.java", "package shop; public interface Discount { default int cost(long[] parts) { return 22; } }"),
            ("shop/App.java", "package shop; public class App extends Grand implements Discount { int run() { return cost(new int[] { 1 }); } public static void main(String[] a) { System.out.println(new App().run()); } }"),
        ], "cost", None, Some(("([I)I", "([J)I"))),
    ];
    let mark = ("shop/Mark.java", "package shop; import java.lang.annotation.*; @Target(ElementType.TYPE_USE) public @interface Mark { String value() default \"\"; }");
    let grand = (
        "shop/Grand.java",
        "package shop; public class Grand { public int cost(int... parts) { return 11; } }",
    );
    let app = ("shop/App.java", "package shop; public class App extends Grand implements Discount { int checkout() { return cost(new int[]{3}); } public static void main(String[] args) { System.out.println(new App().checkout()); } }");
    for (label, discount, owner, descriptor) in [
        ("H18 annotated array", "package shop; public interface Discount { default int cost(int @Mark [] parts) { return 22; } }", Some(("shop/Grand.java", 0.85)), "([I)I"),
        ("H19 comment before brackets", "package shop; public interface Discount { default int cost(int /* total */ [] parts) { return 22; } }", Some(("shop/Grand.java", 0.85)), "([I)I"),
        ("H20 annotated brackets after the name", r#"package shop; public interface Discount { default int cost(int parts @Mark("[]") [/*[]*/]) { return 22; } }"#, Some(("shop/Grand.java", 0.85)), "([I)I"),
        ("H21 different array rank", "package shop; public interface Discount { default int cost(int @Mark [] parts @Mark []) { return 22; } }", None, "([[I)I"),
    ] {
        cases.push((label, 11, vec![mark, grand, ("shop/Discount.java", discount), app], "cost", owner, Some(("([I)I", descriptor))));
    }
    let annotated_grand = ("shop/Grand.java", "package shop; public class Grand { public int cost(int @Mark ... parts) { return 11; } public int plain() { return 5; } }");
    let array_default = (
        "shop/Discount.java",
        "package shop; public interface Discount { default int cost(int[] parts) { return 22; } }",
    );
    let annotated_app = ("shop/App.java", "package shop; public class App extends Grand implements Discount { int checkout() { return cost(new int[]{3}); } int other() { return plain(); } public static void main(String[] args) { App a = new App(); if (a.other() != 5) throw new AssertionError(); System.out.println(a.checkout()); } }");
    let files = vec![mark, annotated_grand, array_default, annotated_app];
    let expected = Some(("shop/Grand.java", 0.85));
    cases.push((
        "H22 annotation before ellipsis",
        11,
        files.clone(),
        "cost",
        expected,
        Some(("([I)I", "([I)I")),
    ));
    cases.push((
        "H23 other member beside annotated varargs",
        11,
        files,
        "plain",
        expected,
        None,
    ));
    cases.push(("H24 qualified annotations, comments and generic varargs", 31, vec![
        mark,
        ("shop/Grand.java", r#"package shop; public class Grand { public <T> int cost(int a, T @shop.Mark("...") [] @Mark("[]") /*...*/ ... parts) { return 31; } }"#),
        ("shop/Discount.java", "package shop; public interface Discount { default <T> int cost(int a, T[][] parts) { return 22; } }"),
        ("shop/App.java", "package shop; public class App extends Grand implements Discount { int checkout() { return cost(3); } public static void main(String[] args) { System.out.println(new App().checkout()); } }"),
    ], "cost", expected, Some(("(I[[Ljava/lang/Object;)I", "(I[[Ljava/lang/Object;)I"))));
    cases.push(("H25 different rank with annotated ellipsis", 11, vec![
        mark, annotated_grand,
        ("shop/Discount.java", "package shop; public interface Discount { default int cost(int[][] parts) { return 22; } }"),
        app,
    ], "cost", None, Some(("([I)I", "([[I)I"))));
    cases
}

#[tokio::test]
async fn damaged_parameter_list_never_selects_a_competing_declaration() {
    let files = [
        ("shop/Grand.java", "package shop; public class Grand { public int cost(int @@@ parts) { return 11; } }"),
        ("shop/Discount.java", "package shop; public interface Discount { default int cost(int[] parts) { return 22; } }"),
        ("shop/App.java", "package shop; public class App extends Grand implements Discount { int checkout() { return cost(new int[]{3}); } }"),
    ];
    assert!(edges_to(&files, "cost").await.is_empty());
}

#[tokio::test]
async fn java_class_methods_and_member_types_follow_javac() {
    let mut wrong = Vec::new();
    for (case, _, files, name, expected, _) in member_cases() {
        let edges = edges_to(&files, name).await;
        let expected: Vec<_> = expected
            .map(|(path, c)| (format!("Method:{path}:{name}"), c))
            .into_iter()
            .collect();
        if edges != expected {
            wrong.push(format!("{case}: got {edges:?}, expected {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Run explicitly with `cargo test -p code-explorer-ingest --test java_package_calls
/// javac_member_oracle -- --ignored --nocapture` on a machine with JDK 21+.
#[test]
#[ignore = "requires javac, java and javap supporting --release 21"]
fn javac_member_oracle() {
    use std::process::Command;

    fn output(command: &mut Command, case: &str) -> String {
        let result = command.output().expect("JDK command");
        assert!(
            result.status.success(),
            "{case}: {command:?}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }

    for (case, expected, files, _, _, descriptors) in member_cases() {
        let dir = tempfile::tempdir().unwrap();
        let mut javac = Command::new("javac");
        javac
            .current_dir(dir.path())
            .args(["--release", "21", "-d", "."]);
        for (path, source) in files {
            let file = dir.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, source).unwrap();
            javac.arg(path);
        }
        output(&mut javac, case);
        let value = output(
            Command::new("java")
                .current_dir(dir.path())
                .args(["-cp", ".", "shop.App"]),
            case,
        );
        assert_eq!(value.trim(), expected.to_string(), "{case}");
        if let Some((grand, discount)) = descriptors {
            for (class, expected) in [("shop.Grand", grand), ("shop.Discount", discount)] {
                let listing = output(
                    Command::new("javap").current_dir(dir.path()).args([
                        "-classpath",
                        ".",
                        "-s",
                        class,
                    ]),
                    case,
                );
                let mut lines = listing.lines().skip_while(|line| !line.contains(" cost("));
                lines.next().expect("cost declaration");
                let descriptor = lines
                    .next()
                    .unwrap()
                    .trim()
                    .strip_prefix("descriptor: ")
                    .unwrap();
                assert_eq!(descriptor, expected, "{case} {class}");
                println!("{case} {class}.cost {descriptor}");
            }
        }
        println!("{case} java={expected}");
    }
}
