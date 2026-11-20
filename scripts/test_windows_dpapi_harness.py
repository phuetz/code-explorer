"""Fast, synthetic checks for the Windows DPAPI test harness.

These tests deliberately do not claim to exercise DPAPI or an interactive
desktop.  Cargo and the product binary are never started: PowerShell fixtures
replace ``Invoke-LotCheck`` at the capture boundary.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
QA = ROOT / "_qa"
SCRIPTS = ROOT / "scripts" / "windows-dpapi"
LM_STATE = ROOT / ".flotte" / "qa" / "home" / "lm-resizer"


@unittest.skipUnless(os.name == "nt", "Windows PowerShell harness")
class WindowsDpapiHarnessTests(unittest.TestCase):
    lm_resizer_calls = 0

    @classmethod
    def setUpClass(cls):
        QA.mkdir(exist_ok=True)
        LM_STATE.mkdir(parents=True, exist_ok=True)
        if not shutil.which("powershell.exe"):
            raise unittest.SkipTest("powershell.exe is unavailable")
        if not shutil.which("lm-resizer"):
            raise unittest.SkipTest("lm-resizer is unavailable")

    @classmethod
    def tearDownClass(cls):
        print(f"LM Resizer calls: {cls.lm_resizer_calls}")

    def fixture(self):
        return tempfile.TemporaryDirectory(prefix="windows-dpapi-", dir=QA)

    def copy_scripts(self, lot_root: Path) -> Path:
        destination = lot_root / "scripts" / "windows-dpapi"
        shutil.copytree(SCRIPTS, destination)
        return destination

    def run_powershell(self, arguments, *, overrides=None):
        env = {
            **os.environ,
            "LM_RESIZER_STATE_DIR": str(LM_STATE),
            **(overrides or {}),
        }
        command = [
            "lm-resizer",
            "exec",
            "--json",
            "--",
            "powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            *arguments,
        ]
        type(self).lm_resizer_calls += 1
        completed = subprocess.run(
            command,
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
        )
        try:
            capture = json.loads(completed.stdout)
        except json.JSONDecodeError as error:
            self.fail(f"invalid lm-resizer JSON: {error}\n{completed.stdout}\n{completed.stderr}")
        self.assertEqual(completed.returncode, capture["exit_code"],
                         completed.stdout + completed.stderr)
        capture["lm_resizer_stderr"] = completed.stderr
        return capture

    def test_env_lot_preserves_profile_and_configures_offline_cargo_under_qa(self):
        with self.fixture() as folder:
            lot_root = Path(folder)
            scripts = self.copy_scripts(lot_root)
            inherited = {
                "HOME": str(lot_root / "profile-home"),
                "USERPROFILE": str(lot_root / "profile-user"),
                "APPDATA": str(lot_root / "profile-roaming"),
                "LOCALAPPDATA": str(lot_root / "profile-local"),
            }
            command = (
                ". $env:HARNESS_SCRIPT; "
                "[pscustomobject]@{HOME=$env:HOME;USERPROFILE=$env:USERPROFILE;"
                "APPDATA=$env:APPDATA;LOCALAPPDATA=$env:LOCALAPPDATA;"
                "CARGO_HOME=$env:CARGO_HOME;CARGO_NET_OFFLINE=$env:CARGO_NET_OFFLINE} "
                "| ConvertTo-Json -Compress"
            )
            capture = self.run_powershell(
                ["-Command", command],
                overrides={**inherited, "HARNESS_SCRIPT": str(scripts / "env-lot.ps1")},
            )

            self.assertEqual(capture["exit_code"], 0, capture["output"])
            values = json.loads(capture["output"].strip())
            for name, expected in inherited.items():
                self.assertEqual(values[name], expected, name)
            cargo_home = Path(values["CARGO_HOME"]).resolve()
            self.assertTrue(cargo_home.is_relative_to((lot_root / "_qa").resolve()), cargo_home)
            self.assertIsNone(values["CARGO_NET_OFFLINE"])
            config = (cargo_home / "config.toml").read_text(encoding="utf-8-sig")
            self.assertIn("[net]", config)
            self.assertIn("offline = true", config)

    def test_run_session1_rejects_synthetic_session_zero_before_setup(self):
        with self.fixture() as folder:
            lot_root = Path(folder)
            scripts = self.copy_scripts(lot_root)
            capture = self.run_powershell(
                ["-Command", (
                    "function global:Get-Process { param($Id) "
                    "[pscustomobject]@{SessionId=0} }; & $env:SESSION_SCRIPT"
                )],
                overrides={"SESSION_SCRIPT": str(scripts / "run-session1.ps1")},
            )

            self.assertNotEqual(capture["exit_code"], 0, capture["output"])
            self.assertIn("Session interactive 1 attendue, session 0 observee", capture["output"])
            self.assertFalse(lot_root.joinpath("_qa").exists(),
                             "env-lot.ps1 ran before the session guard")

    def test_run_check_records_real_lm_capture_and_absolute_executable_hash(self):
        with self.fixture() as folder:
            lot_root = Path(folder)
            scripts = self.copy_scripts(lot_root)
            executable = Path(os.environ.get(
                "COMSPEC", str(Path(os.environ["SYSTEMROOT"]) / "System32" / "cmd.exe")
            )).resolve()
            command = (
                ". $env:ENV_SCRIPT; "
                "$env:LM_RESIZER_STATE_DIR=$env:HARNESS_LM_STATE; "
                ". $env:CHECK_SCRIPT; "
                "$code=Invoke-LotCheck 'harness-real' $env:HARNESS_EXE "
                "@('/d','/c','echo synthetic-lm-output& exit /b 37'); "
                "exit $code"
            )
            capture = self.run_powershell(
                ["-Command", command],
                overrides={
                    "ENV_SCRIPT": str(scripts / "env-lot.ps1"),
                    "CHECK_SCRIPT": str(scripts / "run-check.ps1"),
                    "HARNESS_EXE": str(executable),
                    "HARNESS_LM_STATE": str(LM_STATE),
                },
            )
            # Invoke-LotCheck performs one additional, nested LM Resizer capture.
            type(self).lm_resizer_calls += 1

            self.assertEqual(capture["exit_code"], 37, capture["output"])
            self.assertIn("synthetic-lm-output", capture["output"])
            result_files = list(lot_root.rglob("harness-real.resultat.json"))
            self.assertEqual(len(result_files), 1,
                             f"{result_files}\n{capture['output']}")
            base = result_files[0].with_name("harness-real")
            record = json.loads(
                result_files[0].read_text(encoding="utf-8-sig")
            )
            self.assertEqual(record["exit_code"], 37)
            executable_hash = record["executable_sha256"]
            self.assertEqual(len(executable_hash), 64)
            int(executable_hash, 16)
            raw = base.with_suffix(".complet.txt").read_bytes()
            self.assertEqual(record["original"], base.with_suffix(".complet.txt").name)
            self.assertEqual(hashlib.sha256(raw).hexdigest().upper(), record["sha256"])
            self.assertEqual(raw, b"synthetic-lm-output\r\n")

    def test_workspace_runner_restores_parent_index_after_nonzero_capture(self):
        self.assert_workspace_index_restored("return 37", expected_exit=37)

    def test_workspace_runner_restores_parent_index_after_capture_exception(self):
        self.assert_workspace_index_restored("throw 'capture synthetique'", expected_exit=1)

    def assert_workspace_index_restored(self, capture_body: str, *, expected_exit: int):
        with self.fixture() as folder:
            lot_root = Path(folder)
            scripts = self.copy_scripts(lot_root)
            (scripts / "run-check.ps1").write_text(
                "function Invoke-LotCheck {\n"
                "    param([string]$Name, [string]$Executable, [string[]]$Arguments)\n"
                f"    {capture_body}\n"
                "}\n",
                encoding="utf-8",
            )
            driver = lot_root / "workspace-driver.ps1"
            driver.write_text(
                "param([Parameter(Mandatory=$true)][string]$Script)\n"
                "function global:Get-Process {\n"
                "    param([int]$Id)\n"
                "    [pscustomobject]@{SessionId=0}\n"
                "}\n"
                "& $Script -ExpectedSession 0\n"
                "exit $LASTEXITCODE\n",
                encoding="utf-8",
            )
            index = lot_root / ".codeexplorer"
            index.mkdir()
            marker = index / "fixture.marker"
            marker.write_text("parent index", encoding="utf-8")

            capture = self.run_powershell(
                ["-File", str(driver), "-Script",
                 str(scripts / "run-workspace-isole.ps1")],
            )

            self.assertEqual(capture["exit_code"], expected_exit, capture["output"])
            self.assertEqual(marker.read_text(encoding="utf-8"), "parent index")
            self.assertFalse((lot_root / "_qa" / "index-du-lot").exists())

    def test_session1_synthetic_orchestration_and_error_precedence(self):
        cases = (
            ("success", 0, 0, 0, 0),
            ("doctor", 13, 17, 19, 13),
            ("targeted", 0, 17, 19, 17),
            ("workspace", 0, 0, 19, 19),
        )
        with self.fixture() as folder:
            lot_root = Path(folder)
            scripts = self.copy_scripts(lot_root)
            (scripts / "run-check.ps1").write_text(
                "function Invoke-LotCheck {\n"
                "    param([string]$Name, [string]$Executable, [string[]]$Arguments)\n"
                "    Add-Content -LiteralPath $env:HARNESS_LOG -Value ('check|' + $Name)\n"
                "    if ($Name -eq 'session1-doctor-secrets') { return [int]$env:DOCTOR_CODE }\n"
                "    if ($Name -eq 'session1-secret-store') { return [int]$env:TARGETED_CODE }\n"
                "    throw ('appel inattendu: ' + $Name)\n"
                "}\n",
                encoding="utf-8",
            )
            driver = lot_root / "session1-driver.ps1"
            driver.write_text(
                "param([Parameter(Mandatory=$true)][string]$Script)\n"
                "function global:Get-Process {\n"
                "    param([int]$Id)\n"
                "    [pscustomobject]@{SessionId=1}\n"
                "}\n"
                "function global:powershell.exe {\n"
                "    param(\n"
                "        [switch]$NoProfile,\n"
                "        [switch]$NonInteractive,\n"
                "        [Parameter(Mandatory=$true)][string]$File,\n"
                "        [Parameter(Mandatory=$true)][int]$ExpectedSession\n"
                "    )\n"
                "    Add-Content -LiteralPath $env:HARNESS_LOG -Value "
                "('workspace|' + [IO.Path]::GetFileName($File) + "
                "'|-ExpectedSession|' + $ExpectedSession)\n"
                "    $script:LASTEXITCODE=[int]$env:WORKSPACE_CODE\n"
                "}\n"
                "& $Script\n"
                "exit $LASTEXITCODE\n",
                encoding="utf-8",
            )

            for label, doctor, targeted, workspace, expected in cases:
                with self.subTest(label=label):
                    log = lot_root / f"{label}.log"
                    capture = self.run_powershell(
                        ["-File", str(driver), "-Script",
                         str(scripts / "run-session1.ps1")],
                        overrides={
                            "HARNESS_LOG": str(log),
                            "DOCTOR_CODE": str(doctor),
                            "TARGETED_CODE": str(targeted),
                            "WORKSPACE_CODE": str(workspace),
                        },
                    )
                    calls = (log.read_text(encoding="utf-8").splitlines()
                             if log.exists() else [])
                    self.assertEqual(capture["exit_code"], expected,
                                     f"{capture['output']}\nrecorded calls: {calls}")
                    self.assertEqual(calls[:2], [
                        "check|session1-doctor-secrets",
                        "check|session1-secret-store",
                    ])
                    self.assertEqual(len(calls), 3, calls)
                    self.assertTrue(calls[2].startswith("workspace|"), calls[2])
                    self.assertIn("-ExpectedSession|1", calls[2])


if __name__ == "__main__":
    unittest.main()
