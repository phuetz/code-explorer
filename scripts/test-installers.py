#!/usr/bin/env python3
"""Exercise the release installers against an isolated loopback HTTP server."""
from contextlib import contextmanager
import functools
import hashlib
import http.server
import io
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import threading
import unittest
import zipfile

SCRIPTS = Path(__file__).resolve().parent
POSIX_ASSETS = {
    ("Linux", "x86_64"): "code-explorer-linux-x86_64.tar.gz",
    ("Darwin", "arm64"): "code-explorer-macos-aarch64.tar.gz",
}
POWERSHELL = shutil.which("pwsh") or shutil.which("powershell")


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


@contextmanager
def serve(directory):
    handler = functools.partial(QuietHandler, directory=directory)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            thread.join()


class Installers(unittest.TestCase):
    def exercise(self, windows):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            target = root / "install with spaces"
            name = "code-explorer.exe" if windows else "code-explorer"
            payload = b"release binary fixture" if windows else b"#!/bin/sh\necho installed\n"
            if windows:
                asset = root / "code-explorer-windows-x86_64.zip"
                with zipfile.ZipFile(asset, "w") as archive:
                    archive.writestr(name, payload)
            else:
                asset = root / POSIX_ASSETS[platform.system(), platform.machine()]
                with tarfile.open(asset, "w:gz") as archive:
                    entry = tarfile.TarInfo(name)
                    entry.size = len(payload)
                    archive.addfile(entry, io.BytesIO(payload))
            digest = hashlib.sha256(asset.read_bytes()).hexdigest()
            manifest = root / (asset.name + ".sha256")
            manifest.write_bytes(f"{digest}  {asset.name}\r\n".encode())
            with serve(temp) as base:
                if windows:
                    cmd = [POWERSHELL, "-NoProfile", "-File", str(SCRIPTS / "install.ps1"),
                           "-BaseUrl", base, "-InstallDir", str(target)]
                else:
                    cmd = ["sh", str(SCRIPTS / "install.sh"), "--base-url", base,
                           "--install-dir", str(target)]
                env = dict(os.environ, HOME=temp, USERPROFILE=temp)
                def install():
                    return subprocess.run(cmd, env=env, capture_output=True, timeout=30)

                result = install()
                self.assertEqual(result.returncode, 0, result.stderr)
                binary = target / name
                self.assertEqual(binary.read_bytes(), payload)
                if not windows:
                    self.assertEqual(subprocess.check_output([binary]).strip(), b"installed")
                self.assertEqual(install().returncode, 0)
                self.assertEqual(binary.read_bytes(), payload)
                with asset.open("ab") as output:
                    output.write(b"damaged")
                result = install()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"SHA-256", result.stderr)
                self.assertEqual(binary.read_bytes(), payload)
                binary.unlink()
                target.rmdir()
                self.assertNotEqual(install().returncode, 0)
                self.assertFalse(target.exists())
                manifest.unlink()
                self.assertNotEqual(install().returncode, 0)
                self.assertFalse(target.exists())

    @unittest.skipUnless((platform.system(), platform.machine()) in POSIX_ASSETS, "no Unix asset for host")
    def test_posix(self):
        self.exercise(False)

    @unittest.skipUnless(POWERSHELL, "PowerShell unavailable")
    def test_powershell(self):
        self.exercise(True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
