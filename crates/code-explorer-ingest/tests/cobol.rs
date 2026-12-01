use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "ce-cobol-{}-{}",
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

const MAIN: &str = "       identification division.\n       program-id. MAIN.\n       data division.\n       working-storage section.\n       copy shared.\n       procedure division.\n           perform START-WORK.\n           goback.\n       START-WORK.\n           perform FINISH-WORK.\n           call 'HELPER'.\n       FINISH-WORK.\n           exit.\n";
const HELPER: &str = "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. HELPER.\n       PROCEDURE DIVISION.\n           GOBACK.\n       FINISH-WORK.\n           EXIT.\n";

#[test]
fn legacy_extension_detection() {
    for name in ["A.CBL", "a.cob", "a.cobol", "a.CPY"] {
        assert_eq!(
            SupportedLanguage::from_filename(name),
            Some(SupportedLanguage::Cobol)
        );
    }
    for name in ["a.vb", "a.bas", "a.cls", "a.frm", "a.f", "a.f90", "a.F90"] {
        assert_eq!(SupportedLanguage::from_filename(name), None);
    }
}

#[tokio::test]
async fn fixed_format_symbols_calls_copybooks_and_incremental() {
    let f = Fixture::new(&[
        ("MAIN.CBL", MAIN),
        ("helper.cob", HELPER),
        (
            "copy/SHARED.CPY",
            "       01 RECORD-AREA.\n          05 ACCOUNT-ID PIC 9(8).\n",
        ),
    ]);
    let g = f.graph(false).await;
    let calls = edges(&g, RelationshipType::Calls);
    assert_eq!(
        calls,
        vec![
            (
                "MAIN".into(),
                "MAIN.CBL".into(),
                "START-WORK".into(),
                "MAIN.CBL".into()
            ),
            (
                "START-WORK".into(),
                "MAIN.CBL".into(),
                "FINISH-WORK".into(),
                "MAIN.CBL".into()
            ),
            (
                "START-WORK".into(),
                "MAIN.CBL".into(),
                "HELPER".into(),
                "helper.cob".into()
            ),
        ]
    );
    assert_eq!(edges(&g, RelationshipType::Imports).len(), 1);
    assert!(g.iter_nodes().any(|n| n.label == NodeLabel::Variable
        && n.properties.name == "ACCOUNT-ID"
        && n.properties.start_line == Some(2)));
    assert_eq!(calls, edges(&f.graph(true).await, RelationshipType::Calls));
    // Removing a PERFORM must remove its edge on incremental re-indexing.
    fs::write(
        f.0.join("MAIN.CBL"),
        MAIN.replace("           perform FINISH-WORK.\n", ""),
    )
    .unwrap();
    let changed = f.graph(true).await;
    assert_eq!(edges(&changed, RelationshipType::Calls).len(), 2);
}

#[tokio::test]
async fn no_links_from_comments_dynamic_calls_ranges_or_external_homonyms() {
    let source = "000100 IDENTIFICATION DIVISION.\n000200 PROGRAM-ID. TESTPROG.\n000300 DATA DIVISION.\n000400 WORKING-STORAGE SECTION.\n000500 01 TARGET-NAME PIC X(8) VALUE 'HELPER'.\n000600 PROCEDURE DIVISION.\n000700*    PERFORM COMMENTED.\n000800     CALL TARGET-NAME.\n000900     PERFORM FIRST-PARA THRU LAST-PARA.\n001000     PERFORM EXTERNAL-PARA.\n001100     GOBACK.\n001200 FIRST-PARA.\n001300     EXIT.\n001400 LAST-PARA.\n001500     EXIT.\n";
    let other = HELPER.replace("FINISH-WORK", "EXTERNAL-PARA");
    let f = Fixture::new(&[("main.cbl", source), ("other.cbl", &other)]);
    let g = f.graph(false).await;
    assert!(
        edges(&g, RelationshipType::Calls).is_empty(),
        "{:?}",
        edges(&g, RelationshipType::Calls)
    );
    assert!(!g.iter_nodes().any(|n| n.properties.name == "COMMENTED"));
    let notes: Vec<_> = g
        .iter_nodes()
        .flat_map(|n| n.properties.ambiguous_calls.iter().flatten())
        .collect();
    assert!(notes.iter().any(|n| n.contains("Dynamic CALL")));
    assert!(notes.iter().any(|n| n.contains("range not expanded")));
    assert!(notes.iter().any(|n| n.contains("EXTERNAL-PARA")));
}

#[tokio::test]
async fn duplicate_programs_and_copybooks_are_not_arbitrarily_resolved() {
    let f = Fixture::new(&[
        ("main.cbl", MAIN),
        ("one/helper.cbl", HELPER),
        ("two/helper.cbl", HELPER),
        ("one/shared.cpy", "       01 A PIC X.\n"),
        ("two/shared.cpy", "       01 B PIC X.\n"),
    ]);
    let g = f.graph(false).await;
    assert!(edges(&g, RelationshipType::Imports).is_empty());
    assert!(!edges(&g, RelationshipType::Calls)
        .iter()
        .any(|e| e.2 == "HELPER"));
    assert!(g
        .iter_nodes()
        .flat_map(|n| n.properties.ambiguous_calls.iter().flatten())
        .any(|n| n.contains("2 PROGRAM-ID candidates")));
}

#[tokio::test]
async fn paragraph_homonyms_in_sections_keep_their_own_identity() {
    let f = Fixture::new(&[("sections.cbl", "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. SCOPES.\n       PROCEDURE DIVISION.\n           PERFORM DUPLICATE-PARA.\n       FIRST-SECTION SECTION.\n       A-PARA.\n           PERFORM DUPLICATE-PARA.\n       DUPLICATE-PARA.\n           EXIT.\n       SECOND-SECTION SECTION.\n       B-PARA.\n           PERFORM DUPLICATE-PARA.\n       DUPLICATE-PARA.\n           EXIT.\n")]);
    let g = f.graph(false).await;
    let targets: Vec<_> = g
        .iter_nodes()
        .filter(|n| n.properties.name == "DUPLICATE-PARA")
        .collect();
    assert_eq!(targets.len(), 2);
    assert_ne!(targets[0].id, targets[1].id);
    let calls: Vec<_> = g
        .iter_relationships()
        .filter(|e| e.rel_type == RelationshipType::Calls)
        .collect();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].target_id, calls[1].target_id);
    assert!(!edges(&g, RelationshipType::Calls)
        .iter()
        .any(|e| e.0 == "SCOPES"));
}

#[tokio::test]
async fn free_format_is_not_misrepresented_as_fixed_format() {
    let f = Fixture::new(&[(
        "free.cbl",
        "identification division.\nprogram-id. FREEPROG.\nprocedure division.\n    stop run.\n",
    )]);
    let g = f.graph(false).await;
    assert!(!g.iter_nodes().any(|n| n.label == NodeLabel::Function));
}

#[tokio::test]
async fn inline_perform_and_complex_copy_do_not_create_false_dependencies() {
    let src = "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. INLINE-PROG.\n       DATA DIVISION.\n       WORKING-STORAGE SECTION.\n       COPY AREA REPLACING ==OLD== BY ==NEW==.\n       COPY AREA OF LIBRARY.\n       PROCEDURE DIVISION.\n       MAIN-PARA.\n           PERFORM UNTIL WS-EOF = 'Y'\n               READ INFILE\n                   AT END\n                       SET WS-EOF TO TRUE\n               END-READ\n           END-PERFORM.\n";
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&code_explorer_ingest::grammar::get_language(
            SupportedLanguage::Cobol,
        ))
        .unwrap();
    assert!(!parser.parse(src, None).unwrap().root_node().has_error());
    let f = Fixture::new(&[("inline.cbl", src), ("area.cpy", "       01 OLD PIC X.\n")]);
    let g = f.graph(false).await;
    assert!(edges(&g, RelationshipType::Calls).is_empty());
    assert!(edges(&g, RelationshipType::Imports).is_empty());
}

#[tokio::test]
async fn sequence_only_lines_and_decorative_fixed_comments_are_supported() {
    let source = MAIN.replace(
        "       procedure division.",
        "123456\n  ***************************\n       procedure division.",
    );
    let f = Fixture::new(&[("main.cbl", &source)]);
    let g = f.graph(false).await;
    assert!(g
        .iter_nodes()
        .any(|n| n.properties.name == "MAIN" && n.label == NodeLabel::Function));
    assert_eq!(edges(&g, RelationshipType::Calls).len(), 2);
}

#[tokio::test]
async fn alphanumeric_sequence_areas_preserve_symbols_and_calls() {
    let marked = MAIN
        .lines()
        .enumerate()
        .map(|(i, line)| format!("CR{:04}{}\n", i + 1, &line[6..]))
        .collect::<String>();
    let original = Fixture::new(&[("main.cbl", MAIN), ("helper.cbl", HELPER)])
        .graph(false)
        .await;
    let modified = Fixture::new(&[("main.cbl", &marked), ("helper.cbl", HELPER)])
        .graph(false)
        .await;
    assert_eq!(original.node_count(), modified.node_count());
    assert_eq!(
        edges(&original, RelationshipType::Calls),
        edges(&modified, RelationshipType::Calls)
    );
}

#[tokio::test]
async fn defines_uses_structural_parents_and_calls_keep_lexical_owners() {
    let source = "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. STRUCTURE.\n       PROCEDURE DIVISION.\n       TOP-A.\n           PERFORM TOP-B.\n       TOP-B.\n           EXIT.\n       FIRST-SECTION SECTION.\n       FIRST-A.\n           PERFORM FIRST-B.\n       FIRST-B.\n           EXIT.\n       SECOND-SECTION SECTION.\n       SECOND-A.\n           PERFORM FIRST-A.\n";
    let g = Fixture::new(&[("structure.cbl", source)])
        .graph(false)
        .await;
    let definitions: Vec<_> = edges(&g, RelationshipType::Defines)
        .into_iter()
        .filter(|e| e.0 != "structure.cbl")
        .map(|e| (e.0, e.2))
        .collect();
    assert_eq!(
        definitions,
        vec![
            ("FIRST-SECTION".into(), "FIRST-A".into()),
            ("FIRST-SECTION".into(), "FIRST-B".into()),
            ("SECOND-SECTION".into(), "SECOND-A".into()),
            ("STRUCTURE".into(), "FIRST-SECTION".into()),
            ("STRUCTURE".into(), "SECOND-SECTION".into()),
            ("STRUCTURE".into(), "TOP-A".into()),
            ("STRUCTURE".into(), "TOP-B".into()),
        ]
    );
    let calls: Vec<_> = edges(&g, RelationshipType::Calls)
        .into_iter()
        .map(|e| (e.0, e.2))
        .collect();
    assert_eq!(
        calls,
        vec![
            ("FIRST-A".into(), "FIRST-B".into()),
            ("SECOND-A".into(), "FIRST-A".into()),
            ("TOP-A".into(), "TOP-B".into())
        ]
    );
}

#[tokio::test]
async fn liveness_explains_the_caller_without_internal_edge_ids() {
    let g = Fixture::new(&[("main.cbl", MAIN)]).graph(false).await;
    let target = g
        .iter_nodes()
        .find(|n| n.properties.name == "FINISH-WORK")
        .unwrap();
    assert_eq!(
        target.properties.liveness_status.as_deref(),
        Some("referenced")
    );
    let reason = target.properties.liveness_reason.as_deref().unwrap();
    assert!(reason.contains("START-WORK @ main.cbl:9"), "{reason}");
    assert!(reason.contains("COBOL PERFORM @ main.cbl:10"), "{reason}");
    assert!(!reason.contains("cobol_CALLS_"), "{reason}");
}

#[tokio::test]
async fn static_call_index_is_case_insensitive_and_rebuilt_after_program_changes() {
    let main = MAIN.replace("'HELPER'", "'hElPeR'");
    let f = Fixture::new(&[("main.cbl", &main), ("helper.cbl", HELPER)]);
    assert!(edges(&f.graph(false).await, RelationshipType::Calls)
        .iter()
        .any(|e| e.2 == "HELPER"));
    fs::write(f.0.join("duplicate.cbl"), HELPER).unwrap();
    let ambiguous = f.graph(true).await;
    assert!(!edges(&ambiguous, RelationshipType::Calls)
        .iter()
        .any(|e| e.2 == "HELPER"));
    fs::write(
        f.0.join("duplicate.cbl"),
        HELPER.replace("HELPER", "DIFFERENT"),
    )
    .unwrap();
    assert!(edges(&f.graph(true).await, RelationshipType::Calls)
        .iter()
        .any(|e| e.2 == "HELPER"));
    fs::write(f.0.join("helper.cbl"), HELPER.replace("HELPER", "RENAMED")).unwrap();
    let missing = f.graph(true).await;
    assert!(!edges(&missing, RelationshipType::Calls)
        .iter()
        .any(|e| e.2 == "HELPER"));
    assert!(missing
        .iter_nodes()
        .flat_map(|n| n.properties.ambiguous_calls.iter().flatten())
        .any(|note| note.contains("0 PROGRAM-ID candidates")));
}
