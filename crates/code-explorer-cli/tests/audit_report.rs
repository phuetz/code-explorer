//! End-to-end tests of `code-explorer report --audit` / `--format html`.
//!
//! Each test builds a small git repository with a known shape — application
//! code, an embedded jQuery, a Designer file, a file that declares itself
//! generated, two authors — indexes it and generates the report with the real
//! binary. What the report must (and must not) contain is asserted on the
//! produced file, not on helper functions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const AUTHOR_ONE: (&str, &str) = (
    "Jeanne Verifiable",
    "jeanne.verifiable@societe-test.invalid",
);
const AUTHOR_TWO: (&str, &str) = (
    "Marcel Anonymisable",
    "marcel.anonymisable@societe-test.invalid",
);

fn test_binary() -> std::ffi::OsString {
    std::env::var_os("CODE_EXPLORER_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_code-explorer").into())
}

struct Fixture {
    root: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        Self::new_in(name, &std::env::temp_dir())
    }

    fn new_in(name: &str, parent: &Path) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = parent.join(format!("ce-audit-{name}-{}-{nonce}", std::process::id()));
        let home = root.join("explorer-home");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("Scripts")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let f = Self { root, home };
        f.git(&["init", "--quiet"], AUTHOR_ONE);
        // The index and the report live in the working tree.
        fs::write(
            f.root.join(".git/info/exclude"),
            ".codeexplorer/\nexplorer-home/\n*.html\n*.md\n",
        )
        .unwrap();
        f
    }

    fn git(&self, args: &[&str], who: (&str, &str)) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .env("GIT_AUTHOR_NAME", who.0)
            .env("GIT_AUTHOR_EMAIL", who.1)
            .env("GIT_COMMITTER_NAME", who.0)
            .env("GIT_COMMITTER_EMAIL", who.1)
            .output()
            .expect("git should run");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit(&self, message: &str, who: (&str, &str)) {
        self.git(&["add", "-A"], who);
        self.git(
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                message,
            ],
            who,
        );
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn explorer(&self, args: &[&str]) -> Output {
        let mut command = Command::new(test_binary());
        command
            .args(args)
            .env("CODE_EXPLORER_HOME", &self.home)
            .env_remove("GIT_CEILING_DIRECTORIES");
        // These fixtures exercise analytical inclusion/exclusion on a complete
        // graph. Indexing exclusion itself is covered by argon_generated_sources.
        if args.first() == Some(&"analyze") {
            command.arg("--include-generated");
        }
        command.output().expect("code-explorer should run")
    }

    fn explorer_ok(&self, args: &[&str]) -> String {
        let out = self.explorer(args);
        assert!(
            out.status.success(),
            "code-explorer {args:?} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn p(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const ORDERS_V1: &str = r#"namespace Shop
{
    public class Orders
    {
        public int Run(int x)
        {
            return Compute(x) + 1;
        }

        public int Compute(int x)
        {
            if (x > 10) { return x * 2; }
            if (x > 5) { return x * 3; }
            return x;
        }

        public int LegacyDiscount(int x)
        {
            return x - 1;
        }

        private int ForgottenHelper(int x)
        {
            return x + 7;
        }

        public System.Func<int, int> Factory()
        {
            return Wrapped;
        }

        private int Wrapped(int x)
        {
            return x + 5;
        }
    }
}
"#;

const JQUERY: &str = r#"/*! jQuery v1.10.2 | (c) 2005, 2013 jQuery Foundation, Inc. | jquery.org/license */
function jqInit() { return 1; }
function jqOther() { return jqInit(); }
function jqNeverCalledLibraryFunction() { return 3; }
"#;

const DESIGNER: &str = r#"//------------------------------------------------------------------------------
// <auto-generated>
//     This code was generated by a tool.
// </auto-generated>
//------------------------------------------------------------------------------
namespace Shop
{
    public partial class OrdersForm
    {
        private void DesignerUnusedInitializer() { }
    }
}
"#;

const OPENAPI: &str = r#"/*
 * Shop API
 * Generated by: https://github.com/openapitools/openapi-generator.git
 */
namespace Shop.Client
{
    public class ApiClient
    {
        public int GeneratedUnusedCall() { return 1; }
    }
}
"#;

const PRICING: &str =
    "namespace Shop { public class Pricing { public int Rate() { return 1; } } }\n";

/// A repository with three commits from two authors on `Orders.cs`, and a
/// `Pricing.cs` that only one author ever touches (an "exposed" file).
fn seeded(name: &str) -> Fixture {
    let f = Fixture::new(name);
    f.write("src/Orders.cs", ORDERS_V1);
    f.write("Scripts/jquery-1.10.2.js", JQUERY);
    f.write("src/OrdersForm.Designer.cs", DESIGNER);
    f.write("src/ApiClient.cs", OPENAPI);
    f.write("src/Pricing.cs", PRICING);
    f.commit("première version", AUTHOR_ONE);
    f.write(
        "src/Orders.cs",
        &ORDERS_V1.replace("return x - 1;", "return x - 2;"),
    );
    f.commit("correctif remise", AUTHOR_TWO);
    f.write(
        "src/Orders.cs",
        &ORDERS_V1
            .replace("x * 3", "x * 4")
            .replace("x - 1", "x - 3"),
    );
    f.write("src/Pricing.cs", &PRICING.replace("return 1", "return 2"));
    f.commit("évolution tarif", AUTHOR_ONE);
    f.write("src/Pricing.cs", &PRICING.replace("return 1", "return 3"));
    f.commit("tarif bis", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    f
}

fn report_html(f: &Fixture, extra: &[&str]) -> String {
    let out = f.root.join("audit.html");
    let mut args = vec!["report", "--path", f.root.to_str().unwrap()];
    let out_s = out.to_string_lossy().into_owned();
    args.extend(["--format", "html", "--output", &out_s]);
    args.extend_from_slice(extra);
    f.explorer_ok(&args);
    fs::read_to_string(&out).expect("the report file should exist")
}

fn dead_ids(f: &Fixture) -> serde_json::Value {
    let json = f.explorer_ok(&["report", "--path", &f.p(), "--audit", "--format", "json"]);
    serde_json::from_str(&json).expect("audit JSON should parse")
}

#[test]
fn html_report_is_self_contained_and_leaves_third_party_out() {
    let f = seeded("html");
    let html = report_html(&f, &[]);

    // One file, nothing external, no script.
    for forbidden in [
        "src=\"http",
        "href=\"http",
        "@import",
        "url(http",
        "<script",
        "<link",
    ] {
        assert!(!html.contains(forbidden), "ressource externe : {forbidden}");
    }
    assert!(html.contains("<html"), "a full HTML document");
    assert!(html.contains("Audit de code"), "cover title");

    // The third-party count is stated, and the excluded code is absent.
    assert!(
        html.contains("3 fichiers tiers exclus"),
        "mention attendue :\n{}",
        &html[html.find("Périmètre").unwrap_or(0)..][..1500.min(html.len())]
    );
    for out in [
        "jqNeverCalledLibraryFunction",
        "DesignerUnusedInitializer",
        "GeneratedUnusedCall",
    ] {
        assert!(!html.contains(out), "{out} est du code tiers/généré");
    }
    // The application's own dead candidate is listed, as something to confirm.
    assert!(
        html.contains("LegacyDiscount"),
        "candidat du code applicatif"
    );
    assert!(html.contains("à confirmer"));
    // Every section the mission asks for.
    for section in [
        "Périmètre",
        "Synthèse",
        "Points chauds",
        "Cycles de dépendance",
        "Couplage temporel",
        "Code mort",
        "Complexité cyclomatique",
        "Plan d'action",
        "Confirmés et à confirmer",
    ] {
        assert!(html.contains(section), "section absente : {section}");
    }
    // file:line and a reproduction command on the findings.
    assert!(html.contains("src/Orders.cs:"), "fichier:ligne attendu");
    assert!(
        html.contains("code-explorer cypher"),
        "commande de reproduction"
    );
    assert!(
        html.contains("git log --since="),
        "commande de reproduction des points chauds"
    );
}

#[test]
fn report_never_shows_an_author_name_email_or_local_path() {
    let f = seeded("privacy");
    let html = report_html(&f, &[]);
    let json = f.explorer_ok(&["report", "--path", &f.p(), "--audit", "--format", "json"]);

    // Ground truth from git itself, not from the constants above.
    let log = Command::new("git")
        .args(["log", "--format=%an%n%ae%n%cn%n%ce"])
        .current_dir(f.path())
        .output()
        .unwrap();
    let identities: Vec<String> = String::from_utf8_lossy(&log.stdout)
        .lines()
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect();
    assert!(identities.len() >= 4, "git should know both authors");
    for identity in identities {
        assert!(!html.contains(&identity), "fuite dans le HTML : {identity}");
        assert!(!json.contains(&identity), "fuite dans le JSON : {identity}");
    }
    for forbidden in ["Jeanne", "Marcel", "societe-test"] {
        assert!(!html.contains(forbidden) && !json.contains(forbidden));
    }

    // No absolute path of the machine that produced it.
    let root = f.p();
    assert!(!html.contains(&root), "chemin absolu dans le HTML");
    assert!(!json.contains(&root), "chemin absolu dans le JSON");
    assert!(!html.contains("/home/"), "chemin utilisateur dans le HTML");

    // The aggregate is there, though — and the "exposed file" row exists, so
    // the leak checks above cannot pass for lack of anything to leak.
    assert!(html.contains("identités d'auteurs"));
    let exposed = &json[json.find("\"exposed\"").expect("clé exposed")..];
    assert!(
        exposed.contains("src/Pricing.cs"),
        "fichier à propriétaire unique attendu"
    );
}

#[test]
fn include_third_party_restores_the_candidates_and_says_so() {
    let f = seeded("include");
    let default = dead_ids(&f);
    let default_total = default["dead_code"]["production_total"].as_u64().unwrap();

    let json = f.explorer_ok(&[
        "report",
        "--path",
        &f.p(),
        "--audit",
        "--format",
        "json",
        "--include-third-party",
    ]);
    let included: serde_json::Value = serde_json::from_str(&json).unwrap();
    let included_total = included["dead_code"]["production_total"].as_u64().unwrap();
    assert!(
        included_total >= default_total + 3,
        "les 3 fichiers tiers apportent des candidats : {default_total} -> {included_total}"
    );
    assert_eq!(included["scope"]["third_party_included"], true);
    assert_eq!(default["scope"]["third_party_included"], false);

    let html = report_html(&f, &["--include-third-party"]);
    assert!(
        html.contains("INCLUS"),
        "le rapport doit dire que les tiers sont inclus"
    );
    assert!(html.contains("jqNeverCalledLibraryFunction"));
}

#[test]
fn annotations_file_is_written_once_and_read_back() {
    let f = seeded("annotations");
    let ann = f.path().join(".codeexplorer/audit-annotations.json");
    assert!(!ann.exists());
    let _ = report_html(&f, &[]);
    assert!(ann.exists(), "squelette écrit au premier passage");
    let skeleton: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&ann).unwrap()).unwrap();
    let list = skeleton["annotations"].as_array().unwrap();
    assert!(
        list.iter().all(|a| a["status"] == "to_confirm"),
        "tout est « à confirmer » dans le squelette"
    );

    // The consultant confirms one candidate and rejects another.
    let audit = dead_ids(&f);
    let all = audit["dead_code"]["all"].as_array().unwrap();
    let id_of = |label: &str| -> String {
        all.iter()
            .find(|d| d["label"] == label)
            .unwrap_or_else(|| panic!("candidat {label} introuvable"))["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The name-mention indicator separates a method nothing else mentions from
    // one passed around as a delegate (the graph sees no call to either).
    let mentions =
        |label: &str| all.iter().find(|d| d["label"] == label).unwrap()["name_mentions"].as_u64();
    assert_eq!(mentions("LegacyDiscount"), Some(0));
    assert_eq!(mentions("Wrapped"), Some(1));
    let legacy = id_of("LegacyDiscount");
    let edited = serde_json::json!({
        "version": 1,
        "annotations": [
            {"id": legacy, "status": "confirmed", "note": "supprimable, vérifié avec l'équipe"},
            {"id": "DED-00000000", "status": "false_positive", "note": "ancien constat"}
        ]
    });
    fs::write(&ann, serde_json::to_string_pretty(&edited).unwrap()).unwrap();

    let html = report_html(&f, &[]);
    assert!(
        html.contains("supprimable, vérifié avec l'équipe"),
        "note relue"
    );
    assert!(html.contains("1 confirmés"), "décompte des confirmés");
    assert!(
        html.contains("1 annotations ne correspondent à aucun constat"),
        "annotation obsolète signalée"
    );
    // The file the consultant edited is never overwritten by a later run.
    let after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&ann).unwrap()).unwrap();
    assert_eq!(after, edited);

    // An invalid annotations file is an error, not silently ignored.
    fs::write(&ann, "{ pas du json").unwrap();
    let out = f.explorer(&[
        "report",
        "--path",
        &f.p(),
        "--format",
        "html",
        "--output",
        f.path().join("x.html").to_str().unwrap(),
    ]);
    assert!(!out.status.success(), "annotations invalides => échec");
}

#[test]
fn identifiers_are_stable_across_runs() {
    let f = seeded("stable");
    let a = dead_ids(&f);
    let b = dead_ids(&f);
    assert_eq!(a["dead_code"]["all"], b["dead_code"]["all"]);
    assert_eq!(a["hotspots"]["items"], b["hotspots"]["items"]);
}

#[test]
fn summary_report_without_git_history_gives_no_grade() {
    // Reviewer's case: a tarball without `.git` used to get "A / 100".
    // The archive is nested in an unrelated Git repository, with no Git ceiling.
    let parent = Fixture::new("parent");
    parent.write("parent.txt", "unrelated history");
    parent.commit("parent history", AUTHOR_ONE);
    let f = Fixture::new_in("nogit", parent.path());
    f.write("src/Orders.cs", ORDERS_V1);
    f.commit("v1", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p(), "--skip-git"]);
    fs::remove_dir_all(f.path().join(".git")).unwrap();

    let json = f.explorer_ok(&["report", "--path", &f.p(), "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        v["grade"], "N/A",
        "pas d'historique => pas de note : {json}"
    );
    assert!(v["score"].is_null());
    assert_eq!(v["history_available"], false);

    // The audit says it too, instead of inventing history-based findings.
    let audit = f.explorer_ok(&["report", "--path", &f.p(), "--audit", "--format", "json"]);
    let a: serde_json::Value = serde_json::from_str(&audit).unwrap();
    assert_eq!(a["meta"]["history"]["available"], false);
    assert_eq!(a["meta"]["history"]["commits_total"], 0);
    assert_eq!(a["meta"]["history"]["commits_in_window"], 0);
    assert_eq!(a["meta"]["history"]["last_commit_date"], "");
    assert_eq!(a["hotspots"]["available"], false);
}

#[test]
fn coverage_and_git_commands_mention_the_exclusion() {
    let f = seeded("mention");
    let cov = f.explorer_ok(&["coverage", "--path", &f.p(), "--json"]);
    let v: serde_json::Value = serde_json::from_str(&cov).unwrap();
    assert_eq!(v["thirdParty"]["excludedFiles"], 3, "{cov}");
    assert!(v["thirdParty"]["mention"]
        .as_str()
        .unwrap()
        .contains("fichiers tiers exclus"));

    let inc = f.explorer_ok(&[
        "coverage",
        "--path",
        &f.p(),
        "--json",
        "--include-third-party",
    ]);
    let v: serde_json::Value = serde_json::from_str(&inc).unwrap();
    assert_eq!(v["thirdParty"]["excludedFiles"], 0);
    assert_eq!(v["thirdParty"]["included"], true);

    // hotspots: the vendored file is left out of the list, and the JSON array
    // keeps its shape (the mention goes to stderr).
    let out = f.explorer(&["hotspots", "--path", &f.p(), "--since", "3650", "--json"]);
    assert!(out.status.success());
    let hot: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = hot
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"src/Orders.cs"), "{paths:?}");
    assert!(!paths.iter().any(|p| p.contains("jquery")), "{paths:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("fichiers tiers exclus"));
}

#[test]
fn unknown_format_is_refused() {
    let f = seeded("badformat");
    let out = f.explorer(&["report", "--path", &f.p(), "--format", "docx"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Format inconnu"));
}

// ─── Exclusion only on proof (reviewer's false negatives, 08/10/2026) ─────

/// Four hand-written files a naive classifier would set aside, one proven
/// vendored library, one library proven by `packages.config` alone.
fn adversarial(name: &str) -> Fixture {
    let f = Fixture::new(name);
    let body = |class: &str, method: &str| {
        format!("class {class} {{ public int {method}(int x) {{ if (x < 0) return 0; return x * 20 / 100; }} }}\n")
    };
    f.write(
        "src/ControlService.cs",
        &body("ControlService", "ComputeControl"),
    );
    // A comment that tells people to leave a value alone.
    f.write(
        "src/ManualService.cs",
        &format!(
            "// Do not edit the tax rates without approval from the finance team.\n{}",
            body("ManualService", "ComputeTax")
        ),
    );
    // A comment that mentions generated code in a negative.
    f.write(
        "src/GeneratedWarning.cs",
        &format!(
            "// This is handwritten code, not generated code.\n{}",
            body("GeneratedWarning", "ComputeWarning")
        ),
    );
    // A business script whose name starts like a library.
    f.write(
        "Scripts/bootstrap-customer.js",
        "function StartCustomerProcess(c) { if (c) { return c.id; } return 0; }\n",
    );
    // The Sonar case: a comment in the body about another class.
    f.write(
        "its/Fixture/Program.cs",
        "using System;\nclass Program\n{\n    static void Main()\n    {\n        // The foo class is generated by the source generator.\n        Console.WriteLine(1);\n    }\n    static void IntentionallyEmpty() { }\n}\n",
    );
    // Proven vendored: a known library banner in a conventional folder.
    f.write("Scripts/jquery-1.10.2.js", JQUERY);
    // Proven by packages.config only: no banner, the id names the library.
    f.write(
        "packages.config",
        "<?xml version=\"1.0\"?>\n<packages>\n  <package id=\"Modernizr\" version=\"2.6.2\" />\n</packages>\n",
    );
    f.write(
        "Scripts/modernizr-2.6.2.js",
        "function modernizrDetect() { return 1; }\n",
    );
    f.write(
        "Scripts/modernizr-checkout.js",
        "function checkoutDetect() { return 2; }\n",
    );
    // Reviewer, reprise 1: business data on one long line, then logic.
    f.write(
        "Scripts/tax-table.js",
        &format!(
            "var rates = [{}];\nfunction GetCustomerRate(id) {{ if (id < 0) {{ return 0; }} return rates[id]; }}\n",
            "1.25,".repeat(300)
        ),
    );
    // Reviewer, reprise 1: the client's own versioned, licensed `/*!` header.
    f.write(
        "Scripts/customer-license.js",
        "/*! Acme Customer Portal v1.2.3 | MIT License */\nfunction CalculateCustomerDiscount(total) { if (total > 100) { return total * 0.9; } return total; }\n",
    );
    f.commit("fixtures adverses", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    f
}

fn dead_labels(audit: &serde_json::Value) -> Vec<String> {
    let mut v: Vec<String> = audit["dead_code"]["all"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["label"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn handwritten_code_is_never_set_aside_on_a_name_or_a_comment() {
    let f = adversarial("adversarial");
    let audit = dead_ids(&f);
    let labels = dead_labels(&audit);
    for own in [
        "ComputeControl",
        "ComputeTax",
        "ComputeWarning",
        "StartCustomerProcess",
        "IntentionallyEmpty",
        "checkoutDetect",
        "GetCustomerRate",
        "CalculateCustomerDiscount",
    ] {
        assert!(
            labels.contains(&own.to_string()),
            "{own} est du code du client : {labels:?}"
        );
    }
    // What is proven stays out: the jQuery banner, the packages.config id.
    for third in ["jqNeverCalledLibraryFunction", "modernizrDetect"] {
        assert!(
            !labels.contains(&third.to_string()),
            "{third} est prouvé tiers : {labels:?}"
        );
    }
    let files: Vec<&str> = audit["scope"]["third_party_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        files,
        vec!["Scripts/jquery-1.10.2.js", "Scripts/modernizr-2.6.2.js"]
    );
    // Each exclusion says what proved it.
    let reasons: Vec<&str> = audit["scope"]["third_party_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["reason"].as_str().unwrap())
        .collect();
    assert!(reasons[0].contains("jquery"), "{reasons:?}");
    assert!(reasons[1].contains("packages.config"), "{reasons:?}");
}

#[test]
fn the_report_lists_every_excluded_file_with_its_proof() {
    let f = adversarial("listing");
    let html = report_html(&f, &[]);
    assert!(html.contains("2 fichiers tiers exclus"));
    assert!(html.contains("Scripts/jquery-1.10.2.js"));
    assert!(html.contains("Scripts/modernizr-2.6.2.js"));
    assert!(html.contains("packages.config"), "la preuve est affichée");
    assert!(html.contains("Indice constaté"), "colonne des indices");
    // …and not the files that were not proven.
    let annex = &html[html.find("Annexe B").expect("annexe B")..];
    assert!(!annex[..annex.find("Annexe C").unwrap()].contains("bootstrap-customer"));
}

#[test]
fn include_file_and_exclude_file_let_the_consultant_correct_the_scope() {
    let f = adversarial("override");
    let run = |extra: &[&str]| -> serde_json::Value {
        let mut args = vec![
            "report",
            "--path",
            f.root.to_str().unwrap(),
            "--audit",
            "--format",
            "json",
        ];
        args.extend_from_slice(extra);
        serde_json::from_str(&f.explorer_ok(&args)).unwrap()
    };
    // Put one proven file back, without bringing the other one back.
    let kept = run(&["--include-file", "Scripts/jquery-1.10.2.js"]);
    let labels = dead_labels(&kept);
    assert!(labels.contains(&"jqNeverCalledLibraryFunction".to_string()));
    assert!(!labels.contains(&"modernizrDetect".to_string()));
    // Set one unproven file aside: listed as a decision, gone from the findings.
    let dropped = run(&["--exclude-file", "src/ManualService.cs"]);
    assert!(!dead_labels(&dropped).contains(&"ComputeTax".to_string()));
    let entry = dropped["scope"]["third_party_files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["path"] == "src/ManualService.cs")
        .expect("la décision est listée");
    assert_eq!(entry["kind"], "declared");
    assert!(entry["reason"]
        .as_str()
        .unwrap()
        .contains("décision du consultant"));
    // The repository file says the same, and is read automatically.
    fs::create_dir_all(f.path().join(".codeexplorer")).unwrap();
    fs::write(
        f.path().join(".codeexplorer/third-party.json"),
        r#"{"keep":["scripts/"],"drop":["src/GeneratedWarning.cs"]}"#,
    )
    .unwrap();
    let configured = run(&[]);
    let labels = dead_labels(&configured);
    assert!(
        labels.contains(&"modernizrDetect".to_string()),
        "keep: scripts/ remet tout Scripts/"
    );
    assert!(!labels.contains(&"ComputeWarning".to_string()));
}

#[test]
fn an_annotation_cannot_put_an_external_link_in_the_report() {
    let f = seeded("extlink");
    let audit = dead_ids(&f);
    let all = audit["dead_code"]["all"].as_array().unwrap();
    let id = all.iter().find(|d| d["label"] == "LegacyDiscount").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ann = f.path().join("ann.json");
    fs::write(
        &ann,
        serde_json::json!({"annotations": [{
            "id": id, "status": "confirmed",
            "note": "voir [le schéma](https://example.org/architecture.png) et ![img](http://example.org/x.png)"
        }]})
        .to_string(),
    )
    .unwrap();
    let html = report_html(&f, &["--annotations", ann.to_str().unwrap()]);
    assert!(html.contains("le schéma"), "le texte de la note reste");
    assert!(
        html.contains("Notes à relire avant remise"),
        "adresses signalées"
    );
    for forbidden in ["href=\"http", "src=\"http", "<a href=\"https", "<img"] {
        assert!(!html.contains(forbidden), "lien externe : {forbidden}");
    }
}

// ─── Evidence behind each suspicion (reviewer: calls and delegates) ───────

#[test]
fn dead_code_candidates_are_sorted_by_the_evidence_the_sources_give() {
    let f = seeded("evidence");
    let audit = dead_ids(&f);
    let all = audit["dead_code"]["all"].as_array().unwrap();
    let evidence = |label: &str| -> String {
        all.iter()
            .find(|d| d["label"] == label)
            .unwrap_or_else(|| panic!("{label}"))["evidence"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // Private, never mentioned elsewhere: the only thing the sources back.
    assert_eq!(evidence("ForgottenHelper"), "strong");
    // Public and never mentioned: could be API.
    assert_eq!(evidence("LegacyDiscount"), "medium");
    // Private but passed as a delegate (`return Wrapped;`): the graph missed it.
    assert_eq!(evidence("Wrapped"), "weak");
    // The list and the plan put the proven one first.
    assert_eq!(audit["dead_code"]["items"][0]["label"], "ForgottenHelper");
    assert_eq!(audit["dead_code"]["strong"], 1);
    let html = report_html(&f, &[]);
    assert!(
        html.contains("preuve forte") || html.contains("forte"),
        "colonne Preuve"
    );
    assert!(html.contains("faible (nom cité 1 fois ailleurs)"));
}

#[test]
fn a_cycle_the_code_proves_edge_by_edge_is_marked_verified() {
    let f = Fixture::new("cycles");
    f.write(
        "src/Cyc.cs",
        "class Cyc\n{\n    public int Ping(int n)\n    {\n        if (n > 0) { return Pong(n - 1); }\n        return 0;\n    }\n\n    public int Pong(int n)\n    {\n        return Ping(n);\n    }\n}\n",
    );
    f.commit("cycles", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    let items = audit["cycles"]["items"].as_array().unwrap();
    let find = |needle: &str| {
        items
            .iter()
            .find(|c| c["members"].to_string().contains(needle))
            .unwrap_or_else(|| panic!("cycle {needle} absent : {items:?}"))
    };
    let pingpong = find("Ping");
    assert_eq!(pingpong["verified"], true, "{pingpong}");
    assert!(pingpong["verification"]
        .as_str()
        .unwrap()
        .contains("arêtes retrouvées"));
    assert!(pingpong["verification"]
        .as_str()
        .unwrap()
        .contains("arêtes retrouvées"));
    // The plan says the cycle exists, never that it is a defect…
    let actions = audit["actions"].to_string();
    assert!(
        actions.contains("appels sont retrouvés dans le code"),
        "{actions}"
    );
    assert!(!actions.contains("Casser"), "{actions}");

    // …and a consultant's `false_positive` takes it out of the plan.
    let id = pingpong["id"].as_str().unwrap();
    let ann = f.path().join("cycle-annotations.json");
    fs::write(
        &ann,
        serde_json::json!({"annotations": [
            {"id": id, "status": "false_positive", "note": "récursion voulue"}
        ]})
        .to_string(),
    )
    .unwrap();
    let json = f.explorer_ok(&[
        "report",
        "--path",
        &f.p(),
        "--audit",
        "--format",
        "json",
        "--annotations",
        ann.to_str().unwrap(),
    ]);
    let annotated: serde_json::Value = serde_json::from_str(&json).unwrap();
    let cycle = &annotated["cycles"]["items"][0];
    assert_eq!(cycle["status"], "false_positive");
    let actions = annotated["actions"].to_string();
    assert!(
        !actions.contains("appels sont retrouvés dans le code"),
        "{actions}"
    );
    assert!(
        !actions.contains(id),
        "l'identifiant rejeté ne figure plus au plan"
    );
}

#[test]
fn a_file_edited_after_indexing_cannot_be_verified_by_a_comment() {
    // Reviewer, reprise 1: the call is replaced by a comment that still
    // contains its text; before re-indexing the cycle stayed "verified".
    let f = Fixture::new("stale");
    f.write(
        "src/Cyc.cs",
        "class Cyc\n{\n    public int Ping(int n)\n    {\n        if (n > 0) { return Pong(n - 1); }\n        return 0;\n    }\n\n    public int Pong(int n)\n    {\n        return Ping(n);\n    }\n}\n",
    );
    f.commit("cycle", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let fresh = dead_ids(&f);
    assert_eq!(fresh["cycles"]["items"][0]["verified"], true);
    assert_eq!(fresh["index"]["modified_total"], 0);

    f.write(
        "src/Cyc.cs",
        "class Cyc\n{\n    public int Ping(int n)\n    {\n        if (n > 0) { return 0; /* Pong(n - 1) was removed */ }\n        return 0;\n    }\n\n    public int Pong(int n)\n    {\n        return Ping(n);\n    }\n}\n",
    );
    let stale = dead_ids(&f);
    assert_eq!(stale["index"]["modified_total"], 1, "{}", stale["index"]);
    assert_eq!(stale["index"]["modified_files"][0], "src/Cyc.cs");
    let cycle = &stale["cycles"]["items"][0];
    assert_eq!(cycle["verified"], false, "{cycle}");
    let why = cycle["verification"].as_str().unwrap();
    assert!(why.contains("modifié depuis l'indexation"), "{why}");
    let html = report_html(&f, &[]);
    assert!(
        html.contains("Index périmé"),
        "avertissement dans le rapport"
    );
    assert!(!html.contains("<strong>appels retrouvés dans le code</strong>"));

    // Re-indexed, the call is gone and so is the cycle.
    f.explorer_ok(&["analyze", &f.p(), "--force"]);
    let reindexed = dead_ids(&f);
    assert_eq!(reindexed["index"]["modified_total"], 0);
    assert!(reindexed["cycles"]["items"].as_array().unwrap().is_empty());
}

#[test]
fn dead_code_evidence_is_withheld_for_a_file_edited_since_indexing() {
    let f = seeded("stale-dead");
    let label = "ForgottenHelper";
    let before = dead_ids(&f);
    let ev = |a: &serde_json::Value| {
        a["dead_code"]["all"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["label"] == label)
            .unwrap()["evidence"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(ev(&before), "strong");
    let path = f.path().join("src/Orders.cs");
    let edited = fs::read_to_string(&path).unwrap() + "\n// touched after indexing\n";
    fs::write(&path, edited).unwrap();
    assert_eq!(ev(&dead_ids(&f)), "unchecked");
}

#[test]
fn status_does_not_call_an_index_without_a_graph_snapshot_indexed() {
    // Reviewer's case: an `analyze` cut short leaves the metadata but no graph.
    let f = seeded("status");
    let status = |dir: &Path| -> String {
        let out = Command::new(test_binary())
            .arg("status")
            .current_dir(dir)
            .env("CODE_EXPLORER_HOME", &f.home)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(status(f.path()).contains("Status: INDEXED"));
    fs::remove_file(f.path().join(".codeexplorer/graph.bin")).unwrap();
    let after = status(f.path());
    assert!(after.contains("Status: NOT INDEXED"), "{after}");
    assert!(!after.contains("Status: INDEXED"), "{after}");
}

// ─── Reprise 2: manifests prove what they declare, no more ────────────────

#[test]
fn libman_declares_its_files_and_not_the_clients_scripts_beside_them() {
    // Reviewer, reprise 2: LibMan copies only `jquery.min.js` into `Scripts/`,
    // where the client keeps `customer-pricing.js`.
    let f = Fixture::new("libman");
    f.write(
        "libman.json",
        r#"{"version":"1.0","defaultProvider":"cdnjs","libraries":[{"library":"jquery@3.7.1","destination":"Scripts/","files":["jquery.min.js"]}]}"#,
    );
    f.write(
        "Scripts/jquery.min.js",
        "/*! jQuery v3.7.1 */\nfunction jqUnused(){return 0;}\n",
    );
    f.write(
        "Scripts/customer-pricing.js",
        "// Tarifs maintenus par le client\nfunction GetClientPrice(total) { if (total > 100) return total * 0.9; return total; }\n",
    );
    f.commit("libman", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    let labels = dead_labels(&audit);
    assert!(labels.contains(&"GetClientPrice".to_string()), "{labels:?}");
    assert!(!labels.contains(&"jqUnused".to_string()), "{labels:?}");
    let excluded = audit["scope"]["third_party_files"].as_array().unwrap();
    assert_eq!(excluded.len(), 1, "{excluded:?}");
    assert_eq!(excluded[0]["path"], "Scripts/jquery.min.js");
    assert!(excluded[0]["reason"]
        .as_str()
        .unwrap()
        .contains("libman.json"));
}

#[test]
fn a_cycle_through_an_external_receiver_is_not_proven() {
    // Reviewer, reprise 2: `service.Next(n)` is System.Random.Next, there is no
    // `Ping <-> Next` cycle inside `Calculator`.
    let f = Fixture::new("receiver");
    f.write(
        "src/Calculator.cs",
        "class Calculator\n{\n private System.Random service = new System.Random();\n public int Ping(int n)\n {\n  return service.Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n",
    );
    f.commit("calculator", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    let items = audit["cycles"]["items"].as_array().unwrap();
    assert!(
        items.is_empty(),
        "external receivers must not form local cycles: {items:?}"
    );
    assert!(!audit["actions"]
        .to_string()
        .contains("appels sont retrouvés dans le code"));
}

#[test]
fn a_file_added_after_indexing_suspends_every_proof() {
    // Reviewer, reprise 2: `Use.cs` is added after the indexing and calls
    // `Legacy`; the report kept "strong, mentioned nowhere".
    let f = Fixture::new("added");
    f.write(
        "src/Calculator.cs",
        "partial class Calculator\n{\n    private int Legacy(int n)\n    {\n        if (n < 0) return 0;\n        return n * 2;\n    }\n}\n",
    );
    f.write(
        "src/Cyc.cs",
        "class Cyc\n{\n    public int Ping(int n)\n    {\n        if (n > 0) { return Pong(n - 1); }\n        return 0;\n    }\n\n    public int Pong(int n)\n    {\n        return Ping(n);\n    }\n}\n",
    );
    f.commit("calculator", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let evidence = |a: &serde_json::Value| {
        a["dead_code"]["all"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["label"] == "Legacy")
            .unwrap()["evidence"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let before = dead_ids(&f);
    assert_eq!(evidence(&before), "strong");
    assert_eq!(before["index"]["added_total"], 0);
    assert_eq!(before["cycles"]["items"][0]["verified"], true);

    f.write(
        "src/Use.cs",
        "partial class Calculator { public int Run(int n) { return Legacy(n); } }\n",
    );
    let after = dead_ids(&f);
    assert_eq!(after["index"]["added_total"], 1, "{}", after["index"]);
    assert_eq!(after["index"]["added_files"][0], "src/Use.cs");
    assert_eq!(evidence(&after), "unchecked", "plus de preuve forte");
    assert_eq!(after["dead_code"]["strong"], 0);
    let cycle = &after["cycles"]["items"][0];
    assert_eq!(cycle["verified"], false, "{cycle}");
    assert!(cycle["verification"]
        .as_str()
        .unwrap()
        .contains("ajouté(s)"));
    let actions = after["actions"].to_string();
    assert!(
        !actions.contains("Examiner les candidats au code mort à preuve forte"),
        "{actions}"
    );
    let html = report_html(&f, &[]);
    assert!(
        html.contains("fichiers ajoutés"),
        "avertissement dans le rapport"
    );

    // After re-indexing the call across the partial class is resolved, so
    // `Legacy` is no longer a dead-code candidate at all.
    f.explorer_ok(&["analyze", &f.p(), "--force"]);
    let reindexed = dead_ids(&f);
    assert_eq!(reindexed["index"]["added_total"], 0);
    assert!(
        reindexed["dead_code"]["all"]
            .as_array()
            .unwrap()
            .iter()
            .all(|candidate| candidate["label"] != "Legacy"),
        "resolved partial call must not leave Legacy as a dead-code candidate"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_analyze_does_not_leave_a_current_looking_status() {
    // Reviewer, reprise 2: `analyze --force` died on the (read-only) global
    // state, yet `status` said "up-to-date" over the old graph.
    use std::os::unix::fs::PermissionsExt;
    let f = seeded("failed-analyze");
    let status = |f: &Fixture| -> String {
        let out = Command::new(test_binary())
            .arg("status")
            .current_dir(f.path())
            .env("CODE_EXPLORER_HOME", &f.home)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(status(&f).contains("Index is up-to-date"), "{}", status(&f));
    // A new commit, then the global state becomes read-only.
    f.write(
        "src/Added.cs",
        "class Added { public int G(int x) { return x; } }\n",
    );
    f.commit("deuxième commit", AUTHOR_ONE);
    let set_mode = |mode: u32| {
        fn walk(p: &Path, mode: u32) {
            if let Ok(rd) = fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path, mode);
                    }
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
                }
            }
        }
        walk(&f.home, mode);
        fs::set_permissions(&f.home, fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o555);
    let out = f.explorer(&["analyze", &f.p(), "--force"]);
    set_mode(0o755);
    assert!(
        !out.status.success(),
        "l'indexation doit échouer sur un état en lecture seule"
    );
    let after = status(&f);
    assert!(
        !after.contains("Index is up-to-date"),
        "un index dont la dernière analyse a échoué n'est pas à jour :\n{after}"
    );
    assert!(
        after.contains("stale") || after.contains("INCOMPLETE"),
        "{after}"
    );
}

#[test]
fn redact_notes_leaves_no_address_in_the_final_document() {
    // Reviewer, reprise 2: addresses typed in a note stay readable. With
    // `--redact-notes` the document carries none.
    let f = seeded("redact");
    let audit = dead_ids(&f);
    let id = audit["dead_code"]["all"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["label"] == "LegacyDiscount")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ann = f.path().join("ann.json");
    fs::write(
        &ann,
        serde_json::json!({"annotations": [{
            "id": id, "status": "confirmed",
            "note": "validé avec reviewer@example.invalid, spécification sur https://wiki.client.example/remises"
        }]})
        .to_string(),
    )
    .unwrap();
    let has_address =
        |html: &str| html.contains("@client.example") || html.contains("wiki.client.example");
    let plain = report_html(&f, &["--annotations", ann.to_str().unwrap()]);
    assert!(
        has_address(&plain),
        "sans l'option, la note est reproduite telle quelle"
    );
    let redacted = report_html(
        &f,
        &["--annotations", ann.to_str().unwrap(), "--redact-notes"],
    );
    assert!(!has_address(&redacted), "adresse restante");
    assert!(redacted.contains("(adresse retirée)"));
    assert!(
        redacted.contains("validé avec"),
        "le reste de la note est conservé"
    );
    assert!(
        !redacted.contains("Notes à relire avant remise"),
        "plus rien à relire"
    );
}

// ─── Reprise 3: a mention is not a banner, a type name is not a type ─────

#[test]
fn a_sentence_naming_lodash_does_not_set_a_business_script_aside() {
    // Reviewer, reprise 2: a remark that opens with a library's name.
    let f = Fixture::new("lodash");
    f.write(
        "Scripts/customer-pricing.js",
        "// Lodash is not used in this handwritten pricing module.\nfunction CalculateCustomerPrice(total) { if (total > 100) return total * 0.9; return total; }\n",
    );
    f.commit("lodash", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    assert_eq!(audit["scope"]["files_analyzed"], 1, "{}", audit["scope"]);
    assert_eq!(audit["scope"]["third_party_total"], 0);
    assert!(dead_labels(&audit).contains(&"CalculateCustomerPrice".to_string()));
}

fn cycle_fixture(name: &str, file: &str, code: &str) -> serde_json::Value {
    let f = Fixture::new(name);
    f.write(file, code);
    f.commit(name, AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    dead_ids(&f)
}

#[test]
fn a_system_type_is_not_the_local_class_with_the_same_short_name() {
    // Reviewer, reprise 2: `System.Random service` and a local class `Random`.
    let audit = cycle_fixture(
        "namespace-collision",
        "src/Random.cs",
        "class Random\n{\n private System.Random service = new System.Random();\n public int Ping(int n)\n {\n  return service.Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n",
    );
    let items = audit["cycles"]["items"].as_array().unwrap();
    assert!(
        items.is_empty(),
        "the typed resolver must reject the false cycle: {items:?}"
    );
}

#[test]
fn a_local_delegate_hides_the_method_it_is_named_after() {
    // Reviewer, reprise 2: `Func<int,int> Next` in `Ping`; `Next(n)` calls it.
    let audit = cycle_fixture(
        "delegate-shadow",
        "src/Calculator.cs",
        "class Calculator\n{\n public int Ping(int n)\n {\n  System.Func<int, int> Next = x => x + 1;\n  return Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n",
    );
    let items = audit["cycles"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["verified"], false, "{}", items[0]);
    let why = items[0]["verification"].as_str().unwrap();
    assert!(why.contains("variable locale"), "{why}");
}

// ─── Reprise 4: the version is the library's, a variable is not a class ──

#[test]
fn a_version_that_belongs_to_the_product_does_not_make_a_library_banner() {
    // Reviewer, reprise 3: `release 1.2.3` is Acme's, not Lodash's.
    let f = Fixture::new("lodash-compat");
    f.write(
        "Scripts/customer-checkout.js",
        "// Lodash compatibility layer for Acme checkout release 1.2.3, MIT license.\nfunction CalculateCustomerPrice(total) { if (total>100) return total*0.9; return total; }\n",
    );
    f.commit("lodash-compat", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    assert_eq!(audit["scope"]["files_analyzed"], 1, "{}", audit["scope"]);
    assert_eq!(audit["scope"]["third_party_total"], 0);
    assert!(dead_labels(&audit).contains(&"CalculateCustomerPrice".to_string()));
}

#[test]
fn a_variable_named_like_the_class_does_not_prove_a_static_call() {
    // Reviewer, reprise 3: `System.Random Calculator`, then `Calculator.Next(n)`
    // calls `System.Random.Next`, not the local method. Compiles in C#.
    let audit = cycle_fixture(
        "class-name-local",
        "src/Calculator.cs",
        "class Calculator\n{\n public int Ping(int n)\n {\n  System.Random Calculator = new System.Random();\n  return Calculator.Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n",
    );
    let items = audit["cycles"]["items"].as_array().unwrap();
    assert!(
        items.is_empty(),
        "the typed resolver must reject the false cycle: {items:?}"
    );
}

// ─── Reprise 5: the generated text promises only what the contract covers ─

#[test]
fn the_generated_report_states_its_conditions_and_its_uncovered_cases() {
    let f = Fixture::new("wording");
    f.write("Scripts/jquery-1.10.2.js", JQUERY);
    f.write(
        "src/Cyc.cs",
        "class Cyc\n{\n    public int Ping(int n)\n    {\n        if (n > 0) { return Pong(n - 1); }\n        return 0;\n    }\n\n    public int Pong(int n)\n    {\n        return Ping(n);\n    }\n}\n",
    );
    f.commit("cycle", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let html = report_html(&f, &[]);
    // A verified cycle and an excluded file are both in this report.
    assert!(
        html.contains("<strong>appels retrouvés dans le code</strong>"),
        "cycle"
    );
    assert!(html.contains("Scripts/jquery-1.10.2.js"), "fichier écarté");
    // No unconditional label.
    for banned in [
        "existence prouvée",
        "existence est prouvée",
        "Un fichier n&#x27;est écarté que sur preuve",
        "n'est écarté que sur preuve",
    ] {
        assert!(!html.contains(banned), "formulation universelle : {banned}");
    }
    // The conditions and the cases the contract does not cover are in the report.
    assert!(html.contains("Cas non couverts"), "annexe A");
    assert!(html.contains("hors du dépôt"), "classe de base hors dépôt");
    assert!(html.contains("recopié"), "en-tête généré recopié");
    assert!(html.contains("Indice constaté"), "colonne des indices");
}

// ─── Reprise 6: an ambiguous exclusion stays visible, an external target is never proven ─

#[test]
fn a_file_set_aside_automatically_is_listed_as_excluded_to_validate() {
    // Reviewer, reprise 4 (N1): a hand-written adapter whose header looks like
    // Lodash's. The exclusion may be wrong: it must not make the code vanish
    // silently from the metrics.
    let f = Fixture::new("to-validate");
    f.write(
        "Scripts/customer-pricing.js",
        "// Lodash 4.17.21 adapter for Acme checkout; MIT license.\nfunction CalculateCustomerPrice(total) { if(total>100) return total*0.9; return total; }\n",
    );
    f.write("src/Orders.cs", ORDERS_V1);
    f.commit("adapter", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    let scope = &audit["scope"];
    assert_eq!(scope["excluded_to_validate_total"], 1, "{scope}");
    assert_eq!(scope["excluded_to_validate_symbols"], 1, "{scope}");
    let file = &scope["third_party_files"][0];
    assert_eq!(file["path"], "Scripts/customer-pricing.js");
    assert_eq!(file["status"], "excluded_to_validate");
    assert_eq!(file["symbols"], 1);
    let html = report_html(&f, &[]);
    assert!(html.contains("exclu, à valider"), "statut dans le rapport");
    assert!(
        html.contains("Exclus, à valider"),
        "ligne de la synthèse et encadré du périmètre"
    );
    let plan = audit["actions"].to_string();
    assert!(
        plan.contains("Valider les fichiers exclus automatiquement"),
        "{plan}"
    );
    // A decision of the consultant is not an exclusion waiting for validation.
    let decided = f.explorer_ok(&[
        "report",
        "--path",
        &f.p(),
        "--audit",
        "--format",
        "json",
        "--include-file",
        "Scripts/customer-pricing.js",
        "--exclude-file",
        "src/Orders.cs",
    ]);
    let decided: serde_json::Value = serde_json::from_str(&decided).unwrap();
    assert_eq!(decided["scope"]["excluded_to_validate_total"], 0);
    assert_eq!(
        decided["scope"]["third_party_files"][0]["status"],
        "consultant_decision"
    );
}

#[test]
fn a_member_of_a_base_class_typed_externally_never_proves_a_cycle() {
    // Reviewer, reprise 4 (N2): `Base.Calculator` is a `System.Random`; the
    // call `Calculator.Next(n)` in `Calculator : Base` is `Random.Next`.
    let f = Fixture::new("inherited-member");
    f.write(
        "src/Base.cs",
        "class Base\n{\n protected System.Random Calculator = new System.Random(42);\n}\n",
    );
    f.write(
        "src/Calculator.cs",
        "class Calculator : Base\n{\n public int Ping(int n)\n {\n  return Calculator.Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n",
    );
    f.commit("inherited", AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    let items = audit["cycles"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["verified"], false, "{}", items[0]);
    let why = items[0]["verification"].as_str().unwrap();
    assert!(why.contains("externe ou non résolu"), "{why}");
    let plan = audit["actions"].to_string();
    assert!(
        !plan.contains("appels sont retrouvés dans le code"),
        "le cycle ne doit pas entrer au plan de décision : {plan}"
    );
}

// ─── Reprise 7: only a direct call inside one C# class whose hierarchy is read proves an edge ─
//
// Every program below compiles and runs with .NET 8 and never enters the local
// `Next` that the graph links to (the call lands on `System.Random`, on another
// overload, or is not compiled). Each one was marked « appels retrouvés dans le
// code » and entered the plan before this reprise.

/// The cycles of a repository made of `files`, and the plan's text.
fn cycles_of(name: &str, files: &[(&str, &str)]) -> (Vec<serde_json::Value>, String) {
    let f = Fixture::new(name);
    for (path, code) in files {
        f.write(path, code);
    }
    f.commit(name, AUTHOR_ONE);
    f.explorer_ok(&["analyze", &f.p()]);
    let audit = dead_ids(&f);
    (
        audit["cycles"]["items"].as_array().unwrap().clone(),
        audit["actions"].to_string(),
    )
}

/// The single cycle is not marked retrieved, says why, and stays out of the
/// plan's decision on retrieved cycles.
fn assert_not_retrieved(name: &str, files: &[(&str, &str)], why_contains: &str) {
    let (items, plan) = cycles_of(name, files);
    assert_eq!(items.len(), 1, "{name} : {items:?}");
    assert_eq!(items[0]["verified"], false, "{name} : {}", items[0]);
    let why = items[0]["verification"].as_str().unwrap();
    assert!(why.contains(why_contains), "{name} : {why}");
    assert!(
        !plan.contains("appels sont retrouvés dans le code"),
        "{name} : le cycle ne doit pas entrer au plan de décision : {plan}"
    );
}

const CALLS_A_BASE_PROPERTY: &str = "class Calculator : Base\n{\n public int Ping(int n)\n {\n  return Calculator.Next(n);\n }\n public int Next(int n)\n {\n  return Ping(n);\n }\n}\n";

#[test]
fn a_base_class_property_never_proves_a_cycle_whatever_its_layout() {
    // Reviewer, reprise 6 (N2): the property's accessors on the next line.
    for (name, base) in [
        (
            "property-next-line",
            "class Base\n{\n protected System.Random Calculator\n { get; } = new System.Random(42);\n}\n",
        ),
        (
            "property-one-line",
            "class Base\n{\n protected System.Random Calculator { get; } = new System.Random(42);\n}\n",
        ),
        (
            "property-multiple-declarators",
            "class Base\n{\n protected System.Random Other = null, Calculator = new System.Random(42);\n}\n",
        ),
    ] {
        assert_not_retrieved(
            name,
            &[("src/Base.cs", base), ("src/Calculator.cs", CALLS_A_BASE_PROPERTY)],
            "externe ou non résolu",
        );
    }
}

#[test]
fn a_direct_call_in_a_class_that_inherits_an_external_type_proves_nothing() {
    // `Next(n)` with an int lands on `System.Random.Next(int)`: the class only
    // declares `Next(string)`.
    let calc = |base: &str| {
        format!("public class Calculator : {base}\n{{\n    public int Ping(int n)\n    {{\n        return Next(n);\n    }}\n    public int Next(string s)\n    {{\n        return Ping(s.Length);\n    }}\n}}\n")
    };
    assert_not_retrieved(
        "external-base",
        &[("src/Calculator.cs", &calc("System.Random"))],
        "hérite de System.Random",
    );
    // The same, two levels up: `Base` of the code base inherits `System.Random`.
    assert_not_retrieved(
        "external-base-2",
        &[
            ("src/Base.cs", "public class Base : System.Random\n{\n}\n"),
            ("src/Calculator.cs", &calc("Base")),
        ],
        "hérite de System.Random",
    );
}

#[test]
fn a_variable_declared_in_another_method_does_not_type_the_receiver() {
    // `calc` in `Ping` is the inherited `System.Random` field; the local
    // `Calculator calc` lives in `Other` only.
    assert_not_retrieved(
        "other-scope",
        &[
            ("src/Base.cs", "public class Base\n{\n    protected System.Random calc = new System.Random(42);\n}\n"),
            ("src/Calculator.cs", "public class Calculator : Base\n{\n    public int Other()\n    {\n        Calculator calc = new Calculator();\n        return calc.GetHashCode();\n    }\n    public int Ping(int n)\n    {\n        return calc.Next(n);\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n"),
        ],
        "type n'est pas prouvé (calc)",
    );
}

#[test]
fn overloads_split_across_lines_are_not_a_unique_target() {
    // The overloads share one graph node; `Ping` calls `Next(int)`, which
    // does not call back.
    let (items, plan) = cycles_of(
        "overload-layout",
        &[("src/Calculator.cs", "public class Calculator\n{\n    public int Ping(int n)\n    {\n        return Next(n);\n    }\n    public int\n        Next(int n)\n    {\n        return n;\n    }\n    public int Next(string s)\n    {\n        return Ping(s.Length);\n    }\n}\n")],
    );
    assert!(
        items.is_empty(),
        "distinct overloads must not create a false cycle: {items:?}"
    );
    assert!(!plan.contains("appels sont retrouvés dans le code"));
}

#[test]
fn a_call_removed_by_conditional_compilation_proves_nothing() {
    assert_not_retrieved(
        "inactive-if",
        &[("src/Calculator.cs", "public class Calculator\n{\n    public int Ping(int n)\n    {\n#if NEVER\n        return Next(n);\n#else\n        return n;\n#endif\n    }\n    public int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n")],
        "#if",
    );
    assert_not_retrieved(
        "conditional-attribute",
        &[("src/Calculator.cs", "public class Calculator\n{\n    public int Ping(int n)\n    {\n        Next(n);\n        return n;\n    }\n    [System.Diagnostics.Conditional(\"NEVER\")]\n    public void Next(int n)\n    {\n        Ping(n);\n    }\n}\n")],
        "Conditional",
    );
}

#[test]
fn a_direct_call_in_a_class_implementing_an_interface_of_the_code_base_is_retrieved() {
    // The shape of the real recursion of managedcode/Storage: private methods
    // calling each other in a class that implements an interface of the repo.
    let (items, plan) = cycles_of(
        "repo-interface",
        &[
            ("src/IWalker.cs", "public interface IWalker\n{\n    int Run(int n);\n}\n"),
            ("src/Walker.cs", "public class Walker : IWalker\n{\n    public int Run(int n) { return Ping(n); }\n    private int Ping(int n)\n    {\n        if (n > 0) { return Next(n - 1); }\n        return 0;\n    }\n    private int Next(int n)\n    {\n        return Ping(n);\n    }\n}\n"),
        ],
    );
    let cycle = items
        .iter()
        .find(|c| c["members"].to_string().contains("Next"))
        .unwrap_or_else(|| panic!("{items:?}"));
    assert_eq!(cycle["verified"], true, "{cycle}");
    assert!(
        plan.contains("appels sont retrouvés dans le code"),
        "{plan}"
    );
}

#[test]
fn a_base_named_like_a_type_of_another_namespace_proves_nothing() {
    // `using System;` makes `Random` System.Random in namespace `Other`; the
    // code base's `App.Random` is not in scope. Compiles and runs: `Next(n)`
    // lands on `System.Random.Next(int)`.
    assert_not_retrieved(
        "other-namespace-base",
        &[
            ("src/Random.cs", "namespace App\n{\n    public class Random\n    {\n    }\n}\n"),
            ("src/Calculator.cs", "using System;\nnamespace Other\n{\n    public class Calculator : Random\n    {\n        public int Ping(int n)\n        {\n            return Next(n);\n        }\n        public int Next(string s)\n        {\n            return Ping(s.Length);\n        }\n    }\n}\n"),
        ],
        "même espace de noms",
    );
}
