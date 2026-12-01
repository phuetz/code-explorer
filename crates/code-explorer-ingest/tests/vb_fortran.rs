use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "ce-vb-fortran-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        for (name, content) in files {
            let file = path.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        Self(path)
    }
    async fn graph(&self, incremental: bool) -> KnowledgeGraph {
        run_pipeline(
            &self.0,
            None,
            PipelineOptions {
                skip_git: true,
                incremental,
                include_docs: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .graph
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn edges(g: &KnowledgeGraph, kind: RelationshipType) -> Vec<(String, String, String, String)> {
    let mut rows: Vec<_> = g
        .iter_relationships()
        .filter(|r| r.rel_type == kind)
        .map(|r| {
            let a = &g.get_node(&r.source_id).unwrap().properties;
            let b = &g.get_node(&r.target_id).unwrap().properties;
            (
                a.name.clone(),
                a.file_path.clone(),
                b.name.clone(),
                b.file_path.clone(),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn extensions_are_supported_without_vbnet() {
    for f in [
        "code.bas",
        "CLASS.CLS",
        "form.frm",
        "control.ctl",
        "a.f",
        "a.for",
        "a.F90",
        "a.f95",
    ] {
        assert!(SupportedLanguage::from_filename(f).is_some(), "{f}");
    }
    assert!(SupportedLanguage::from_filename("unsafe.vb").is_none());
}

#[tokio::test]
async fn vb_symbols_calls_typed_receivers_and_modules() {
    let f = Fixture::new(&[
        ("main.bas", "Attribute VB_Name = \"MainModule\"\nPrivate fs As Store\nPublic Sub Main()\n Call Helper\n Dim x As Boolean\n x = fs.Exists(\"x\")\n Utility.Run\nEnd Sub\nPrivate Sub Helper()\nEnd Sub\n"),
        ("store.cls", "Attribute VB_Name = \"Store\"\nPublic Function Exists(ByVal path As String) As Boolean\n Exists = True\nEnd Function\n"),
        ("util.bas", "Attribute VB_Name = \"Utility\"\nPublic Sub Run()\nEnd Sub\n"),
        ("form.frm", "VERSION 5.00\nBegin VB.Form Window\nEnd\nAttribute VB_Name = \"Window\"\nPrivate Sub Form_Load()\n MainModule.Main\nEnd Sub\n"),
    ]);
    let g = f.graph(false).await;
    let calls = edges(&g, RelationshipType::Calls);
    assert_eq!(
        calls
            .iter()
            .map(|e| (e.0.as_str(), e.2.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("Form_Load", "Main"),
            ("Main", "Exists"),
            ("Main", "Helper"),
            ("Main", "Run")
        ]
    );
    assert!(g
        .iter_nodes()
        .any(|n| n.label == NodeLabel::Module && n.properties.name == "MainModule"));
    assert!(edges(&g, RelationshipType::Imports)
        .iter()
        .any(|e| e.1 == "main.bas" && e.3 == "util.bas"));
}

#[tokio::test]
async fn vb_unknown_receivers_private_and_duplicates_do_not_guess() {
    let f = Fixture::new(&[
        ("a.bas", "Attribute VB_Name = \"A\"\nSub Main()\n Dim obj As Object\n obj.Target\n Call Hidden\n Call SharedName\n ' Call Ghost\nEnd Sub\n"),
        ("b.bas", "Attribute VB_Name = \"B\"\nPrivate Sub Hidden()\nEnd Sub\nPublic Sub SharedName()\nEnd Sub\nPublic Sub Target()\nEnd Sub\n"),
        ("c.bas", "Attribute VB_Name = \"C\"\nPublic Sub SharedName()\nEnd Sub\n"),
    ]);
    let g = f.graph(false).await;
    assert!(g.iter_nodes().any(|n| n.properties.name == "Main"));
    assert!(edges(&g, RelationshipType::Calls).is_empty());
}

#[tokio::test]
async fn fortran_use_only_alias_and_scoped_functions() {
    let f = Fixture::new(&[
        ("math.f90", "module mathlib\ncontains\ninteger function value(x)\ninteger :: x\nvalue = x\nend function\nsubroutine hidden()\nend subroutine\nend module\n"),
        ("main.f90", "program main\nuse mathlib, only: local => value\ninteger :: x\nx = local(2)\ncall absent()\nend program\n"),
    ]);
    let g = f.graph(false).await;
    let calls = edges(&g, RelationshipType::Calls);
    assert_eq!(
        calls
            .iter()
            .map(|e| (e.0.as_str(), e.2.as_str()))
            .collect::<Vec<_>>(),
        vec![("main", "value")]
    );
    assert!(edges(&g, RelationshipType::Imports)
        .iter()
        .any(|e| e.1 == "main.f90" && e.3 == "math.f90"));
    assert!(g
        .iter_nodes()
        .any(|n| n.label == NodeLabel::Module && n.properties.name == "mathlib"));
}

#[tokio::test]
async fn fortran_fixed_continuations_and_comments() {
    let f = Fixture::new(&[("old.f", "      SUBROUTINE DRIVER(X)\nC     CALL GHOST\n      REAL X\n      CALL WORK(\n     1 X)\n      X = VALUE(X)\n      END\n      SUBROUTINE WORK(X)\n      REAL X\n      END\n      REAL FUNCTION VALUE(X)\n      REAL X\n      VALUE = X\n      END\n")]);
    let g = f.graph(false).await;
    assert_eq!(
        edges(&g, RelationshipType::Calls)
            .iter()
            .map(|e| e.2.as_str())
            .collect::<Vec<_>>(),
        vec!["VALUE", "WORK"]
    );
    let work = g
        .iter_nodes()
        .find(|n| n.properties.name == "WORK")
        .unwrap();
    assert_eq!(work.properties.start_line, Some(8));
}

#[tokio::test]
async fn fortran_array_and_dummy_procedure_do_not_link_to_homonyms() {
    let f = Fixture::new(&[("x.f90", "subroutine main(callback)\nexternal callback\nreal :: array(10), x\nx = array(1)\ncall callback()\nend subroutine\nreal function array(i)\ninteger i\narray = i\nend function\nsubroutine callback()\nend subroutine\n")]);
    let g = f.graph(false).await;
    assert!(g.iter_nodes().any(|n| n.properties.name == "main"));
    assert!(edges(&g, RelationshipType::Calls).is_empty());
}

#[tokio::test]
async fn vba7_declare_properties_continuation_and_case() {
    let f = Fixture::new(&[("vba.bas", "Attribute VB_Name = \"VbaModule\"\nPrivate Declare PtrSafe Sub ExternalApi Lib \"example\" (ByVal handle As LongPtr)\nPublic Sub Main()\n Call hElPeR( _\n  1)\n ExternalApi 0\n Dim result As Long\n result = Value\nEnd Sub\nPrivate Sub Helper(ByVal x As Long)\nEnd Sub\nPublic Property Get Value() As Long\n Value = 1\nEnd Property\n"),
        ("other.bas", "Attribute VB_Name = \"Other\"\nPublic Sub ExternalApi(ByVal x As Long)\nEnd Sub\n")]);
    let g = f.graph(false).await;
    assert_eq!(
        edges(&g, RelationshipType::Calls)
            .iter()
            .map(|e| e.2.as_str())
            .collect::<Vec<_>>(),
        vec!["Helper", "Value"]
    );
}

#[tokio::test]
async fn fortran_visibility_only_and_unrelated_modules() {
    let f = Fixture::new(&[
        ("m.f90", "module m\nprivate\npublic :: run\ncontains\nsubroutine run()\ncall secret()\nend subroutine\nsubroutine secret()\nend subroutine\nend module\n"),
        ("other.f90", "module other\ncontains\nsubroutine run()\nend subroutine\nend module\n"),
        ("p.f90", "program main\nuse m, only: r => run\ncall r()\ncall run()\ncall secret()\nend program\n"),
    ]);
    let g = f.graph(false).await;
    assert_eq!(
        edges(&g, RelationshipType::Calls)
            .iter()
            .map(|e| (e.0.as_str(), e.2.as_str()))
            .collect::<Vec<_>>(),
        vec![("main", "run"), ("run", "secret")]
    );
    let defines = edges(&g, RelationshipType::Defines);
    assert!(defines.iter().any(|e| e.0 == "m" && e.2 == "run"));
    assert!(!defines.iter().any(|e| e.0 == "run" && e.2 == "secret"));
}

#[tokio::test]
async fn fortran_duplicate_modules_and_missing_use_do_not_fall_back() {
    let f = Fixture::new(&[
        (
            "m.f90",
            "module m\ncontains\nsubroutine work()\nend subroutine\nend module\n",
        ),
        (
            "n.f90",
            "module M\ncontains\nsubroutine work()\nend subroutine\nend module\n",
        ),
        (
            "p.f90",
            "program main\nuse m\ncall work()\nend program\nsubroutine work()\nend subroutine\n",
        ),
    ]);
    let g = f.graph(false).await;
    assert!(edges(&g, RelationshipType::Calls).is_empty());
    assert!(edges(&g, RelationshipType::Imports).is_empty());
}

#[tokio::test]
async fn incremental_removes_stale_legacy_links_and_rebuilds_indices() {
    for (caller, original, target, definition, changed) in [
        (
            "a.bas",
            "Attribute VB_Name = \"A\"\nSub Main()\n B.Work\nEnd Sub\n",
            "b.bas",
            "Attribute VB_Name = \"B\"\nPublic Sub Work()\nEnd Sub\n",
            "Attribute VB_Name = \"C\"\nPublic Sub Work()\nEnd Sub\n",
        ),
        (
            "a.f90",
            "program main\nuse m\ncall work()\nend program\n",
            "b.f90",
            "module m\ncontains\nsubroutine work()\nend subroutine\nend module\n",
            "module n\ncontains\nsubroutine work()\nend subroutine\nend module\n",
        ),
    ] {
        let f = Fixture::new(&[(caller, original), (target, definition)]);
        let before = f.graph(false).await;
        assert_eq!(edges(&before, RelationshipType::Calls).len(), 1);
        fs::write(f.0.join(target), changed).unwrap();
        let after = f.graph(true).await;
        assert!(edges(&after, RelationshipType::Calls).is_empty());
        assert!(edges(&after, RelationshipType::Imports).is_empty());
    }
}

#[tokio::test]
async fn fixed_fortran_sequence_tail_include_and_external_function() {
    let f = Fixture::new(&[
        ("old.F", "      SUBROUTINE MAIN(X)\n      REAL X, VALUE\n      EXTERNAL VALUE\n      X = VALUE(X)\n      END\n"),
        ("value.f90", "real function value(x)\nreal x\nvalue=x\nend function\n"),
        ("wrapper.F90", "module wrapper\n#include \"value.f90\"\nend module\n"),
    ]);
    let g = f.graph(false).await;
    assert_eq!(edges(&g, RelationshipType::Calls).len(), 1);
    assert_eq!(edges(&g, RelationshipType::Calls)[0].3, "value.f90");
    assert!(edges(&g, RelationshipType::Imports)
        .iter()
        .any(|e| e.1 == "wrapper.F90" && e.3 == "value.f90"));
}

#[tokio::test]
async fn vb_project_membership_disambiguates_copied_classes_and_refreshes() {
    let f = Fixture::new(&[
        (
            "main.bas",
            "Attribute VB_Name = \"MainModule\"\nSub Main()\nDim fs As Store\nfs.Work\nEnd Sub\n",
        ),
        (
            "store.cls",
            "Attribute VB_Name = \"Store\"\nPublic Sub Work()\nEnd Sub\n",
        ),
        (
            "tool/store.cls",
            "Attribute VB_Name = \"Store\"\nPublic Sub Work()\nEnd Sub\n",
        ),
        (
            "main.vbp",
            "Module=MainModule; main.bas\nClass=Store; store.cls\n",
        ),
        ("tool/tool.vbp", "Class=Store; store.cls\n"),
    ]);
    let g = f.graph(false).await;
    assert_eq!(edges(&g, RelationshipType::Calls).len(), 1);
    assert_eq!(edges(&g, RelationshipType::Calls)[0].3, "store.cls");
    fs::write(
        f.0.join("main.vbp"),
        "Module=MainModule; main.bas\nClass=Store; tool\\store.cls\n",
    )
    .unwrap();
    let g = f.graph(true).await;
    assert_eq!(edges(&g, RelationshipType::Calls).len(), 1);
    assert_eq!(edges(&g, RelationshipType::Calls)[0].3, "tool/store.cls");
}

#[tokio::test]
async fn fortran_external_names_are_global_not_same_file_preferred() {
    let f = Fixture::new(&[
        (
            "a.f90",
            "program main\ncall work()\nend program\nsubroutine work()\nend subroutine\n",
        ),
        ("b.f90", "subroutine WORK()\nend subroutine\n"),
    ]);
    let g = f.graph(false).await;
    assert!(edges(&g, RelationshipType::Calls).is_empty());
}

#[tokio::test]
async fn fortran_intrinsics_and_unavailable_modules_are_not_guessed() {
    let f=Fixture::new(&[
        ("a.f90","program main\nreal x\nx=sin(1.)\nend program\nreal function sin(x)\nreal x\nsin=x\nend function\n"),
        ("b.f90","subroutine user()\nexternal sin\nreal x\nx=sin(1.)\nend subroutine\n"),
        ("c.f90","program missing\nuse unknown_module\ncall user()\nend program\n"),
    ]);
    let g = f.graph(false).await;
    assert_eq!(
        edges(&g, RelationshipType::Calls)
            .iter()
            .map(|e| (e.0.as_str(), e.2.as_str()))
            .collect::<Vec<_>>(),
        vec![("user", "sin")]
    );
}

#[tokio::test]
async fn ctl_requires_vb_control_header_not_db2_control_text() {
    let f=Fixture::new(&[
        ("DB2.ctl","LOAD DATA INDDN SYSREC\nRESUME YES\nINTO TABLE CARDDEMO.TRANSACTION_TYPE\n"),
        ("button.ctl","VERSION 5.00\nBegin VB.UserControl Button\nEnd\nAttribute VB_Name = \"Button\"\nPrivate Sub UserControl_Initialize()\nEnd Sub\n"),
    ]);
    let g = f.graph(false).await;
    assert!(g
        .iter_nodes()
        .any(|n| n.properties.name == "UserControl_Initialize"));
    assert!(!g.iter_nodes().any(|n| n.properties.file_path == "DB2.ctl"
        && matches!(
            n.label,
            NodeLabel::Module | NodeLabel::Function | NodeLabel::Class
        )));
}

#[tokio::test]
async fn fortran_use_data_shadows_globals_and_conflicting_imports() {
    for declaration in [
        "real :: arr(10)",
        "real :: arr",
        "integer, parameter :: arr = 1",
        "type :: arr\nreal x\nend type",
    ] {
        for import in [
            "use m",
            "use m, only: arr",
            "use m, local => arr",
            "use m, only: local => arr",
        ] {
            let name = if import.contains("local") {
                "local"
            } else {
                "arr"
            };
            let module = format!("module m\n{declaration}\ncontains\nsubroutine bump()\nend subroutine\nend module\n");
            let main = format!("program main\n{import}\nreal :: x\nx = {name}(1)\nend program\n");
            let globals = format!("real function {name}(i)\ninteger i\n{name} = i\nend function\n");
            let f = Fixture::new(&[
                ("m.f90", &module),
                ("main.f90", &main),
                ("global.f90", &globals),
            ]);
            let g = f.graph(false).await;
            assert!(g.iter_nodes().any(|n| n.properties.name == "main"));
            assert!(
                edges(&g, RelationshipType::Calls).is_empty(),
                "{declaration}; {import}: {:?}",
                edges(&g, RelationshipType::Calls)
            );
        }
    }
    // A non-callable import also makes a competing callable import ambiguous.
    for import in [
        "use m\nuse n",
        "use n\nuse m",
        "use m, only: arr, bump\nuse n",
    ] {
        let main =
            format!("program main\n{import}\nreal x\nx = arr(1)\ncall bump()\nend program\n");
        let f = Fixture::new(&[
            ("m.f90", "module m\nreal :: arr(10)\ncontains\nsubroutine bump()\nend subroutine\nend module\n"),
            ("n.f90", "module n\ncontains\nreal function arr(i)\ninteger i\narr = i\nend function\nend module\n"),
            ("main.f90", &main),
        ]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            vec![(
                "main".into(),
                "main.f90".into(),
                "bump".into(),
                "m.f90".into()
            )]
        );
    }
}

#[tokio::test]
async fn fortran_use_private_and_renamed_data_do_not_hide_unimported_names() {
    for (declaration, import) in [
        ("private\nreal :: arr(10)", "use m"),
        ("real, private :: arr(10)", "use m"),
        ("type, private :: arr\nreal x\nend type", "use m"),
        ("real :: arr(10)\nprivate :: arr", "use m"),
        ("real :: arr(10)", "use m, local => arr"),
        ("real :: arr(10)", "use m, only: bump"),
    ] {
        let module = format!(
            "module m\n{declaration}\ncontains\nsubroutine bump()\nend subroutine\nend module\n"
        );
        let main = format!("program main\n{import}\nreal x\nx = arr(1)\nend program\n");
        let f = Fixture::new(&[
            ("m.f90", &module),
            ("main.f90", &main),
            (
                "global.f90",
                "real function arr(i)\ninteger i\narr = i\nend function\n",
            ),
        ]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            vec![(
                "main".into(),
                "main.f90".into(),
                "arr".into(),
                "global.f90".into()
            )]
        );
    }
}

#[tokio::test]
async fn vb_cls_requires_export_evidence_and_preserves_accented_types() {
    let f = Fixture::new(&[
        ("Account.cls", "public class Account { public void save() {} }"),
        ("article.cls", "\\NeedsTeXFormat{LaTeX2e}\n\\ProvidesClass{article}\n"),
        ("accent.cls", "Attribute VB_Name = \"Français\"\r\nPublic Sub Saisie()\r\nEnd Sub\r\n"),
        ("main.bas", "Attribute VB_Name = \"MainModule\"\r\nSub Main()\r\nDim a As Français\r\na.Saisie\r\nEnd Sub\r\n"),
        ("header.cls", "VERSION 1.0 CLASS\nBEGIN\nEND\nPublic Sub Work()\nEnd Sub\n"),
    ]);
    // Reproduce the review's Windows-1252 input, not only an already UTF-8 AST.
    for name in ["accent.cls", "main.bas"] {
        let text = fs::read_to_string(f.0.join(name)).unwrap();
        fs::write(
            f.0.join(name),
            text.chars().map(|c| c as u8).collect::<Vec<_>>(),
        )
        .unwrap();
    }
    let g = f.graph(false).await;
    assert!(!g.iter_nodes().any(|n| n.label == NodeLabel::Class
        && matches!(n.properties.name.as_str(), "Account" | "article")));
    assert!(g
        .iter_nodes()
        .any(|n| n.label == NodeLabel::Class && n.properties.name == "header"));
    assert_eq!(
        edges(&g, RelationshipType::Calls),
        vec![(
            "Main".into(),
            "main.bas".into(),
            "Saisie".into(),
            "accent.cls".into()
        )]
    );
}

#[tokio::test]
async fn fortran_fixed_unicode_columns_and_cached_rejection_diagnostics() {
    // The second é crosses byte offset 72; the closing quote is in column 72.
    let line = format!("      PRINT *, '{}éé'", "a".repeat(53));
    assert_eq!(line.chars().count(), 72);
    let source = format!("      SUBROUTINE DRIVER\n{line}ignored sequence\n      CALL WORK\n      END\n      SUBROUTINE WORK\n      END\n");
    let f = Fixture::new(&[
        ("latin.f", &source),
        (
            "cpp.F",
            "      SUBROUTINE PP\n#ifdef FOO\n      CALL WORK\n#endif\n      END\n",
        ),
        ("free.f", "subroutine freef\nend subroutine\n"),
        ("tabbed.f", "      SUBROUTINE TABBED\n\tREAL X\n      END\n"),
    ]);
    let mut previous = Vec::new();
    for incremental in [false, true] {
        let result = run_pipeline(
            &f.0,
            None,
            PipelineOptions {
                skip_git: true,
                incremental,
                include_docs: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            edges(&result.graph, RelationshipType::Calls),
            vec![(
                "DRIVER".into(),
                "latin.f".into(),
                "WORK".into(),
                "latin.f".into()
            )]
        );
        assert_eq!(result.parse_diagnostics.len(), 3);
        assert!(result.parse_diagnostics.iter().any(|(f, r)| f == "cpp.F"
            && r.contains("line 2: CPP directive in fixed form is unsupported")));
        if incremental {
            assert_eq!(result.parsed_files, 0);
            assert_eq!(result.parse_diagnostics, previous);
        }
        previous = result.parse_diagnostics;
    }
}

#[tokio::test]
async fn vb_headerless_cls_reports_rejection_until_corrected_or_deleted() {
    let f = Fixture::new(&[
        ("foo.cls", "Public Sub Work()\nEnd Sub\n"),
        ("main.bas", "Attribute VB_Name = \"M\"\nSub Main()\nDim f As foo\nSet f = New foo\nf.Work\nEnd Sub\n"),
    ]);
    for incremental in [false, true] {
        let result = run_pipeline(
            &f.0,
            None,
            PipelineOptions {
                skip_git: true,
                incremental,
                include_docs: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            result.parse_diagnostics.len(),
            1,
            "headerless VBA must not disappear silently"
        );
        assert_eq!(result.parse_diagnostics[0].0, "foo.cls");
        assert!(result.parse_diagnostics[0].1.contains("VB_Name"));
        assert!(!result
            .graph
            .iter_nodes()
            .any(|n| n.label == NodeLabel::Class));
        assert!(edges(&result.graph, RelationshipType::Calls).is_empty());
        if incremental {
            assert_eq!(result.parsed_files, 0);
        }
    }
    fs::write(
        f.0.join("foo.cls"),
        "Attribute VB_Name = \"foo\"\nPublic Sub Work()\nEnd Sub\n",
    )
    .unwrap();
    let corrected = run_pipeline(
        &f.0,
        None,
        PipelineOptions {
            skip_git: true,
            incremental: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(corrected.parse_diagnostics.is_empty());
    assert_eq!(
        edges(&corrected.graph, RelationshipType::Calls),
        vec![(
            "Main".into(),
            "main.bas".into(),
            "Work".into(),
            "foo.cls".into()
        )]
    );
    fs::write(f.0.join("foo.cls"), "Public Sub Work()\nEnd Sub\n").unwrap();
    let rejected = run_pipeline(
        &f.0,
        None,
        PipelineOptions {
            skip_git: true,
            incremental: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(rejected.parse_diagnostics.len(), 1);
    fs::remove_file(f.0.join("foo.cls")).unwrap();
    let deleted = run_pipeline(
        &f.0,
        None,
        PipelineOptions {
            skip_git: true,
            incremental: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(deleted.parse_diagnostics.is_empty());
}

#[tokio::test]
async fn fortran_reexported_names_never_fall_back_to_globals() {
    for imports in ["use bridge", "use bridge, only: local => renamed"] {
        let name = if imports.contains("local") {
            "local"
        } else {
            "renamed"
        };
        let main = format!(
            "program main\n{imports}\nreal x\nx = {name}(1)\ncall unrelated()\nend program\n"
        );
        let globals = format!("real function {name}(i)\ninteger i\n{name} = i\nend function\nsubroutine unrelated()\nend subroutine\n");
        let f = Fixture::new(&[
            ("m.f90", "module m\nreal :: arr(10)\nend module\n"),
            ("bridge.f90", "module bridge\nuse middle, only: renamed => arr\nend module\nmodule middle\nuse m\nend module\n"),
            ("main.f90", &main), ("global.f90", &globals),
        ]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            vec![(
                "main".into(),
                "main.f90".into(),
                "unrelated".into(),
                "global.f90".into()
            )]
        );
    }
}

#[tokio::test]
async fn fortran_generic_and_common_names_block_global_homonyms() {
    for declaration in [
        "interface arr\nmodule procedure impl\nend interface",
        "common /blk/ arr(10)",
        "common arr(10)",
        "common /blk/ scalar, arr(10), tail",
    ] {
        let module = format!("module m\n{declaration}\ncontains\nreal function impl(i)\nreal i\nimpl=i\nend function\nend module\n");
        let f = Fixture::new(&[
            ("m.f90", &module),
            (
                "main.f90",
                "program main\nuse m\nreal x\nx=arr(1)\nend program\n",
            ),
            (
                "global.f90",
                "real function arr(i)\ninteger i\narr=i\nend function\n",
            ),
        ]);
        assert!(
            edges(&f.graph(false).await, RelationshipType::Calls).is_empty(),
            "{declaration}"
        );
    }
}

#[tokio::test]
async fn fortran_opaque_reexports_respect_visibility_renaming_and_direct_calls() {
    for (middle, imports) in [
        ("use m\nprivate", "use bridge"),
        ("use m, only: renamed => arr", "use bridge"),
        ("use m", "use bridge, only: direct"),
        (
            "use missing, only: secret\nprivate\npublic :: secret",
            "use bridge, only: direct",
        ),
    ] {
        let bridge = format!("module bridge\n{middle}\npublic :: direct\ncontains\nsubroutine direct()\nend subroutine\nend module\n");
        let main =
            format!("program main\n{imports}\nreal x\nx=arr(1)\ncall direct()\nend program\n");
        let f = Fixture::new(&[
            ("m.f90", "module m\nreal :: arr(10)\nend module\n"),
            ("bridge.f90", &bridge),
            ("main.f90", &main),
            (
                "global.f90",
                "real function arr(i)\ninteger i\narr=i\nend function\n",
            ),
        ]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            vec![
                (
                    "main".into(),
                    "main.f90".into(),
                    "arr".into(),
                    "global.f90".into()
                ),
                (
                    "main".into(),
                    "main.f90".into(),
                    "direct".into(),
                    "bridge.f90".into()
                ),
            ],
            "{middle}; {imports}"
        );
    }
}

#[tokio::test]
async fn fortran_opaque_reexports_handle_cycles_missing_modules_and_callable_collisions() {
    for bridge in [
        "module bridge\nuse loopback\nend module\nmodule loopback\nuse bridge\nreal :: arr(10)\nend module\n",
        "module bridge\nuse missing\nend module\n",
        "module bridge\nuse missing, only: arr\nend module\n",
        "module bridge\nuse inner\nend module\nmodule inner\ncontains\nreal function arr(i)\ninteger i\narr=i\nend function\nend module\n",
    ] {
        for imports in ["use bridge", "use bridge, only: arr"] {
            let main = format!("program main\n{imports}\nuse callable\nreal x\nx=arr(1)\nend program\n");
            let f = Fixture::new(&[
                ("bridge.f90", bridge), ("main.f90", &main),
                ("callable.f90", "module callable\ncontains\nreal function arr(i)\ninteger i\narr=i\nend function\nend module\n"),
            ]);
            assert!(edges(&f.graph(false).await, RelationshipType::Calls).is_empty(), "{bridge}; {imports}");
        }
    }
}

fn bump_helper() -> Vec<(String, String, String, String)> {
    vec![
        (
            "main".into(),
            "main.f90".into(),
            "bump".into(),
            "m.f90".into(),
        ),
        (
            "main".into(),
            "main.f90".into(),
            "helper".into(),
            "helper.f90".into(),
        ),
    ]
}

#[tokio::test]
async fn fortran_standard_and_unknown_reexports_keep_unambiguous_calls() {
    // em4/em5/em/em2: a project module that uses a standard or missing module
    // must not erase its own procedure nor a unique external.
    for uses in [
        "use iso_fortran_env",
        "use iso_c_binding",
        "use ieee_arithmetic",
        "use ieee_exceptions",
        "use ieee_features",
        "use omp_lib",
        "use mpi",
        "use iso_c_binding\n  use omp_lib",
        "use, intrinsic :: iso_fortran_env",
    ] {
        let module = format!(
            "module m\n  {uses}\ncontains\n  subroutine bump()\n  end subroutine\nend module\n"
        );
        let f = Fixture::new(&[
            ("m.f90", &module),
            (
                "main.f90",
                "subroutine main()\n  use m\n  call bump()\n  call helper()\nend subroutine\n",
            ),
            ("helper.f90", "subroutine helper()\nend subroutine\n"),
        ]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            bump_helper(),
            "{uses}"
        );
    }

    // Direct use of a standard module no longer abstains the whole scope.
    // A known export still must not fall back to a global homonym.
    let f = Fixture::new(&[
        (
            "main.f90",
            "subroutine main()\n  use iso_fortran_env\n  real x\n  x = compiler_version()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
        (
            "global.f90",
            "real function compiler_version()\n  compiler_version = 1.0\nend function\n",
        ),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        vec![(
            "main".into(),
            "main.f90".into(),
            "helper".into(),
            "helper.f90".into()
        )]
    );

    // Direct use of a module that is really absent still abstains.
    let f = Fixture::new(&[
        (
            "main.f90",
            "subroutine main()\n  use mpi\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
    ]);
    assert!(edges(&f.graph(false).await, RelationshipType::Calls).is_empty());

    // A project module wins over the intrinsic of the same name.
    let f = Fixture::new(&[
        (
            "iso_fortran_env.f90",
            "module iso_fortran_env\ncontains\n  subroutine bump()\n  end subroutine\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use iso_fortran_env\n  call bump()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        vec![
            (
                "main".into(),
                "main.f90".into(),
                "bump".into(),
                "iso_fortran_env.f90".into()
            ),
            (
                "main".into(),
                "main.f90".into(),
                "helper".into(),
                "helper.f90".into()
            ),
        ]
    );

    // Propagated standard names block only themselves.
    let f = Fixture::new(&[
        (
            "m.f90",
            "module m\n  use iso_fortran_env\ncontains\n  subroutine bump()\n    real x\n    x = compiler_version()\n  end subroutine\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use m\n  real x\n  x = compiler_version()\n  call bump()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
        (
            "global.f90",
            "real function compiler_version()\n  compiler_version = 1.0\nend function\n",
        ),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        bump_helper()
    );

    let f = Fixture::new(&[
        (
            "m.f90",
            "module m\n  use omp_lib\n  use iso_c_binding\ncontains\n  subroutine bump()\n  end subroutine\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use m\n  real x\n  x = omp_get_wtime()\n  x = c_loc(x)\n  x = c_custom(x)\n  call bump()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
        (
            "global.f90",
            "real function omp_get_wtime()\n  omp_get_wtime = 1.0\nend function\nreal function c_loc(x)\n  real x\n  c_loc = x\nend function\nreal function c_custom(x)\n  real x\n  c_custom = x\nend function\n",
        ),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        vec![
            bump_helper()[0].clone(),
            (
                "main".into(),
                "main.f90".into(),
                "c_custom".into(),
                "global.f90".into()
            ),
            bump_helper()[1].clone(),
        ]
    );

    // PRIVATE does not reexport the standard names, and does not publish bump
    // unless it is explicitly public. The external homonym stays available.
    let f = Fixture::new(&[
        (
            "m.f90",
            "module m\n  use iso_fortran_env\n  private\ncontains\n  subroutine bump()\n  end subroutine\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use m\n  real x\n  x = compiler_version()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
        (
            "global.f90",
            "real function compiler_version()\n  compiler_version = 1.0\nend function\n",
        ),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        vec![
            (
                "main".into(),
                "main.f90".into(),
                "compiler_version".into(),
                "global.f90".into()
            ),
            (
                "main".into(),
                "main.f90".into(),
                "helper".into(),
                "helper.f90".into()
            ),
        ]
    );

    // ONLY of a procedure contained in a wildcard module still resolves.
    let f = Fixture::new(&[
        (
            "m.f90",
            "module m\n  use mpi\ncontains\n  subroutine direct()\n  end subroutine\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use m, only: direct\n  call direct()\n  call helper()\nend subroutine\n",
        ),
        ("helper.f90", "subroutine helper()\nend subroutine\n"),
    ]);
    assert_eq!(
        edges(&f.graph(false).await, RelationshipType::Calls),
        vec![
            (
                "main".into(),
                "main.f90".into(),
                "direct".into(),
                "m.f90".into()
            ),
            (
                "main".into(),
                "main.f90".into(),
                "helper".into(),
                "helper.f90".into()
            ),
        ]
    );

    // Homonym: an opaque wildcard and another imported procedure. No link.
    let f = Fixture::new(&[
        ("bridge.f90", "module bridge\n  use missing\nend module\n"),
        (
            "callable.f90",
            "module callable\ncontains\n  real function arr(i)\n    integer i\n    arr = i\n  end function\nend module\n",
        ),
        (
            "main.f90",
            "subroutine main()\n  use bridge\n  use callable\n  real x\n  x = arr(1)\nend subroutine\n",
        ),
    ]);
    assert!(edges(&f.graph(false).await, RelationshipType::Calls).is_empty());
}

#[tokio::test]
async fn fortran_fixed_hash_in_column_6_is_a_continuation() {
    let f = Fixture::new(&[(
        "a.f",
        "      subroutine drv()\n      call work(1,\n     #  2)\n      end\n      subroutine work(a, b)\n      end\n",
    )]);
    let result = run_pipeline(
        &f.0,
        None,
        PipelineOptions {
            skip_git: true,
            include_docs: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        result.parse_diagnostics.is_empty(),
        "{:?}",
        result.parse_diagnostics
    );
    assert_eq!(
        edges(&result.graph, RelationshipType::Calls),
        vec![("drv".into(), "a.f".into(), "work".into(), "a.f".into())]
    );
}

#[tokio::test]
async fn fortran_fixed_indented_cpp_is_rejected_with_persistent_diagnostics() {
    // Column 6 is covered by the positive continuation test above. Every other
    // leading position must reject CPP, including directives in the code area.
    for indent in [6, 7, 12, 0, 1, 2, 3, 4] {
        let padding = " ".repeat(indent);
        let source = format!(
            "      subroutine drv()\n      call work()\n{padding}#ifdef FOO\n      call other()\n{padding}#endif\n      end\n      subroutine work()\n      end\n      subroutine other()\n      end\n"
        );
        let f = Fixture::new(&[("a.F", &source)]);
        for incremental in [false, true] {
            let result = run_pipeline(
                &f.0,
                None,
                PipelineOptions {
                    skip_git: true,
                    include_docs: Some(false),
                    incremental,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(
                result.parse_diagnostics,
                vec![(
                    "a.F".into(),
                    "Fortran unsupported layout: line 3: CPP directive in fixed form is unsupported"
                        .into()
                )],
                "# in column {}, incremental={incremental}",
                indent + 1
            );
            assert!(edges(&result.graph, RelationshipType::Calls).is_empty());
        }
    }
}

#[tokio::test]
async fn fortran_standard_prefix_reexports_respect_transitive_visibility() {
    for (name, bridge, importer, blocked) in [
        ("public chain", "use a", "c", true),
        ("ONLY barrier", "use a, only: anchor", "c", false),
        ("PRIVATE barrier", "use a\n  private", "c", false),
        ("direct PRIVATE import", "use a\n  private", "b", false),
        (
            "explicit PUBLIC through PRIVATE",
            "use a\n  private\n  public :: omp_get_wtime",
            "c",
            true,
        ),
        (
            "direct explicit PUBLIC through PRIVATE",
            "use a\n  private\n  public :: omp_get_wtime",
            "b",
            true,
        ),
    ] {
        let module_b = format!("module b\n  {bridge}\nend module\n");
        let main = format!(
            "subroutine main()\n  use {importer}\n  real x\n  x = omp_get_wtime()\n  call helper()\nend subroutine\n"
        );
        let f = Fixture::new(&[
            (
                "a.f90",
                "module a\n  use omp_lib\ncontains\n  subroutine anchor()\n  end subroutine\nend module\n",
            ),
            ("b.f90", &module_b),
            ("c.f90", "module c\n  use b\nend module\n"),
            ("main.f90", &main),
            (
                "global.f90",
                "real function omp_get_wtime()\n  omp_get_wtime = 1.0\nend function\nsubroutine helper()\nend subroutine\n",
            ),
        ]);
        let mut expected = vec![(
            "main".into(),
            "main.f90".into(),
            "helper".into(),
            "global.f90".into(),
        )];
        if !blocked {
            expected.push((
                "main".into(),
                "main.f90".into(),
                "omp_get_wtime".into(),
                "global.f90".into(),
            ));
        }
        for incremental in [false, true] {
            assert_eq!(
                edges(&f.graph(incremental).await, RelationshipType::Calls),
                expected,
                "{name}, incremental={incremental}"
            );
        }
    }
}

#[tokio::test]
async fn fortran_standard_renames_release_only_the_original_name() {
    for (module, original) in [
        ("omp_lib", "omp_get_wtime"),
        ("iso_fortran_env", "compiler_version"),
    ] {
        let source = format!(
            "subroutine main()\n  use {module}, local => {original}\n  real x\n  x = {original}()\n  x = local()\nend subroutine\n"
        );
        let globals = format!(
            "real function {original}()\n  {original} = 1.0\nend function\nreal function local()\n  local = 1.0\nend function\n"
        );
        let f = Fixture::new(&[("main.f90", &source), ("global.f90", &globals)]);
        assert_eq!(
            edges(&f.graph(false).await, RelationshipType::Calls),
            vec![(
                "main".into(),
                "main.f90".into(),
                original.into(),
                "global.f90".into()
            )],
            "{module}"
        );
    }
}
