use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn workspace() -> tempfile::TempDir {
    tempfile::Builder::new()
        .disable_cleanup(std::env::var_os("CODE_EXPLORER_KEEP_TEST_FIXTURES").is_some())
        .tempdir()
        .unwrap()
}

/// The CLI under test. `CODE_EXPLORER_TEST_BIN` replays these tests on
/// another build, for instance the binary of an earlier revision.
fn cli_binary() -> PathBuf {
    std::env::var_os("CODE_EXPLORER_TEST_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_code-explorer").into())
}

fn run(work: &Path, dir: &Path, args: &[&str]) -> Output {
    let profile = work.join("home");
    Command::new(cli_binary())
        .current_dir(dir)
        .env("HOME", &profile)
        .env("USERPROFILE", &profile)
        .env("CODE_EXPLORER_HOME", profile.join(".codeexplorer"))
        .env_remove("CODE_EXPLORER_STORAGE_DIR")
        .args(args)
        .output()
        .expect("launch CLI")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn indexed_project(work: &Path, source: &str) -> PathBuf {
    let dir = work.join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("exemple.py"), source).unwrap();
    stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
    dir
}

#[test]
fn multiple_symbol_names_rank_above_source_files() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "def symbole_a():\n    return 1\n\ndef symbole_b():\n    return 2\n",
    );
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "symbole_a symbole_b", "--limit", "2"],
    ));
    assert!(
        result.contains("[Function  ] symbole_a") && result.contains("[Function  ] symbole_b"),
        "expected both function declarations in the first two results, got:\n{result}"
    );
}

#[test]
fn status_in_a_plain_directory_explains_how_to_index_it() {
    let work = workspace();
    fs::create_dir(work.path().join(".git")).unwrap();
    let dir = work.path().join("hors-git");
    fs::create_dir(&dir).unwrap();
    let output = run(work.path(), &dir, &["status"]);
    let report = stdout(&output);
    let canonical = dir.canonicalize().unwrap();
    // Windows prints a path people can paste, possibly in its short form,
    // while `canonicalize` adds the `\\?\` prefix: compare the directories.
    let same_directory = |path: &str| Path::new(path).canonicalize().is_ok_and(|p| p == canonical);
    let printed = report
        .lines()
        .find_map(|line| line.trim().strip_prefix("Directory: "))
        .unwrap_or_default();
    assert!(
        same_directory(printed)
            && report.contains("No index found here")
            && report.contains("code-explorer analyze ."),
        "expected the requested directory and an indexing command, got:\n{report}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout(&run(work.path(), &dir, &["status", "--json"]))).unwrap();
    assert!(
        json["directory"].as_str().is_some_and(same_directory),
        "{json}"
    );
    assert_eq!(json["status"], "NOT INDEXED");
    let help = stdout(&run(work.path(), &dir, &["status", "--help"]));
    assert!(help.contains("Exit code 0"), "{help}");
}

#[cfg(unix)]
#[test]
fn read_only_index_remains_readable_and_analyze_explains_write_failure() {
    use std::os::unix::fs::PermissionsExt;

    // Root can create files even when the directory has no write bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let work = workspace();
    let dir = indexed_project(work.path(), "def ouvrir():\n    return 1\n");
    let storage = dir.join(".codeexplorer").canonicalize().unwrap();
    let graph = storage.join("graph.bin");
    let before = fs::read(&graph).unwrap();
    let permissions = fs::metadata(&storage).unwrap().permissions();
    fs::set_permissions(
        &storage,
        fs::Permissions::from_mode(permissions.mode() & !0o222),
    )
    .unwrap();
    let analyze = run(
        work.path(),
        &dir,
        &["analyze", ".", "--skip-git", "--force"],
    );
    let query = run(work.path(), &dir, &["query", "ouvrir"]);
    let status = run(work.path(), &dir, &["status"]);
    let doctor = run(work.path(), &dir, &["doctor", "."]);
    fs::set_permissions(&storage, permissions).unwrap();
    assert_eq!(fs::read(graph).unwrap(), before);
    assert!(stdout(&query).contains("[Function  ] ouvrir"));
    assert!(stdout(&status).contains("Status: INDEXED"));
    assert!(stdout(&doctor).contains("Verdict: healthy"));
    assert_eq!(analyze.status.code(), Some(1), "{analyze:?}");
    let error = String::from_utf8_lossy(&analyze.stderr);
    assert!(
        error.contains(storage.to_str().unwrap())
            && error.contains("write access")
            && error.contains("--storage-dir"),
        "expected the read-only index path and recovery steps, got:\n{error}"
    );
}

#[test]
fn empty_symbol_search_points_to_literal_search() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "# luciole violette du comptoir\ndef ouvrir():\n    return 1\n",
    );
    let output = run(
        work.path(),
        &dir,
        &["query", "luciole violette du comptoir"],
    );
    let result = stdout(&output);
    assert_eq!(
        result.trim(),
        "No results for 'luciole violette du comptoir'."
    );
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(
        hint.contains("search_code"),
        "expected a literal search hint, got:\n{hint}"
    );
}

#[test]
fn plain_words_keep_the_compound_symbol_first() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_config():\n    return 3\n",
    );
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "load config", "--limit", "1"],
    ));
    assert!(
        result.contains("[Function  ] load_config"),
        "expected the compound symbol to stay first for two plain words, got:\n{result}"
    );
}

#[test]
fn compound_symbols_stay_first_with_capitalized_terms() {
    for (source, query, name) in [
        (
            "def été():\n    return 1\n\ndef forêt():\n    return 2\n\ndef été_forêt():\n    return 3\n",
            "ÉTÉ FORÊT",
            "été_forêt",
        ),
        (
            "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_config():\n    return 3\n",
            "LOAD CONFIG",
            "load_config",
        ),
        (
            "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_llm_config():\n    return 3\n",
            "LOAD CONFIG",
            "load_llm_config",
        ),
        (
            "def HTTP():\n    return 1\n\ndef URL():\n    return 2\n\ndef http_url():\n    return 3\n",
            "HTTP URL",
            "http_url",
        ),
    ] {
        let work = workspace();
        let dir = indexed_project(work.path(), source);
        let result = stdout(&run(work.path(), &dir, &["query", query, "--limit", "1"]));
        assert!(
            result.contains(&format!("[Function  ] {name} ")),
            "expected {name} first for {query}, got:\n{result}"
        );
    }
}

#[test]
fn declared_names_stay_above_a_file_named_for_both() {
    let work = workspace();
    let dir = work.path().join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    for (name, source) in [
        ("Config.py", "def Config():\n    return 1\n"),
        ("Schema.py", "def Schema():\n    return 2\n"),
        ("Config_Schema.py", "# An empty example.\n"),
    ] {
        fs::write(dir.join(name), source).unwrap();
    }
    stdout(&run(work.path(), &dir, &["analyze", ".", "--skip-git"]));
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "Config Schema", "--limit", "2"],
    ));
    assert!(
        result.contains("[Function  ] Config ") && result.contains("[Function  ] Schema "),
        "expected the two named declarations above the file, got:\n{result}"
    );
}

#[test]
fn a_compound_symbol_survives_a_file_ranked_first() {
    let work = workspace();
    let dir = work.path().join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("load_config.py"), "# An empty example.\n").unwrap();
    for i in 0..3 {
        fs::write(dir.join(format!("l{i}.py")), "def load():\n    return 1\n").unwrap();
        fs::write(
            dir.join(format!("c{i}.py")),
            "def config():\n    return 2\n",
        )
        .unwrap();
    }
    let compound = "load_user_profile_config_from_disk_cache";
    fs::write(
        dir.join("main.py"),
        format!("def {compound}():\n    return 3\n"),
    )
    .unwrap();
    stdout(&run(work.path(), &dir, &["analyze", ".", "--skip-git"]));
    for query in ["load config", "LOAD CONFIG", "LoAd CoNfIg"] {
        let result = stdout(&run(work.path(), &dir, &["query", query, "--limit", "5"]));
        assert!(
            result.contains(compound),
            "expected the compound symbol in the first five results for {query}, got:\n{result}"
        );
    }
}

/// Ranked rows of `query`, as `(label, name, file)`.
fn cli_rows(output: &str) -> Vec<(String, String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.trim_start().split_once(". [")?;
            let (label, rest) = rest.split_once(']')?;
            let mut fields = rest.split_whitespace();
            let name = fields.next()?;
            let file = fields.next()?.split(':').next()?;
            Some((label.trim().into(), name.into(), file.into()))
        })
        .collect()
}

/// Results of MCP `query` calls made in one server session, in call order.
fn mcp_queries(work: &Path, dir: &Path, calls: &[serde_json::Value]) -> Vec<serde_json::Value> {
    use std::io::Write;
    use std::process::Stdio;
    let profile = work.join("home");
    let mut child = Command::new(cli_binary())
        .current_dir(dir)
        .env("HOME", &profile)
        .env("USERPROFILE", &profile)
        .env("CODE_EXPLORER_HOME", profile.join(".codeexplorer"))
        .env_remove("CODE_EXPLORER_STORAGE_DIR")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch MCP server");
    let mut stdin = child.stdin.take().unwrap();
    for request in [
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "first-hour", "version": "1"}}}),
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ] {
        writeln!(stdin, "{request}").unwrap();
    }
    for (index, arguments) in calls.iter().enumerate() {
        let call = serde_json::json!({"jsonrpc": "2.0", "id": index + 2, "method": "tools/call",
            "params": {"name": "query", "arguments": arguments}});
        writeln!(stdin, "{call}").unwrap();
    }
    drop(stdin);
    let output = stdout(&child.wait_with_output().unwrap());
    let replies: Vec<serde_json::Value> = output
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .collect();
    (0..calls.len())
        .map(|index| {
            let reply = replies
                .iter()
                .find(|reply| reply["id"] == index + 2)
                .unwrap_or_else(|| panic!("no reply to query call {index}:\n{output}"));
            reply["result"].clone()
        })
        .collect()
}

/// Flat rows of one MCP `query` result, as `(label, name, file)`.
fn mcp_result_rows(result: &serde_json::Value) -> Vec<(String, String, String)> {
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no result text:\n{result}"));
    let rows: Vec<serde_json::Value> = serde_json::from_str(text).unwrap();
    rows.iter()
        .map(|row| {
            let field = |key: &str| row[key].as_str().unwrap_or_default().to_string();
            (field("label"), field("name"), field("filePath"))
        })
        .collect()
}

/// Flat MCP `query` rows, as `(label, name, file)`.
fn mcp_rows(work: &Path, dir: &Path, query: &str, limit: usize) -> Vec<(String, String, String)> {
    let call = serde_json::json!({"query": query, "limit": limit, "group_by_process": false});
    mcp_result_rows(&mcp_queries(work, dir, &[call])[0])
}

/// Files named after both words, one declaration per word, and three homonyms
/// of each word: the shape used by the 9/12 counter-review.
fn compound_fixture(work: &Path, file: &str, symbol: &str, words: [(&str, &str); 2]) -> PathBuf {
    let dir = work.join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(file), "# empty\n").unwrap();
    fs::write(
        dir.join("main.py"),
        format!("def {symbol}():\n    return 3\n"),
    )
    .unwrap();
    for i in 0..3 {
        for (word, prefix) in words {
            fs::write(
                dir.join(format!("{prefix}{i}.py")),
                format!("def {word}():\n    return 1\n"),
            )
            .unwrap();
        }
    }
    stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
    dir
}

#[test]
fn digit_and_plural_compounds_stay_in_the_first_five() {
    for (file, query, symbol, words) in [
        (
            "v2_sha256.py",
            "v2 sha256",
            "computeV2Sha256",
            [("v2", "v"), ("sha256", "s")],
        ),
        (
            "render_engine.py",
            "render engine",
            "render_engines",
            [("render", "r"), ("engine", "e")],
        ),
    ] {
        let work = workspace();
        let dir = compound_fixture(work.path(), file, symbol, words);
        let result = stdout(&run(work.path(), &dir, &["query", query, "--limit", "5"]));
        assert!(
            cli_rows(&result)
                .iter()
                .any(|(label, name, _)| label == "Function" && name == symbol),
            "expected {symbol} in the first five results for {query}, got:\n{result}"
        );
    }
}

/// Twelve files named for both words, plus a vendored function whose name
/// covers both: the vendored row must not decide the first-party ranking.
fn vendored_config_schema(work: &Path) -> PathBuf {
    let dir = work.join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("Config.py"), "def Config():\n    return 1\n").unwrap();
    fs::write(dir.join("Schema.py"), "def Schema():\n    return 2\n").unwrap();
    for i in 0..12 {
        let name = if i == 0 {
            "Config_Schema.py".to_string()
        } else {
            format!("Config_Schema_{i}.py")
        };
        fs::write(dir.join(name), "# fichier de configuration\n").unwrap();
    }
    fs::create_dir_all(dir.join("vendor/ajv")).unwrap();
    fs::write(
        dir.join("vendor/ajv/config_schema.js"),
        "function validate_config_schema() { return 1; }\n",
    )
    .unwrap();
    stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
    dir
}

#[test]
fn a_vendored_compound_does_not_hide_the_named_declarations() {
    let work = workspace();
    let dir = vendored_config_schema(work.path());
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "Config Schema", "--limit", "5"],
    ));
    let names: Vec<_> = cli_rows(&result)
        .into_iter()
        .take(2)
        .map(|(label, name, _)| format!("{label} {name}"))
        .collect();
    assert_eq!(
        names,
        ["Function Config", "Function Schema"],
        "expected Config then Schema first, got:\n{result}"
    );
}

#[test]
fn mcp_query_ranks_named_declarations_like_the_cli() {
    let config_schema = |work: &Path| {
        let dir = work.join("operateurfictif");
        fs::create_dir(&dir).unwrap();
        for (name, source) in [
            ("Config.py", "def Config():\n    return 1\n"),
            ("Schema.py", "def Schema():\n    return 2\n"),
            ("Config_Schema.py", "# An empty example.\n"),
        ] {
            fs::write(dir.join(name), source).unwrap();
        }
        stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
        dir
    };
    type Fixture = fn(&Path) -> PathBuf;
    let fixtures: [(&str, Fixture); 2] = [
        ("Config Schema", config_schema),
        ("Config Schema with vendor/", vendored_config_schema),
    ];
    for (case, fixture) in fixtures {
        let work = workspace();
        let dir = fixture(work.path());
        let cli = stdout(&run(
            work.path(),
            &dir,
            &["query", "Config Schema", "--limit", "2"],
        ));
        let cli_top = cli_rows(&cli);
        let mcp_top = mcp_rows(work.path(), &dir, "Config Schema", 2);
        let expected = [
            ("Function", "Config", "Config.py"),
            ("Function", "Schema", "Schema.py"),
        ]
        .map(|(label, name, file)| (label.to_string(), name.to_string(), file.to_string()));
        assert_eq!(cli_top, expected, "{case}: CLI\n{cli}");
        assert_eq!(mcp_top, expected, "{case}: MCP group_by_process=false");
    }
}

#[test]
fn crossed_digit_parts_do_not_cover_the_compound() {
    // `computeV256Sha2` holds `v`, `2`, `sha` and `256`, but neither `v2`
    // nor `sha256`: the declarations named `v2` keep their place.
    let work = workspace();
    let dir = compound_fixture(
        work.path(),
        "v2_sha256.py",
        "computeV256Sha2",
        [("v2", "v"), ("sha256", "s")],
    );
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "v2 sha256", "--limit", "5"],
    ));
    let rows = cli_rows(&result);
    assert!(
        rows.iter()
            .any(|(label, name, _)| label == "Function" && name == "v2"),
        "expected a v2 declaration in the first five results, got:\n{result}"
    );
    assert!(
        !rows.iter().any(|(_, name, _)| name == "computeV256Sha2"),
        "computeV256Sha2 does not name v2 sha256, got:\n{result}"
    );
}

#[test]
fn mcp_query_leaves_vendored_rows_out_of_the_decision() {
    // Behaviour of `rank_listed_symbols` through the MCP server: a vendored
    // name covering both words does not keep the files ahead of `Config`
    // and `Schema`, and a question about files keeps the file order.
    let work = workspace();
    let dir = vendored_config_schema(work.path());
    let named: Vec<_> = mcp_rows(work.path(), &dir, "Config Schema", 5)
        .into_iter()
        .take(2)
        .map(|(label, name, _)| format!("{label} {name}"))
        .collect();
    assert_eq!(named, ["Function Config", "Function Schema"]);
    let files = mcp_rows(work.path(), &dir, "Config Schema files", 5);
    assert_eq!(
        files.first().map(|(label, _, _)| label.as_str()),
        Some("File"),
        "a question about files keeps the files first: {files:?}"
    );
}

#[test]
fn vendored_names_neither_trigger_nor_receive_a_promotion() {
    let query = "Config Schema";
    let project = |work: &Path, vendored_schema: bool, project_schema: bool| {
        let dir = work.join("operateurfictif");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("Config.py"), "def Config():\n    return 1\n").unwrap();
        fs::write(
            dir.join("Config_Schema.py"),
            "def worker():\n    return 2\n",
        )
        .unwrap();
        if vendored_schema {
            fs::create_dir(dir.join("vendor")).unwrap();
            fs::write(
                dir.join("vendor/Schema.js"),
                "function Schema() { return 3; }\n",
            )
            .unwrap();
        }
        if project_schema {
            fs::write(dir.join("Schema.py"), "def Schema():\n    return 4\n").unwrap();
        }
        stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
        dir
    };
    let search = |work: &Path, dir: &Path| {
        let cli = stdout(&run(work, dir, &["query", query, "--limit", "5"]));
        [cli_rows(&cli), mcp_rows(work, dir, query, 5)]
    };

    let without_vendor = workspace();
    let dir = project(without_vendor.path(), false, false);
    let [plain_cli, plain_mcp] = search(without_vendor.path(), &dir);
    assert_eq!(plain_cli, plain_mcp);

    let vendor_only = workspace();
    let dir = project(vendor_only.path(), true, false);
    let [vendor_cli, vendor_mcp] = search(vendor_only.path(), &dir);
    assert_eq!(
        [
            vendor_cli.get(..plain_cli.len()),
            vendor_mcp.get(..plain_mcp.len()),
        ],
        [Some(plain_cli.as_slice()), Some(plain_mcp.as_slice())],
        "the project rows keep their order in CLI and MCP when only vendor defines Schema:\nCLI {vendor_cli:?}\nMCP {vendor_mcp:?}"
    );
    let identity = |label: &str, name: &str, file: &str| (label.into(), name.into(), file.into());
    let third_party = identity("Function", "Schema", "vendor/Schema.js");
    assert_eq!(vendor_cli.last(), Some(&third_party));
    assert_eq!(vendor_mcp.last(), Some(&third_party));

    let included = stdout(&run(
        vendor_only.path(),
        &dir,
        &["query", query, "--limit", "5", "--include-third-party"],
    ));
    let config = identity("Function", "Config", "Config.py");
    assert_eq!(cli_rows(&included)[..2], [config.clone(), third_party]);

    let with_project_schema = workspace();
    let dir = project(with_project_schema.path(), true, true);
    let expected = [
        config,
        identity("Function", "Schema", "Schema.py"),
        identity("Function", "worker", "Config_Schema.py"),
    ];
    let [cli, mcp] = search(with_project_schema.path(), &dir);
    assert_eq!(cli[..3], expected, "CLI: {cli:?}");
    assert_eq!(mcp[..3], expected, "MCP: {mcp:?}");
}

#[test]
fn the_first_page_ranks_every_match_with_or_without_offset() {
    // 5,100 rows from a file named after both words outrank the two named
    // declarations: beyond any bounded pool of candidates, the first page
    // must still be the same with and without `offset: 0`.
    let work = workspace();
    let dir = work.path().join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("ConfigKey.py"), "def ConfigKey():\n    return 1\n").unwrap();
    fs::write(
        dir.join("SchemaView.py"),
        "def SchemaView():\n    return 2\n",
    )
    .unwrap();
    let workers: String = (0..5100)
        .map(|n| format!("def worker_{n:05}():\n    return {n}\n\n"))
        .collect();
    fs::write(dir.join("ConfigKey_SchemaView.py"), workers).unwrap();
    stdout(&run(work.path(), &dir, &["analyze", ".", "--skip-git"]));
    let query = "ConfigKey SchemaView";
    let named = [
        ("Function", "ConfigKey", "ConfigKey.py"),
        ("Function", "SchemaView", "SchemaView.py"),
    ]
    .map(|(label, name, file)| (label.to_string(), name.to_string(), file.to_string()));

    let first = |offset: Option<u64>| {
        let mut call = serde_json::json!({"query": query, "limit": 5, "group_by_process": false});
        if let Some(offset) = offset {
            call["offset"] = offset.into();
        }
        call
    };
    let results = mcp_queries(work.path(), &dir, &[first(None), first(Some(0))]);
    let (plain, paged) = (mcp_result_rows(&results[0]), mcp_result_rows(&results[1]));
    assert_eq!(plain, paged, "MCP first page without and with offset 0");
    assert_eq!(plain[..2], named, "MCP first page: {plain:?}");
    let meta = &results[1]["_meta"];
    assert_eq!(
        meta["total"],
        5102 + 3,
        "every match stays reachable: {meta}"
    );
    let mut next = first(Some(5));
    next["list_id"] = meta["list_id"].clone();
    let second = mcp_result_rows(&mcp_queries(work.path(), &dir, &[next])[0]);
    assert_eq!(second.len(), 5, "second MCP page: {second:?}");
    assert!(second.iter().all(|row| !plain.contains(row)), "{second:?}");

    let cli_plain = stdout(&run(work.path(), &dir, &["query", query, "--limit", "5"]));
    let cli_paged = stdout(&run(
        work.path(),
        &dir,
        &["query", query, "--limit", "5", "--offset", "0"],
    ));
    assert_eq!(
        cli_rows(&cli_plain),
        cli_rows(&cli_paged),
        "CLI:\n{cli_plain}\n{cli_paged}"
    );
    assert_eq!(
        cli_rows(&cli_plain)[..2],
        named,
        "CLI first page:\n{cli_plain}"
    );
    assert_eq!(cli_rows(&cli_plain), plain, "CLI and MCP first pages");
    let list_id = cli_plain
        .lines()
        .find_map(|line| line.strip_prefix("Next page: --page 2 --list-id "))
        .unwrap_or_else(|| panic!("no next page:\n{cli_plain}"));
    let cli_second = stdout(&run(
        work.path(),
        &dir,
        &[
            "query",
            query,
            "--limit",
            "5",
            "--page",
            "2",
            "--list-id",
            list_id,
        ],
    ));
    assert_eq!(cli_rows(&cli_second), second, "CLI and MCP second pages");
}
