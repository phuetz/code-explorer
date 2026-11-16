use std::io::Read;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

fn run_test(cmd: &str, args: &[&str]) {
    let mut child = Command::new(cmd)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Failed to spawn");

    if let Some(mut stdout) = child.stdout.take() {
        let mut buf = [0; 100];
        // Read just a little bit
        let _ = stdout.read(&mut buf);
    }
    // child.stdout is dropped here, closing the pipe

    let status = child.wait().expect("Failed to wait");

    // Read stderr to check for panic
    let mut stderr_str = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut stderr_str);
    }

    assert!(
        !stderr_str.contains("panicked"),
        "Found 'panicked' in stderr:\n{}",
        stderr_str
    );

    #[cfg(unix)]
    {
        // Assert that the process was terminated by SIGPIPE (13)
        // or exited without panic (0, 141, or another code depending on context,
        // but no panic signal/101 code).
        if let Some(signal) = status.signal() {
            assert_eq!(signal, 13, "Expected SIGPIPE (13), got {}", signal);
        } else {
            let code = status.code().unwrap_or(-1);
            assert!(
                code != 101,
                "Expected not to exit with 101 (panic), got {}",
                code
            );
        }
    }

    #[cfg(not(unix))]
    {
        // Pas de SIGPIPE ici : `closed_pipe` quitte avec le code 0 sur tube
        // fermé. Si le programme a fini d'écrire avant la fermeture, son code
        // normal est admis ; seule la panique (101) est exclue.
        let code = status.code().unwrap_or(-1);
        assert!(
            code != 101,
            "Expected not to exit with 101 (panic), got {}",
            code
        );
    }
}

#[test]
fn test_cli_broken_pipe_status() {
    let bin = env!("CARGO_BIN_EXE_code-explorer");
    run_test(bin, &["status"]);
}

#[test]
fn test_cli_broken_pipe_query() {
    let bin = env!("CARGO_BIN_EXE_code-explorer");
    run_test(bin, &["query", "main"]);
}

#[test]
fn test_cli_broken_pipe_analyze_help() {
    let bin = env!("CARGO_BIN_EXE_code-explorer");
    run_test(bin, &["analyze", "--help"]);
}

#[cfg(unix)]
#[test]
fn argon_closed_stdout_exits_with_zero() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    let (reader, writer) = UnixStream::pair().unwrap();
    drop(reader); // No reader exists before the child starts, so EPIPE is deterministic.
    let writer: OwnedFd = writer.into();
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .arg("status")
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
}
