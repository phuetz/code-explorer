use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Repo(tempfile::TempDir);

#[test]
fn reprise_go_concrete_return_flow_preserves_wrappers_without_guessing_interfaces() {
    let repo = Repo::new(&[
        ("go.mod", "module example.test/flow\n"),
        (
            "main.go",
            r#"package flow
type Runner interface { Run() }
type Worker struct {}
func helper() {}
func secret() {}
func (w *Worker) Run() { helper() }
func (w *Worker) get() *Worker { return w }
type Box struct { work *Worker }
type Provider struct { *Box }
func (p *Provider) c() Runner { return p.work.get() }
func (p *Provider) wrapper() { p.c().Run() }
func (p *Provider) local() { r := p.c(); r.Run() }
func opaque() Runner { return nil }
func (p *Provider) unknown() { r := opaque(); r.Run() }
func (p *Provider) shadowed() { r := p.c(); r = opaque(); r.Run() }
func (p *Provider) conditional(b bool) Runner { if b { return p.work }; return opaque() }
func (p *Provider) uncertain() { p.conditional(true).Run() }
"#,
        ),
        (
            "other.go",
            "package flow\ntype Other struct {}\nfunc (o *Other) Run() { secret() }\n",
        ),
    ]);
    repo.run(&["analyze", ".", "--skip-git"]);
    for caller in ["wrapper", "local"] {
        let out = repo.run(&["path", caller, "helper", "--json"]);
        let path: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            path["found"], true,
            "{caller}: concrete return flow lost: {out}"
        );
    }
    for caller in ["unknown", "shadowed", "uncertain", "wrapper", "local"] {
        let target = if matches!(caller, "wrapper" | "local") {
            "secret"
        } else {
            "helper"
        };
        let out = repo.run(&["path", caller, target, "--json"]);
        let path: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            path["found"], false,
            "{caller}: inferred an unsupported implementation: {out}"
        );
    }
}

#[test]
fn reprise_go_named_types_and_unique_promotion_keep_real_calls() {
    let repo = Repo::new(&[
        ("go.mod", "module example.test/flow\n"),
        (
            "main.go",
            r#"package flow
func helper() {}
func other() {}
type mods []int
func (m mods) Main() { helper() }
type Root struct{}
func (r Root) dirs() { other() }
type Config struct { *Root }
type Box struct { cfg Config; gomods mods }
func (b *Box) collect() { b.gomods.Main() }
func (b *Box) viaPromoted() { b.cfg.dirs() }
func (b *Box) ambiguous() { b.cfg.dirs() }
type Left struct{}
func (l Left) both() { helper() }
type Right struct{}
func (r Right) both() { other() }
type Mixed struct { Left; Right }
func (m *Mixed) clash() { m.both() }
"#,
        ),
    ]);
    repo.run(&["analyze", ".", "--skip-git"]);
    for (from, to) in [
        ("collect", "Main"),
        ("collect", "helper"),
        ("viaPromoted", "dirs"),
        ("viaPromoted", "other"),
    ] {
        let out = repo.run(&["path", from, to, "--json"]);
        let path: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(path["found"], true, "{from} -> {to} lost: {out}");
    }
    for target in ["helper", "other"] {
        let clash = repo.run(&["path", "clash", target, "--json"]);
        let clash: serde_json::Value = serde_json::from_str(&clash).unwrap();
        assert_eq!(
            clash["found"], false,
            "ambiguous promotion chose {target}: {clash}"
        );
    }
}

#[test]
fn go_repeated_promotion_keeps_the_ambiguity() {
    let repo = Repo::new(&[(
        "main.go",
        r#"package example
type Base struct{}
func (Base) Hit() {}
type Left struct { Base }
type Right struct { Base }
type Diamond struct { Left; Right }
func (d Diamond) Clash() { d.Hit() }
"#,
    )]);
    repo.run(&["analyze", ".", "--skip-git"]);
    let output = repo.run(&["path", "Clash", "Hit", "--json"]);
    let path: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        path["found"], false,
        "the same method is promoted along two paths: {output}"
    );
}

impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        for (path, source) in files {
            let path = repo.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        repo
    }
    fn path(&self) -> PathBuf {
        self.0.path().to_owned()
    }
    fn command(&self, args: &[&str]) -> Output {
        Command::new(
            std::env::var_os("CODE_EXPLORER_TEST_BINARY")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_code-explorer").into()),
        )
        .current_dir(self.path())
        .env("CODE_EXPLORER_HOME", self.path().join("home"))
        .args(args)
        .output()
        .unwrap()
    }
    fn run(&self, args: &[&str]) -> String {
        let out = self.command(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}
