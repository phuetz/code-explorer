use std::{fs, process::Command};

#[test]
fn inline_constructor_resolves_inherited_method_but_not_unknown_factory() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("signing.py"), "def salted_hmac():\n    return 1\nclass Signer:\n    def sign_object(self):\n        return self.sign()\n    def sign(self):\n        return salted_hmac()\nclass TimestampSigner(Signer):\n    pass\ndef dumps():\n    return TimestampSigner().sign_object()\ndef unknown():\n    return opaque().sign_object()\n").unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    run(&["analyze", ".", "--skip-git"]);
    let csv = fs::read_to_string(dir.path().join(".codeexplorer/csv/CodeRelation.csv")).unwrap();
    let has_call = |from: &str, to: &str| {
        csv.lines().any(|line| {
            let parts: Vec<_> = line.split(',').collect();
            parts.len() >= 3
                && parts[0].ends_with(from)
                && parts[1].ends_with(to)
                && parts[2] == "CALLS"
        })
    };
    assert!(
        has_call(":dumps", ":sign_object"),
        "missing inherited constructor call: {csv}"
    );
    assert!(!has_call(":unknown", ":sign_object"));
}
