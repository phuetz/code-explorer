"""Exercise the real desktop build script without the GUI/ONNX dependencies.

Run after `cargo fetch --locked`:
    python -m unittest discover -s scripts -p test_desktop_sidecar.py -v
The temporary Cargo package is only a build-script probe, not a desktop build.
"""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / "crates/code-explorer-desktop"


class DesktopSidecarDiagnostic(unittest.TestCase):
    def test_missing_sidecar_has_recovery_commands(self):
        qa = ROOT / "_qa"
        qa.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="desktop-sidecar-", dir=qa) as tmp:
            probe = Path(tmp)
            (probe / "src").mkdir()
            (probe / "src/lib.rs").write_text("", encoding="utf-8")
            # Keep the same dependency versions as the product. The generated
            # probe package is the only lockfile entry Cargo needs to replace.
            lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
            version = next(p["version"] for p in lock["package"] if p["name"] == "tauri-build")
            serde_json_version = next(p["version"] for p in lock["package"] if p["name"] == "serde_json")
            (probe / "Cargo.toml").write_text(
                '[package]\nname = "desktop-sidecar-diagnostic-probe"\n'
                'version = "0.0.0"\nedition = "2021"\n[workspace]\n'
                '[features]\ndefault = []\ndesktop-app = []\n'
                f'[build-dependencies]\nserde_json = "={serde_json_version}"\n'
                f'tauri-build = "={version}"\n',
                encoding="utf-8",
            )
            shutil.copyfile(ROOT / "Cargo.lock", probe / "Cargo.lock")
            shutil.copyfile(DESKTOP / "tauri.conf.json", probe / "tauri.conf.json")
            shutil.copytree(DESKTOP / "icons", probe / "icons")
            # The override allows a red/green run against `git show BASE:...`.
            script = Path(os.environ.get("CODE_EXPLORER_TEST_DESKTOP_BUILD_RS", DESKTOP / "build.rs"))
            shutil.copyfile(script, probe / "build.rs")
            env = dict(os.environ, DEP_TAURI_DEV="true", CARGO_TERM_COLOR="never")
            env.pop("TAURI_CONFIG", None)
            env.pop("CARGO_BUILD_TARGET", None)
            env.setdefault("CARGO_TARGET_DIR", str(probe / "target"))
            # 1) Library build without `desktop-app` succeeds without a sidecar.
            lib_check = subprocess.run(
                ["cargo", "check", "--offline", "--manifest-path", str(probe / "Cargo.toml")],
                cwd=probe, env=env, capture_output=True, text=True, timeout=600,
            )
            self.assertEqual(lib_check.returncode, 0, lib_check.stdout + lib_check.stderr)
            self.assertFalse((probe / "binaries").exists(), "library check must not create a fake sidecar")
            # 2) App build with `desktop-app` enforces the real sidecar and emits diagnostics.
            result = subprocess.run(
                [
                    "cargo", "check", "--offline", "--features", "desktop-app",
                    "--manifest-path", str(probe / "Cargo.toml"),
                ],
                cwd=probe, env=env, capture_output=True, text=True, timeout=600,
            )
            output = result.stdout + result.stderr
            self.assertEqual(result.returncode, 101, output)
            # This also proves the probe reached the real Tauri resource check,
            # rather than failing on an unrelated prerequisite or a test double.
            self.assertIn("resource path `binaries/code-explorer-", output.replace("\\", "/"))
            self.assertIn("doesn't exist", output)
            self.assertIn("Sidecar CLI absent", output)
            self.assertIn(
                "cargo test --workspace --exclude code-explorer-desktop --locked --no-fail-fast",
                output,
            )
            self.assertIn("node crates/code-explorer-desktop/scripts/prepare-sidecar.mjs", output)
            self.assertFalse((probe / "binaries").exists(), "the build must not create a fake sidecar")

            # Cargo runs build scripts on the host even when cross-compiling.
            # Exercise the same executable with Linux and Windows Cargo target
            # metadata; this needs neither target's GUI SDK nor Rust stdlib.
            command = re.search(r"process didn't exit successfully: `([^`]+)`", output)
            self.assertIsNotNone(command, output)
            executable = Path(command[1])
            if os.name == "nt" and executable.suffix != ".exe":
                executable = Path(str(executable) + ".exe")
            out = probe / "target/debug/build/cross-probe/out"
            out.mkdir(parents=True)
            for target, platform, family, extension in (
                ("x86_64-unknown-linux-gnu", "linux", "unix", ""),
                ("x86_64-pc-windows-msvc", "windows", "windows", ".exe"),
            ):
                with self.subTest(target=target):
                    cross_env = dict(
                        env, TARGET=target, CARGO_CFG_TARGET_OS=platform,
                        CARGO_CFG_TARGET_FAMILY=family, CARGO_MANIFEST_DIR=str(probe),
                        OUT_DIR=str(out), CARGO_FEATURE_DESKTOP_APP="1",
                    )
                    cross = subprocess.run(
                        [str(executable)], cwd=probe, env=cross_env,
                        capture_output=True, text=True, timeout=30,
                    )
                    log = cross.stdout + cross.stderr
                    self.assertEqual(cross.returncode, 1, log)
                    self.assertIn(f"code-explorer-{target}{extension}", log)
                    self.assertIn("Sidecar CLI absent", log)
                    self.assertIn("--exclude code-explorer-desktop", log)
                    self.assertIn("scripts/prepare-sidecar.mjs", log)
                    self.assertIn("resource path", log)

            # The explanation must not replace Tauri's configuration handling
            # with a new fatal preflight: an explicit override still works.
            cross_env.update(
                TARGET="x86_64-unknown-linux-gnu", CARGO_CFG_TARGET_OS="linux",
                CARGO_CFG_TARGET_FAMILY="unix", TAURI_CONFIG='{"bundle":{"externalBin":[]}}',
            )
            overridden = subprocess.run(
                [str(executable)], cwd=probe, env=cross_env,
                capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(overridden.returncode, 0, overridden.stdout + overridden.stderr)
            self.assertFalse((probe / "binaries").exists(), "no stub may be created")
            print("Real tauri-build: native/Linux/Windows diagnostics, config override preserved, no stub.")


if __name__ == "__main__":
    unittest.main()
