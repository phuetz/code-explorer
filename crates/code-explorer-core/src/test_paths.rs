//! Recognise test code from its path, so that generated documentation does not
//! present tests as business processes, services or integrations.

/// Test scope shared by architecture, process discovery and documentation.
pub fn is_test_symbol(properties: &crate::graph::types::NodeProperties) -> bool {
    properties.is_test == Some(true)
        || is_test_path(&properties.file_path)
}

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

/// True when a call from `caller_path` to `target_path` would go from
/// production code into test code. Production code never calls its tests (a
/// .NET test project references the production project, not the reverse), so
/// such a resolution is a homonym picked by mistake.
pub fn crosses_into_tests(caller_path: &str, target_path: &str) -> bool {
    !is_test_path(caller_path) && is_test_path(target_path)
}

#[cfg(test)]
mod tests {
    use super::{crosses_into_tests, is_test_path};

    #[test]
    fn only_production_to_test_calls_cross_into_tests() {
        let prod = "src/App/ShellViewModel.cs";
        let test = "src/App.Tests/FakeDialogService.cs";
        assert!(crosses_into_tests(prod, test));
        assert!(!crosses_into_tests(test, prod));
        assert!(!crosses_into_tests(test, test));
        assert!(!crosses_into_tests(prod, "src/App/DialogService.cs"));
    }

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
