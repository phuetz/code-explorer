"""Check release build command and preservation of caller Rust flags."""
import importlib.util
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('release_build', Path(__file__).with_name('build-release-cli.py'))
release_build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release_build)


class ReleaseBuildTests(unittest.TestCase):
    def test_build_remaps_source_cache_and_toolchain_and_preserves_flags(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        work = Path(directory.name)
        environment = {
            'HOME': str(work/'profile'), 'USERPROFILE': str(work/'profile'), 'CARGO_HOME': str(work/'cache with spaces'),
            'CARGO_TARGET_DIR': str(work/'objects'), 'RUSTFLAGS': '-C opt-level=3',
        }
        with patch.dict('os.environ', environment, clear=True), \
             patch('sys.argv', ['build-release-cli.py', '--target', 'test-target', '--offline']), \
             patch.object(release_build.subprocess, 'check_output', return_value=str(work/'toolchain')), \
             patch.object(release_build.subprocess, 'call', return_value=0) as call:
            self.assertEqual(release_build.main(), 0)
        args, kwargs = call.call_args
        self.assertEqual(args[0][-3:], ['--target', 'test-target', '--offline'])
        flags = kwargs['env']['CARGO_ENCODED_RUSTFLAGS'].split('\x1f')
        self.assertEqual(flags[:2], ['-C', 'opt-level=3'])
        self.assertIn(f"--remap-path-prefix={work / 'cache with spaces'}=/build/cargo", flags)
        self.assertIn(f"--remap-path-prefix={work / 'toolchain'}=/build/toolchain", flags)
        self.assertIn(f"--remap-path-prefix={work / 'objects'}=/build/target", flags)
        self.assertTrue(any(flag.endswith('=/build/source') for flag in flags))
        if release_build.os.name != 'nt':
            self.assertIn(f"-ffile-prefix-map={work / 'toolchain'}=/build/toolchain", kwargs['env']['CFLAGS'])
            native_flags = shlex.split(kwargs['env']['CXXFLAGS'])
            self.assertIn(f"-ffile-prefix-map={work / 'cache with spaces'}=/build/cargo", native_flags)
            self.assertEqual(kwargs['env']['CC_SHELL_ESCAPED_FLAGS'], '1')


if __name__ == '__main__':
    unittest.main()

class CanonicalPathTests(unittest.TestCase):
    def test_symlink_target_and_registry_are_remapped(self):
        import os
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); real=root/'actual'; real.mkdir(); link=root/'alias'; link.symlink_to(real, target_is_directory=True)
            cargo=root/'cargo'; cargo.mkdir(); (cargo/'registry').symlink_to(real, target_is_directory=True)
            environment={'HOME':str(root), 'USERPROFILE':str(root), 'CARGO_HOME':str(cargo), 'CARGO_TARGET_DIR':str(link)}
            with patch.dict('os.environ',environment,clear=True), patch('sys.argv',['build-release-cli.py']), \
                 patch.object(release_build.subprocess,'check_output',return_value='/toolchain\n'), \
                 patch.object(release_build.subprocess,'call',return_value=0) as call:
                self.assertEqual(release_build.main(),0)
            flags=call.call_args.kwargs['env']['CARGO_ENCODED_RUSTFLAGS'].split('\x1f')
            self.assertTrue(any(str(real) in flag for flag in flags))

    def test_release_scripts_use_remapping_builder(self):
        root=Path(__file__).resolve().parent.parent
        for name in ('build-release.sh','build-release.bat'):
            with self.subTest(name=name):
                self.assertIn('scripts/build-release-cli.py', (root/name).read_text().replace('\\','/'))
