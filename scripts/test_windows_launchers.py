"""Keep the Windows entry points executable after product renames."""
from pathlib import Path
import os
import re
import runpy
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]


def invalid_function_names(source):
    declarations = re.findall(r"(?mi)^\s*function\s+([^\r\n{]+)\{", source)
    return [name.strip() for name in declarations
            if not re.fullmatch(r"[A-Za-z_][\w:-]*", name.strip())]


class WindowsLauncherTests(unittest.TestCase):
    @unittest.skipUnless(os.name == 'nt', 'Windows batch launcher')
    def test_release_cli_honors_cargo_target_and_rejects_missing_binary(self):
        qa = ROOT / '_qa'
        qa.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix='release-launcher-', dir=qa) as folder:
            root = Path(folder)
            tools = root / 'tools'
            tools.mkdir()
            (tools / 'cargo.cmd').write_bytes(b'@exit /b 1\r\n')
            (tools / 'python.cmd').write_bytes(b'@exit /b 0\r\n')
            target = root / 'target with spaces'
            binary = target / 'release/code-explorer.exe'
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b'fixture')
            env = {**os.environ, 'CARGO_TARGET_DIR': str(target),
                   'PATH': str(tools) + os.pathsep + os.environ['SYSTEMROOT'] + '\\System32'}
            command = ['cmd.exe', '/d', '/c', str(ROOT / 'build-release.bat'), 'cli']
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(str(binary), result.stdout)
            self.assertIn('(0 MB)', result.stdout)
            binary.unlink()
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('binary not found', result.stdout)

    def test_html_export_keeps_temporary_sources_in_repository(self):
        class ReachedSandbox(Exception):
            pass

        with patch('tempfile.TemporaryDirectory', side_effect=ReachedSandbox) as sandbox:
            with self.assertRaises(ReachedSandbox):
                runpy.run_path(str(ROOT / 'scripts/test-html-export.py'))
        directory = Path(sandbox.call_args.kwargs['dir']).resolve()
        self.assertTrue(directory.is_relative_to(ROOT / '_qa'), directory)

    def test_fallback_rejects_spaces_in_function_identifiers(self):
        self.assertEqual(invalid_function_names("function Invoke-Example Cli {"),
                         ["Invoke-Example Cli"])
        self.assertEqual(invalid_function_names("function Invoke-ExampleCli {"), [])

    def test_powershell_syntax(self):
        script = ROOT / "scripts/code-explorer.ps1"
        self.assertEqual(invalid_function_names(script.read_text()), [])
        if pwsh := shutil.which("pwsh"):
            command = ("$tokens=$null; $errors=$null; "
                       "[System.Management.Automation.Language.Parser]::ParseFile("
                       "$env:CODE_EXPLORER_PS_TEST, [ref]$tokens, [ref]$errors) | Out-Null; "
                       "if ($errors.Count) { $errors | Out-String | Write-Error; exit 1 }")
            subprocess.run([pwsh, "-NoProfile", "-Command", command],
                           env={**os.environ, "CODE_EXPLORER_PS_TEST": str(script)},
                           check=True, capture_output=True, text=True)

    def test_documented_launchers_exist_and_target_the_script(self):
        for name in ("code-explorer.cmd", "check-code-explorer.cmd",
                     "doctor-code-explorer.cmd"):
            with self.subTest(name=name):
                content = (ROOT / name).read_bytes()
                self.assertIn(b'%~dp0scripts\\code-explorer.ps1', content)
                self.assertNotIn(b"\n", content.replace(b"\r\n", b""))


if __name__ == "__main__":
    unittest.main()
