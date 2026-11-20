"""Portable isolated-HOME regression checks for the public benchmark scripts."""
import os
from pathlib import Path
if os.name != 'nt':
    import pwd
import runpy
import tempfile
import unittest
from unittest.mock import patch


class ReachedFixture(Exception):
    pass


@unittest.skipIf(os.name == 'nt', 'Unix benchmark guards require pwd and /dev/shm')
class IsolatedHomeTests(unittest.TestCase):
    def run_guard(self, script, home, expected, sandbox=None):
        module = runpy.run_path(str(Path(__file__).parent / script))
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            binary = root / 'binary'
            binary.write_bytes(b'fixture')
            argv = [script, '--binary', str(binary), '--output', str(root / 'output')]
            if script == 'prelaunch-bench.py':
                argv += ['--sources', str(root)]
                if sandbox:
                    argv += ['--sandbox-root', str(sandbox)]
            with patch.dict(os.environ, {'HOME': str(home)}, clear=False), \
                 patch.dict(os.environ, {'CODE_EXPLORER_BENCH_ROOT': str(sandbox or root)}), \
                 patch('sys.argv', argv), \
                 patch('tempfile.TemporaryDirectory', side_effect=ReachedFixture):
                with self.assertRaises(expected):
                    module['main']()

    def test_login_home_refused(self):
        for script in ['check-chat-mcp.py', 'check-mcp-catalogue.py', 'prelaunch-bench.py']:
            with self.subTest(script=script):
                self.run_guard(script, pwd.getpwuid(os.getuid()).pw_dir, SystemExit)

    def test_isolated_home_accepted(self):
        with tempfile.TemporaryDirectory() as root:
            for script in ['check-chat-mcp.py', 'check-mcp-catalogue.py', 'prelaunch-bench.py']:
                with self.subTest(script=script):
                    self.run_guard(script, Path(root) / 'home', ReachedFixture, Path(root))

    def test_bench_outside_sandbox_refused(self):
        self.run_guard('prelaunch-bench.py', '/outside-sandbox/home', SystemExit)

    def test_bench_symlink_cannot_escape(self):
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as outside:
            home = Path(root) / 'home'
            home.symlink_to(outside, target_is_directory=True)
            self.run_guard('prelaunch-bench.py', home, SystemExit, Path(root))


if __name__ == '__main__':
    unittest.main()
