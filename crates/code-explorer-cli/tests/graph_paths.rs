//! CLI coverage for directed paths and resolved call ownership.
use code_explorer_core::graph::{
    GraphNode, GraphRelationship, KnowledgeGraph, NodeLabel, NodeProperties, RelationshipType,
};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

struct Repo(tempfile::TempDir);

impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let file = dir.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        Self(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .current_dir(self.path())
            .env("CODE_EXPLORER_HOME", self.path().join("home"))
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.command(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

fn path_found(repo: &Repo, from: &str, to: &str) -> bool {
    let out = repo.run(&["path", from, to, "--json"]);
    serde_json::from_str::<serde_json::Value>(&out).unwrap()["found"]
        .as_bool()
        .unwrap()
}

/// Fixtures exactes de la revue : identités qualifiées pour ne pas laisser
/// une collision de noms transformer une arête absente en chemin apparent.
#[test]
fn abstract_this_methode() {
    for file in ["app.ts", "App.TS"] {
        let repo = Repo::new(&[(file, include_str!("fixtures/abstract-calls/method.ts"))]);
        repo.run(&["analyze", ".", "--skip-git"]);
        assert!(
            path_found(
                &repo,
                &format!("Method:{file}:Base.run"),
                &format!("Method:{file}:Base.work")
            ),
            "{file}: absent lexical call"
        );
        assert!(
            path_found(&repo, "main", "leaf"),
            "{file}: callee unreachable"
        );
        assert!(
            path_found(
                &repo,
                &format!("Method:{file}:run"),
                &format!("Method:{file}:work")
            ),
            "{file}: legacy method ID unresolved"
        );
    }
}

#[test]
fn java_records_and_enums_own_their_methods() {
    let repo = Repo::new(&[(
        "Containers.java",
        "enum State { READY; void reset() {} }\nrecord Point(int x) { int read() { return x; } }\n",
    )]);
    repo.run(&["analyze", ".", "--skip-git"]);
    for (owner, method) in [("State", "reset"), ("Point", "read")] {
        let output = repo.run(&["path", owner, method, "--rel", "HAS_METHOD", "--json"]);
        let path: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(path["found"], true, "{output}");
        assert_eq!(path["edges"][0]["type"], "HAS_METHOD");
    }
}

#[test]
fn abstract_this_fleche() {
    let repo = Repo::new(&[("app.ts", include_str!("fixtures/abstract-calls/arrow.ts"))]);
    repo.run(&["analyze", ".", "--skip-git"]);
    assert!(path_found(&repo, "f", "Method:app.ts:Base.work"));
    assert!(path_found(&repo, "main", "leaf"));
    assert!(!path_found(&repo, "f", "cheap"));
}

#[test]
fn abstract_this_signature_sans_dispatch_devine() {
    let repo = Repo::new(&[("app.ts", "function leaf() {}\nabstract class Base { run() { this.work(); } abstract work(): void; }\nclass Child extends Base { work() { leaf(); } }\n")]);
    repo.run(&["analyze", ".", "--skip-git"]);
    assert!(path_found(
        &repo,
        "Method:app.ts:Base.run",
        "Method:app.ts:Base.work"
    ));
    assert!(!path_found(&repo, "Method:app.ts:Base.run", "leaf"));
}

#[test]
fn nom_interne_expression_classe_ne_fuit_pas_dans_le_fichier() {
    for file in ["app.ts", "app.js"] {
        let repo = Repo::new(&[(file, "function leaf() {}\nconst C = class Hidden { run() { this.work(); } work() { leaf(); } };\nfunction outside() { return new Hidden(); }\nclass Visible {}\nfunction instantiate() { return new Visible(); }\n")]);
        repo.run(&["analyze", ".", "--skip-git"]);
        assert!(path_found(&repo, "run", "leaf"));
        assert!(
            !path_found(
                &repo,
                "outside",
                &format!(
                    "Class:{file}:Hidden@{}",
                    "function leaf() {}\nconst C = ".len()
                )
            ),
            "{file}: nom interne visible hors expression"
        );
        assert!(path_found(
            &repo,
            "instantiate",
            &format!("Class:{file}:Visible")
        ));
    }
}

#[test]
fn classe_anonyme_ne_prend_pas_le_this_exterieur() {
    for file in ["app.ts", "app.js"] {
        let repo = Repo::new(&[(file, "function cheap() {}\nfunction expensive() {}\nclass Outer { make() { return new (class { run() { this.work(); } work() { cheap(); } })(); } work() { expensive(); } }\n")]);
        repo.run(&["analyze", ".", "--skip-git"]);
        assert!(
            path_found(&repo, "run", "cheap"),
            "{file}: appel interne perdu"
        );
        assert!(
            !path_found(&repo, "run", "expensive"),
            "{file}: this attribué à Outer"
        );
        // Sans membre homonyme dans l'anonyme, l'ancien code remontait à Outer.
        let missing = Repo::new(&[(file, "function expensive() {}\nclass Outer { make() { return new (class { run() { this.work(); } })(); } work() { expensive(); } }\n")]);
        missing.run(&["analyze", ".", "--skip-git"]);
        assert!(
            !path_found(&missing, "run", "expensive"),
            "{file}: membre inexistant pris chez Outer"
        );
    }
}

/// Flèches, champs de classe et méthodes d'objet : `this.m()` reste un appel
/// quand le propriétaire lexical est évident. L'héritage même-fichier et un
/// homonyme d'une autre classe ne sont pas devinés.
#[test]
fn renfort_this_lexical_fleche_champ_objet_sans_faux_chemin() {
    let arrow = Repo::new(&[("app.ts", "function leaf() {}\nclass Svc {\n  run() { const inner = () => { this.work(); }; inner(); }\n  work() { leaf(); }\n  #stop() { leaf(); }\n  hook() { const gate = () => { this.#stop(); }; gate(); }\n}\nexport function main() { new Svc().run(); new Svc().hook(); }\n")]);
    arrow.run(&["analyze", ".", "--skip-git"]);
    assert!(
        path_found(&arrow, "main", "leaf"),
        "flèche de méthode perdue"
    );

    let two = Repo::new(&[("app.ts", "function cheap() {}\nfunction expensive() {}\nclass A {\n  run() { const inner = () => { this.work(); }; inner(); }\n  work() { cheap(); }\n}\nclass B { work() { expensive(); } }\nexport function main() { new A().run(); }\n")]);
    two.run(&["analyze", ".", "--skip-git"]);
    assert!(path_found(&two, "main", "cheap"), "flèche: cheap perdu");
    assert!(
        !path_found(&two, "main", "expensive"),
        "flèche: faux chemin vers B"
    );

    let field = Repo::new(&[("app.jsx", "function leaf() {}\nexport class Status {\n  handleClick = (e) => { this._openStatus(); };\n  _openStatus = () => { leaf(); };\n  render() { return null; }\n}\n")]);
    field.run(&["analyze", ".", "--skip-git"]);
    let callers = field.run(&["context", "_openStatus"]);
    assert!(callers.contains("Callers ("), "champ de classe: {callers}");
    assert!(callers.contains("app.jsx"), "champ de classe: {callers}");

    let object = Repo::new(&[("app.js", "function leaf() {}\nfunction expensive() {}\nclass A { b() { expensive(); } }\nconst o = { a() { this.b(); }, b() { leaf(); } };\nfunction main() { o.a(); }\n")]);
    object.run(&["analyze", ".", "--skip-git"]);
    assert!(path_found(&object, "a", "leaf"), "objet littéral perdu");
    assert!(
        !path_found(&object, "a", "expensive"),
        "objet littéral: faux chemin vers A.b"
    );

    let inherited = Repo::new(&[("app.ts", "function leaf() {}\nclass Base { work() { leaf(); } }\nclass Child extends Base { run() { this.work(); } }\nexport function main() { return new Child().run(); }\n")]);
    inherited.run(&["analyze", ".", "--skip-git"]);
    assert!(
        !path_found(&inherited, "main", "leaf"),
        "héritage même-fichier deviné"
    );
}

#[test]
fn cloud_path_only_follows_requested_directed_relations() {
    let repo = Repo::new(&[]);
    let mut graph = KnowledgeGraph::new();
    for name in ["start", "via", "end", "disconnected"] {
        graph.add_node(GraphNode {
            id: name.into(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: name.into(),
                file_path: format!("{name}.ts"),
                ..Default::default()
            },
        });
    }
    for (source, target, rel_type) in [
        ("start", "via", RelationshipType::Calls),
        ("via", "end", RelationshipType::Calls),
        ("start", "end", RelationshipType::Imports),
        ("start", "disconnected", RelationshipType::Contains),
        ("via", "start", RelationshipType::Calls),
    ] {
        graph.add_relationship(GraphRelationship {
            id: format!("{source}:{target}"),
            source_id: source.into(),
            target_id: target.into(),
            rel_type,
            confidence: 1.,
            reason: "fixture".into(),
            step: None,
        });
    }
    code_explorer_db::snapshot::save_snapshot(&graph, &repo.path().join(".codeexplorer/graph.bin"))
        .unwrap();
    fs::write(repo.path().join(".codeexplorer/meta.json"), "{}\n").unwrap();
    let out = repo.run(&["path", "start", "end", "--json"]);
    let path: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(path["nodes"].as_array().unwrap().len(), 3, "{out}");
    assert_eq!(path["edges"][0]["type"], "CALLS");
    assert!(repo
        .run(&["path", "start", "disconnected"])
        .contains("No directed path"));
    assert!(repo
        .run(&["path", "start", "end", "--max-depth", "1"])
        .contains("No directed path"));
    assert!(repo
        .run(&["path", "end", "start"])
        .contains("No directed path"));
    let imports = repo.run(&["path", "start", "end", "--rel", "IMPORTS", "--json"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&imports).unwrap()["nodes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!repo
        .command(&["path", "start", "end", "--rel", "TYPO"])
        .status
        .success());
    assert!(!repo.command(&["path", "missing", "end"]).status.success());
}

#[test]
fn cloud_rust_crate_path_uses_custom_cargo_binary_root_like_ripgrep() {
    let repo = Repo::new(&[
        ("Cargo.toml", "[package]\nname=\"cloud-custom\"\nversion=\"0.1.0\"\nedition=\"2021\"\n[[bin]]\nname=\"cloud-custom\"\npath=\"crates/core/main.rs\"\n"),
        ("crates/core/main.rs", "mod flags;\nfn main() { flags::parse(); }\n"),
        ("crates/core/flags/mod.rs", "pub mod config;\npub fn parse() { crate::flags::config::args(); }\n"),
        ("crates/core/flags/config.rs", "pub fn args() {}\n"),
    ]);
    repo.run(&["analyze", ".", "--skip-git"]);
    let out = repo.run(&["cypher", "MATCH (a)-[:CALLS]->(b) WHERE b.id='Function:crates/core/flags/config.rs:args' RETURN a.id"]);
    assert!(
        out.contains("Function:crates/core/flags/mod.rs:parse"),
        "{out}"
    );
    let out = repo.run(&[
        "path",
        "main",
        "Function:crates/core/flags/config.rs:args",
        "--json",
    ]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["nodes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn cloud_rust_nested_use_groups_preserve_module_and_type_bindings() {
    let repo = Repo::new(&[
        ("Cargo.toml", "[package]\nname=\"cloud-nested\"\nversion=\"0.1.0\"\nedition=\"2021\"\n[[bin]]\nname=\"cloud-nested\"\npath=\"crates/core/main.rs\"\n"),
        ("crates/core/main.rs", "mod flags;\nmod haystack;\nfn main() { flags::parse(); }\n"),
        ("crates/core/flags/mod.rs", "pub(crate) use crate::flags::{parse::{parse}};\nmod parse;\nmod config;\n"),
        ("crates/core/flags/parse.rs", "use crate::{haystack::{HaystackBuilder}};\npub fn parse() { crate::flags::config::args(); let builder = HaystackBuilder::new(); builder.strip_dot_prefix(); }\nstruct Parser;\nimpl Parser { fn parse(&self) {} }\n"),
        ("crates/core/flags/config.rs", "pub fn args() {}\n"),
        ("crates/core/haystack.rs", "pub struct HaystackBuilder;\nimpl HaystackBuilder { pub fn new() -> Self { Self } pub fn strip_dot_prefix(&self) {} }\n"),
    ]);
    repo.run(&["analyze", ".", "--skip-git"]);
    let out = repo.run(&["path", "main", "args", "--json"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["nodes"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{out}"
    );
    let out = repo.run(&["impact", "strip_dot_prefix", "--direction", "upstream"]);
    assert!(out.contains("Function parse"), "{out}");
}
