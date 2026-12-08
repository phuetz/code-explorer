#!/usr/bin/env python3
"""Run the real desktop HTML builder tests without linking the Tauri runtime."""
from pathlib import Path
import os
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
source = (root / "crates/code-explorer-desktop/src/commands/html_export.rs").read_text()
source = source[source.index("fn build_html("):]
# The extracted file is temporary; preserve the paths used by include_str!.
source = source.replace('include_str!("../../assets/graph/', 'include_str!("' + (root / "crates/code-explorer-desktop/assets/graph").as_posix() + '/')
qa = root / '_qa'
qa.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix="ce-html-export-", dir=qa) as tmp:
    src = Path(tmp) / "html_export.rs"
    binary = Path(tmp) / ("tests.exe" if os.name == 'nt' else "tests")
    src.write_text(source)
    subprocess.run(["rustc", "--edition=2021", "--test", str(src), "-o", str(binary)], check=True)
    subprocess.run([str(binary), "--nocapture"], check=True)
