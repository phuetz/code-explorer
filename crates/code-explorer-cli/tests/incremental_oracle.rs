//! Real indexing oracle; no synthetic delays or benchmark harness.
use code_explorer_db::snapshot::load_snapshot;
use serde_json::Value;
use std::{fs, path::Path, process::Command, time::Instant};

fn analyze(root: &Path, mode: &str) -> std::time::Duration {
    let start = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["analyze", root.to_str().unwrap(), mode, "--skip-git"])
        .env("CODE_EXPLORER_HOME", root.join(".codeexplorer/home"))
        .env("RAYON_NUM_THREADS", "2")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    start.elapsed()
}

fn snapshot(root: &Path) -> Value {
    use code_explorer_db::inmemory::{cypher::GraphIndexes, fts::FtsIndex};
    let graph = load_snapshot(&root.join(".codeexplorer/graph.bin")).unwrap();
    let mut nodes: Vec<_> = graph
        .iter_nodes()
        .map(|n| serde_json::to_value(n).unwrap().to_string())
        .collect();
    let mut edges: Vec<_> = graph
        .iter_relationships()
        .map(|r| serde_json::to_value(r).unwrap().to_string())
        .collect();
    nodes.sort();
    edges.sort();
    let indexes = GraphIndexes::build(&graph);
    let mut incoming = indexes.incoming;
    let mut outgoing = indexes.outgoing;
    for values in incoming.values_mut().chain(outgoing.values_mut()) {
        values.sort_by_key(|(id, kind)| (id.clone(), kind.as_str()));
    }
    let fts = FtsIndex::build(&graph);
    let mut searches = std::collections::BTreeMap::new();
    for node in graph.iter_nodes() {
        let name = &node.properties.name;
        let mut hits: Vec<_> = fts
            .search(&graph, name, None, usize::MAX)
            .into_iter()
            .map(|r| (r.node_id, r.score.to_bits()))
            .collect();
        hits.sort();
        searches.insert(name.clone(), hits);
    }
    serde_json::json!({"nodes": nodes, "edges": edges,
        "incoming": incoming, "outgoing": outgoing, "text": searches})
}

#[test]
fn incremental_matches_full_and_parses_only_changes() {
    let root = std::env::temp_dir().join(format!("incremental-oracle-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/incremental");
    for entry in fs::read_dir(fixture).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
    }
    analyze(&root, "--force");
    let a = snapshot(&root);
    fs::write(
        root.join("value.ts"),
        "export function value() { return 2; }\n",
    )
    .unwrap();
    fs::write(
        root.join("new.ts"),
        "import { value } from \"./value\";\nexport function added() { return value(); }\n",
    )
    .unwrap();
    let incremental = analyze(&root, "--incremental");
    let b = snapshot(&root);
    let incoming = b["incoming"]["Function:value.ts:value"].as_array().unwrap();
    assert!(
        incoming
            .iter()
            .any(|edge| edge[0] == "Function:client.ts:run" && edge[1] == "CALLS"),
        "the unchanged caller must still call the modified callee"
    );
    assert!(
        incoming
            .iter()
            .any(|edge| edge[0] == "Function:new.ts:added" && edge[1] == "CALLS"),
        "the new caller must resolve to the modified callee"
    );
    let report: Value = serde_json::from_slice(
        &fs::read(root.join(".codeexplorer/analyze.json"))
            .expect("analyze must expose parsed_files"),
    )
    .unwrap();
    assert_eq!(
        report["parsed_files"], 2,
        "only changed/new files may be parsed"
    );
    let full = analyze(&root, "--force");
    let c = snapshot(&root);
    assert_ne!(a, b);
    assert_eq!(
        b, c,
        "all node properties and edges must match full rebuild"
    );
    // Renamed/removed callees must not retain stale incoming edges or text hits.
    fs::write(
        root.join("value.ts"),
        "export function renamed() { return 3; }\n",
    )
    .unwrap();
    fs::remove_file(root.join("new.ts")).unwrap();
    analyze(&root, "--incremental");
    let renamed = snapshot(&root);
    analyze(&root, "--force");
    assert_eq!(renamed, snapshot(&root));
    // Broken cache must trigger an explicit full parsing fallback.
    fs::write(root.join(".codeexplorer/parse-cache.bin"), "broken").unwrap();
    analyze(&root, "--incremental");
    let fallback: Value =
        serde_json::from_slice(&fs::read(root.join(".codeexplorer/analyze.json")).unwrap())
            .unwrap();
    assert!(fallback["fallback_reason"]
        .as_str()
        .unwrap()
        .contains("full refresh"));
    assert_eq!(fallback["parsed_files"], 20);
    assert_eq!(renamed, snapshot(&root));
    eprintln!("incremental={incremental:?}, full={full:?}");

    fs::remove_dir_all(root).unwrap();
}

/// Opt-in wall-clock check using real parsing of 320 generated source files.
/// Run `cargo test --release -p code-explorer-cli --test incremental_oracle
/// large_repository_timing -- --ignored --nocapture` on a quiet machine.
#[test]
#[ignore = "wall-clock requirement on 320 generated files; run on a quiet machine"]
fn large_repository_timing() {
    let root =
        std::env::temp_dir().join(format!("large-incremental-oracle-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for i in 0..320 {
        fs::write(
            root.join(format!("module{i}.rs")),
            format!("pub fn value_{i}() -> usize {{ {i} }}\n"),
        )
        .unwrap();
    }
    analyze(&root, "--force");
    let a = fs::read(root.join(".codeexplorer/graph.bin")).unwrap();
    for i in 0..3 {
        fs::write(
            root.join(format!("module{i}.rs")),
            format!("pub fn updated_{i}() -> usize {{ {} }}\n", i + 1),
        )
        .unwrap();
    }
    let incremental = analyze(&root, "--incremental");
    let report: Value =
        serde_json::from_slice(&fs::read(root.join(".codeexplorer/analyze.json")).unwrap())
            .unwrap();
    assert_eq!(report["total_files"], 320);
    assert_eq!(report["parsed_files"], 3);
    let b = fs::read(root.join(".codeexplorer/graph.bin")).unwrap();
    assert!(a != b, "renamed functions must change the graph");
    let full = analyze(&root, "--force");
    assert!(b == fs::read(root.join(".codeexplorer/graph.bin")).unwrap());
    eprintln!("three changed files: incremental={incremental:?}, full={full:?}");
    assert!(
        incremental.as_secs_f64() <= full.as_secs_f64() * 0.3,
        "incremental {incremental:?} exceeds 30% of full {full:?}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn consecutive_full_snapshots_are_identical() {
    let root = std::env::temp_dir().join(format!("deterministic-oracle-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/incremental");
    for entry in fs::read_dir(fixture).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
    }
    analyze(&root, "--force");
    let a = fs::read(root.join(".codeexplorer/graph.bin")).unwrap();
    analyze(&root, "--force");
    let b = fs::read(root.join(".codeexplorer/graph.bin")).unwrap();
    assert!(a == b, "serialized full snapshots differ");
    fs::remove_dir_all(root).unwrap();
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn report(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join(".codeexplorer/analyze.json")).unwrap()).unwrap()
}

fn graph(root: &Path) -> Vec<u8> {
    fs::read(root.join(".codeexplorer/graph.bin")).unwrap()
}

fn has_call(root: &Path, from: &str, to: &str) -> bool {
    load_snapshot(&root.join(".codeexplorer/graph.bin"))
        .unwrap()
        .iter_relationships()
        .any(|r| r.rel_type.as_str() == "CALLS" && r.source_id == from && r.target_id == to)
}

/// Every step below edits a few files and leaves their callers alone. The
/// updated graph must be, byte for byte, the one a full analysis writes.
#[test]
fn every_kind_of_edit_gives_the_graph_of_a_full_analysis() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        "src/service.ts",
        "import { log } from './log';\n\
         export class Service {\n  private step = 0;\n\
         \x20 run() { this.next(); return log('run'); }\n\
         \x20 next() { this.step += 1; }\n}\n\
         export const api = { start: launch };\n\
         function launch() { return new Service().run(); }\n",
    );
    write(
        root,
        "src/log.ts",
        "export function log(text: string) { return text; }\n",
    );
    write(
        root,
        "src/index.ts",
        "export * from './service';\nexport { log as trace } from './log';\n",
    );
    // These callers are never edited.
    write(
        root,
        "src/main.ts",
        "import { Service, api, trace } from './index';\n\
         export function main() { const s = new Service(); s.run(); api.start(); return trace('x'); }\n",
    );
    write(
        root,
        "src/tool.js",
        "import { helper } from './helpers';\nexport function tool() { return helper(); }\n",
    );
    write(
        root,
        "src/helpers.js",
        "export function helper() { return 1; }\n",
    );
    write(
        root,
        "app/Main.java",
        "package app;\npublic class Main { void go() { new Worker().work(); } }\n",
    );
    write(
        root,
        "app/Worker.java",
        "package app;\npublic class Worker { void work() { rest(); } void rest() {} }\n",
    );
    // Resolved by `tsconfig.json` alone, which only a later step provides.
    write(
        root,
        "app/aliased.ts",
        "import { launchpad } from '@/pads';\nexport function aliased() { return launchpad(); }\n",
    );
    write(root, "src/pads.ts", "export function launchpad() {}\n");
    write(
        root,
        "py/a.py",
        "from b import value\n\ndef run():\n    return value()\n",
    );
    write(root, "py/b.py", "def value():\n    return 1\n");
    write(
        root,
        "rs/lib.rs",
        "mod part;\npub fn go() { part::piece(); }\n",
    );
    write(root, "rs/part.rs", "pub fn piece() {}\n");
    write(root, "go.mod", "module demo\n");
    write(root, "main.go", "package main\n\nfunc main() { greet() }\n");
    write(root, "greet.go", "package main\n\nfunc greet() {}\n");
    write(
        root,
        "Net/Caller.cs",
        "class Caller { Target t; void Go() { t.Hit(); } }\n",
    );
    write(
        root,
        "Net/Target.cs",
        "class Target { public void Hit() {} }\n",
    );
    analyze(root, "--force");
    assert!(has_call(
        root,
        "Function:src/tool.js:tool",
        "Function:src/helpers.js:helper"
    ));

    type Edit = (&'static str, u64, fn(&Path));
    let edits: [Edit; 9] = [
        ("nothing changed", 0, |_| {}),
        ("a script is modified", 1, |root| {
            write(
                root,
                "src/log.ts",
                "export function log(text: string) { return pad(text); }\n\
                 function pad(text: string) { return ' ' + text; }\n",
            )
        }),
        ("files are added", 2, |root| {
            write(root, "src/extra.ts", "export function extra() {}\n");
            write(
                root,
                "src/use.ts",
                "import { extra } from './extra';\nexport const use = () => extra();\n",
            );
        }),
        // `tool.js` is not edited: its call must follow the symbol to `lib`.
        ("a called symbol moves to another file", 2, |root| {
            write(root, "src/helpers.js", "export { helper } from './lib';\n");
            write(
                root,
                "src/lib.js",
                "export function helper() { return 2; }\n",
            );
        }),
        ("a file is deleted", 0, |root| {
            fs::remove_file(root.join("src/extra.ts")).unwrap();
        }),
        // The unchanged Java, Python, Go and C# callers name what moves here.
        ("called files of other languages are renamed", 4, |root| {
            let rename = |from: &str, to: &str| {
                fs::rename(root.join(from), root.join(to)).unwrap();
            };
            rename("greet.go", "hello.go");
            rename("Net/Target.cs", "Net/Moved.cs");
            rename("py/b.py", "py/c.py");
            rename("app/Worker.java", "app/Other.java");
        }),
        ("a folder is renamed", 2, |root| {
            fs::create_dir(root.join("rs/part")).unwrap();
            fs::rename(root.join("rs/part.rs"), root.join("rs/part/mod.rs")).unwrap();
            write(root, "py/b.py", "def value():\n    return 3\n");
        }),
        // Same content at another path: nothing of the old path may remain.
        ("two files exchange their contents", 2, |root| {
            let a = fs::read(root.join("src/log.ts")).unwrap();
            let b = fs::read(root.join("src/use.ts")).unwrap();
            fs::write(root.join("src/log.ts"), b).unwrap();
            fs::write(root.join("src/use.ts"), a).unwrap();
        }),
        ("only a file that is not a source changes", 0, |root| {
            write(
                root,
                "tsconfig.json",
                "{\"compilerOptions\": {\"paths\": {\"@/*\": [\"src/*\"]}}}\n",
            );
        }),
    ];
    for (what, parsed, edit) in edits {
        edit(root);
        analyze(root, "--incremental");
        let incremental = graph(root);
        let report = report(root);
        assert_eq!(report["parsed_files"], parsed, "{what}: {report}");
        assert!(report["fallback_reason"].is_null(), "{what}: {report}");
        assert_eq!(
            has_call(
                root,
                "Function:app/aliased.ts:aliased",
                "Function:src/pads.ts:launchpad"
            ),
            what.starts_with("only a file that is not a source"),
            "{what}"
        );
        if what.starts_with("a called symbol moves") {
            assert!(has_call(
                root,
                "Function:src/tool.js:tool",
                "Function:src/lib.js:helper"
            ));
        }
        // Keep the cache of the incremental line: a full run replaces it.
        let storage = root.join(".codeexplorer");
        let aside = root.join(".codeexplorer-incremental");
        copy_files(&storage, &aside);
        analyze(root, "--force");
        assert!(incremental == graph(root), "{what}: the graphs differ");
        fs::remove_dir_all(&storage).unwrap();
        fs::rename(&aside, &storage).unwrap();
    }
}

fn copy_files(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_files(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Repositories above 64 MB of sources used to be parsed whole every time.
#[test]
fn a_large_repository_is_updated_from_its_changed_file_alone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // C comments: the quickest way to a large source in an unoptimized build.
    let filler = format!("/* {} */\n", "filler text ".repeat(80)).repeat(1_000);
    assert!(filler.len() * 72 > 64 * 1024 * 1024);
    for i in 0..72 {
        write(
            root,
            &format!("part{i}.c"),
            &format!("{filler}int part{i}(void) {{ return {i}; }}\n"),
        );
    }
    analyze(root, "--force");
    write(root, "part7.c", "int changed(void) { return 7; }\n");
    analyze(root, "--incremental");
    let report = report(root);
    assert_eq!(report["total_files"], 72);
    assert_eq!(report["parsed_files"], 1, "{report}");
    assert!(report["fallback_reason"].is_null(), "{report}");
    let incremental = graph(root);
    analyze(root, "--force");
    assert!(incremental == graph(root), "the graphs differ");
}

/// A pack lost or damaged costs time, never the exactness of the graph.
#[test]
fn a_damaged_cache_pack_is_computed_again() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for i in 0..6 {
        write(
            root,
            &format!("m{i}.ts"),
            &format!("export function f{i}() {{ return {i}; }}\n"),
        );
    }
    analyze(root, "--force");
    let packs = || -> Vec<_> {
        fs::read_dir(root.join(".codeexplorer"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "pack"))
            .collect()
    };
    let expected = graph(root);
    assert_eq!(packs().len(), 1);
    let mut bytes = fs::read(&packs()[0]).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    fs::write(&packs()[0], bytes).unwrap();
    analyze(root, "--incremental");
    let damaged = report(root);
    assert_eq!(damaged["parsed_files"], 1, "{damaged}");
    assert!(damaged["fallback_reason"]
        .as_str()
        .unwrap()
        .contains("1 stored parse result"));
    assert!(expected == graph(root));

    for pack in packs() {
        fs::remove_file(pack).unwrap();
    }
    analyze(root, "--incremental");
    assert_eq!(report(root)["parsed_files"], 6);
    assert!(expected == graph(root));

    // Many small updates must not leave a pack each.
    for round in 0..30 {
        write(root, "m0.ts", &format!("export function r{round}() {{}}\n"));
        analyze(root, "--incremental");
        assert_eq!(report(root)["parsed_files"], 1);
    }
    assert!(packs().len() <= 24, "{} packs", packs().len());
    let incremental = graph(root);
    analyze(root, "--force");
    assert!(incremental == graph(root));
}

/// Route handlers and dynamic imports are read from the stored facts of a file
/// that did not change: an update of the callee must not lose them.
#[test]
fn routes_and_dynamic_imports_of_unchanged_files_survive_an_update() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        "routes.ts",
        "import { Router } from 'express';\nimport { allowed } from './guard';\n\
         export class Client { ping() {} }\nexport class Other { ping() {} }\n\
         export function createRoutes() {\n  const router = Router();\n\
         \x20 const client = new Other();\n\
         \x20 router.get('/ping', () => { allowed(); client.ping(); });\n\
         \x20 return router;\n}\n",
    );
    write(root, "guard.ts", "export function allowed() {}\n");
    write(
        root,
        "consumer.ts",
        "export function late() { return import('./lib/a.js').then((m) => m.foo()); }\n",
    );
    write(root, "lib/a.ts", "export function foo() { return 1; }\n");
    write(root, "lib/z.ts", "export function foo() { return 1; }\n");
    let route = "Function:routes.ts:GET /ping";
    let expected = [
        (route, "Function:guard.ts:allowed"),
        (route, "Method:routes.ts:Other.ping"),
        ("Function:routes.ts:createRoutes", route),
        ("Function:consumer.ts:late", "Function:lib/a.ts:foo"),
    ];
    let check = |when: &str| {
        for (from, to) in expected {
            assert!(has_call(root, from, to), "{when}: {from} -> {to}");
        }
        assert!(
            !has_call(root, "Function:consumer.ts:late", "Function:lib/z.ts:foo"),
            "{when}: the wrong module is called"
        );
    };
    analyze(root, "--force");
    check("full analysis");
    write(
        root,
        "guard.ts",
        "export function allowed() { return 2; }\n",
    );
    write(root, "lib/a.ts", "export function foo() { return 2; }\n");
    analyze(root, "--incremental");
    assert_eq!(report(root)["parsed_files"], 2);
    check("update");
    let incremental = graph(root);
    analyze(root, "--force");
    assert!(incremental == graph(root), "the graphs differ");
}

fn pack_bytes(root: &Path) -> (usize, u64) {
    let packs: Vec<_> = fs::read_dir(root.join(".codeexplorer"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
        .collect();
    let bytes = packs.iter().map(|p| p.metadata().unwrap().len()).sum();
    (packs.len(), bytes)
}

#[test]
fn the_cache_gives_back_the_room_of_deleted_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for i in 0..40 {
        write(
            root,
            &format!("m{i}.ts"),
            &format!("export function f{i}() {{ return {i}; }}\n"),
        );
    }
    analyze(root, "--force");
    let (_, before) = pack_bytes(root);
    for i in 1..40 {
        fs::remove_file(root.join(format!("m{i}.ts"))).unwrap();
    }
    analyze(root, "--incremental");
    let (packs, after) = pack_bytes(root);
    assert_eq!(packs, 1);
    assert!(after * 10 < before, "{after} of {before} bytes kept");
}

#[test]
fn nothing_is_left_behind_when_the_cache_cannot_be_published() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(root, "a.ts", "export function a() {}\n");
    fs::create_dir_all(root.join(".codeexplorer/parse-cache.bin/occupied")).unwrap();
    analyze(root, "--force");
    assert_eq!(pack_bytes(root).0, 0);
    let leftovers: Vec<_> = fs::read_dir(root.join(".codeexplorer"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains("tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}
