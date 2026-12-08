#!/usr/bin/env python3
"""Run production filesystem functions without the Tauri/ONNX runtime.

The same tests are also registered in the Desktop crate. Extract exact function
bodies (no reimplementation), link Cargo-built dependencies, and clean the QA
compilation directory on exit. First build code-explorer-core with Cargo.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
p = argparse.ArgumentParser(description=__doc__)
p.add_argument('suite', choices=['workflow', 'vault'])
a = p.parse_args()
deps = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')) / 'debug/deps'

def function(path, name):
    text = (ROOT / path).read_text()
    start = text.index('fn ' + name + '(')
    # Top-level closing braces are unindented in these rustfmt-formatted files.
    start = text.rfind('\n', 0, start) + 1
    end = text.index('\n}', start) + 2
    return text[start:end]

source = ''
if a.suite == 'workflow':
    security = ROOT / 'crates/code-explorer-desktop/src/security.rs'
    if security.exists():
        source += '#[path = "' + security.as_posix() + '"] mod security;\n'
    source += function('crates/code-explorer-desktop/src/commands/workflows.rs', 'run_read_file')
    test_path = 'crates/code-explorer-desktop/src/commands/tests/workflow_read.rs'
else:
    main = 'nexus-brain/src-tauri/src/main.rs'
    text = (ROOT / main).read_text()
    source += 'use regex::Regex; use serde::{Serialize, Deserialize}; use std::collections::HashSet; use std::path::{Path, PathBuf}; use walkdir::WalkDir;\n'
    source += text[text.index('#[derive(Debug, Serialize, Deserialize)]'):text.index('#[tauri::command]')]
    source += '#[path = "' + (ROOT / 'nexus-brain/src-tauri/src/vault_access.rs').as_posix() + '"] mod vault_access; use vault_access::VaultAccess;\n'
    for name in ['resolve_note_path', 'note_id_from_path', 'link_target_id', 'get_vault_graph_inner', 'read_note_inner', 'save_note_inner', 'read_bounded_note']:
        source += function(main, name) + '\n'
    for name in ['read_note_content']:
        if 'fn ' + name + '(' in text: source += function(main, name) + '\n'
    test_path = 'nexus-brain/src-tauri/src/security_tests.rs'
source += '\n#[path = "' + (ROOT / test_path).as_posix() + '"] mod read_security_tests;\n'
qa = ROOT / '_qa'
qa.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix='desktop-security-', dir=qa) as temp:
    path = Path(temp)
    (path / 'test.rs').write_text(source)
    cmd = ['rustc', '--edition=2021', '--test', str(path / 'test.rs'), '-L', 'dependency=' + str(deps), '-o', str(path / 'tests')]
    for name in ['serde_json', 'serde', 'regex', 'walkdir', 'code_explorer_core']:
        libraries = sorted(deps.glob('lib' + name + '-*.rlib'), key=lambda f: f.stat().st_mtime, reverse=True)
        if libraries:
            cmd += ['--extern', name + '=' + str(libraries[0])]
    subprocess.run(cmd, check=True)
    env = dict(os.environ, TMPDIR=str(path.resolve()))
    raise SystemExit(subprocess.run([str(path / 'tests'), '--nocapture'], env=env).returncode)
