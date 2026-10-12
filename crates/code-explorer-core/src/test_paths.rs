//! Recognise test code from its path, so that generated documentation does not
//! present tests as business processes, services or integrations.

/// Directory names that hold tests, compared case-insensitively.
const TEST_DIRS: &[&str] = &["test", "tests", "__tests__", "spec", "specs"];

/// Suffixes of directory names that hold tests (.NET test projects such as
/// `NexusFile.Services.Tests`, `Foo.UnitTests`), compared case-insensitively.
const TEST_DIR_SUFFIXES: &[&str] = &[
    ".tests",
    ".test",
    ".unittests",
    ".integrationtests",
    ".specs",
];

/// True when `path` (repository-relative, `/` or `\` separated) is test code:
/// it sits under a test directory or a test project, or the file name follows
/// a test convention (`FooTests.cs`, `foo.test.ts`, `test_foo.py`, `foo_test.go`).
pub fn is_test_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let mut segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    let Some(file_name) = segments.pop() else {
        return false;
    };

    let in_test_dir = segments.iter().any(|segment| {
        let lower = segment.to_ascii_lowercase();
        TEST_DIRS.contains(&lower.as_str())
            || TEST_DIR_SUFFIXES
                .iter()
                .any(|suffix| lower.ends_with(suffix))
    });
    if in_test_dir {
        return true;
    }

    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.contains(".test.")
        || lower_name.contains(".spec.")
        || lower_name.contains("_test.")
        || lower_name.contains("_spec.")
        || lower_name.starts_with("test_")
        || lower_name == "conftest.py"
    {
        return true;
    }

    // PascalCase conventions (C#, Java, Kotlin): `FooTests.cs`, `FooTest.java`.
    // Case-sensitive so that `Latest.cs` or `Contest.cs` stay production code.
    let stem = file_name.split('.').next().unwrap_or(file_name);
    stem.len() > "Test".len() && (stem.ends_with("Tests") || stem.ends_with("Test"))
}

#[cfg(test)]
mod tests {
    use super::is_test_path;

    #[test]
    fn recognises_test_directories_and_projects() {
        for path in [
            "tests/NexusFile.App.Tests/E2e/E2ePerfTests.cs",
            "src/PdfCommander.Tests/AnnotationFileServiceTests.cs",
            "external/NotepadCommander/tests/Helpers/FakeLspClient.cs",
            "src/Foo.UnitTests/Builders.cs",
            "web/src/__tests__/app.tsx",
            "pkg\\test\\helpers.py",
        ] {
            assert!(is_test_path(path), "{path} should be test code");
        }
    }

    #[test]
    fn recognises_test_file_names() {
        for path in [
            "src/app.test.ts",
            "src/app.spec.js",
            "pkg/server_test.go",
            "scripts/test_corpus.py",
            "conftest.py",
            "src/Core/ParserTests.cs",
            "src/main/java/FooTest.java",
        ] {
            assert!(is_test_path(path), "{path} should be test code");
        }
    }

    #[test]
    fn leaves_production_code_alone() {
        for path in [
            "src/NexusFile.Services/MediaServerService.cs",
            "src/NexusFile.App/ViewModels/DirectoryTreeNode.cs",
            "src/Core/Latest.cs",
            "src/Contest.cs",
            "src/Testing/Clock.cs",
            "src/attestation.py",
            "Test.cs",
        ] {
            assert!(!is_test_path(path), "{path} should be production code");
        }
    }
}
