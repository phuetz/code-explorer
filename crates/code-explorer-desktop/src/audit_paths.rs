use crate::{
    commands::{files, html_export, user_bundle, wiki},
    state::AppState,
};
use std::io::Write;
use tauri::Manager;

#[tokio::test]
async fn rejects_sensitive_and_oversized_source_reads() {
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    std::fs::write(root.path().join(".env"), "synthetic-secret").unwrap();
    std::fs::write(root.path().join("huge.rs"), "x".repeat(1_048_577)).unwrap();
    for file in [".env", "huge.rs"] {
        assert!(
            files::read_file_content(app.state(), file.into(), None, None)
                .await
                .is_err(),
            "{file}"
        );
    }
    std::fs::write(root.path().join("small.rs"), "fn small() {}\n").unwrap();
    assert!(
        files::read_file_content(app.state(), "small.rs".into(), None, None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn html_rejects_outside_before_creating_directories() {
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    let path = root.path().join("outside/new/report.html");
    assert!(html_export::export_interactive_html(
        app.state(),
        html_export::HtmlExportRequest {
            out_path: Some(path.display().to_string()),
            max_nodes: None
        }
    )
    .await
    .is_err());
    assert!(!root.path().join("outside").exists());
}

#[tokio::test]
async fn bundle_rejects_outside_before_creating_directories() {
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    let path = root.path().join("outside/new/bundle.zip");
    assert!(user_bundle::user_bundle_export(
        app.state(),
        user_bundle::BundleExportRequest {
            out_path: Some(path.display().to_string())
        }
    )
    .await
    .is_err());
    assert!(!root.path().join("outside").exists());
}

#[tokio::test]
async fn bundle_import_only_restores_first_level_json() {
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    let zip_path = root.path().join("hostile.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
    for name in [
        "notebooks/nested/run.sh",
        "notebooks/run.exe",
        "notebooks/a.json",
        "notebooks/../outside.json",
        "notebooks/evil\\path.json",
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"{}").unwrap();
    }
    zip.finish().unwrap();
    let result = user_bundle::user_bundle_import(
        app.state(),
        user_bundle::BundleImportRequest {
            bundle_path: zip_path.display().to_string(),
            overwrite: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(result.restored, 1);
    assert_eq!(result.entries, ["notebooks/a.json"]);
    assert!(!root.path().join(".codeexplorer/notebooks/nested").exists());
}

#[tokio::test]
async fn wiki_rejects_outside_before_creating_directories() {
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    let path = root.path().join("outside/wiki");
    assert!(wiki::wiki_generate(
        app.handle().clone(),
        app.state(),
        wiki::WikiGenerateRequest {
            out_dir: Some(path.display().to_string()),
            ..Default::default()
        }
    )
    .await
    .is_err());
    assert!(!root.path().join("outside").exists());
    let output = html_export::export_interactive_html(
        app.state(),
        html_export::HtmlExportRequest {
            out_path: None,
            max_nodes: None,
        },
    )
    .await
    .unwrap();
    assert!(std::path::Path::new(&output.path).is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn bundle_import_rejects_preexisting_symlink() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let app = tauri::test::mock_app();
    app.manage(AppState::synthetic(root.path()).await);
    let outside = root.path().join("outside.json");
    std::fs::write(&outside, "unchanged").unwrap();
    symlink(&outside, root.path().join(".codeexplorer/bookmarks.json")).unwrap();
    let zip_path = root.path().join("hostile.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
    zip.start_file("bookmarks.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap();
    assert!(user_bundle::user_bundle_import(
        app.state(),
        user_bundle::BundleImportRequest {
            bundle_path: zip_path.display().to_string(),
            overwrite: true
        }
    )
    .await
    .is_err());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
}
