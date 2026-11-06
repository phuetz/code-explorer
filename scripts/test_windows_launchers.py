"""Keep the Windows entry points executable after product renames."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[1]


def invalid_function_names(source):
    declarations = re.findall(r"(?mi)^\s*function\s+([^\r\n{]+)\{", source)
    return [name.strip() for name in declarations
            if not re.fullmatch(r"[A-Za-z_][\w:-]*", name.strip())]


class WindowsLauncherTests(unittest.TestCase):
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
