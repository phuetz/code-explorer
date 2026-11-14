"""Regression tests for the release archive privacy guard."""
import gzip
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location('publication_guard', Path(__file__).with_name('check-publication.py'))
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)


class ArtifactTests(unittest.TestCase):
    def test_compressed_members_are_scanned_and_named(self):
        data = b'\x00SYNTHETIC-PRIVATE-MARKER\x00'
        tar_data = io.BytesIO()
        with tarfile.open(fileobj=tar_data, mode='w') as archive:
            info = tarfile.TarInfo('tool')
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        zip_data = io.BytesIO()
        with zipfile.ZipFile(zip_data, 'w', zipfile.ZIP_DEFLATED) as archive:
            archive.writestr('nested.tar.gz', gzip.compress(tar_data.getvalue()))
        members = list(guard.archive_members('release.zip', zip_data.getvalue()))
        self.assertEqual(members[0][0], 'release.zip!nested.tar.gz!tool')
        self.assertTrue(list(guard.violations(members[0][1], ('synthetic-private-marker',))))

    def test_corrupt_archive_fails_closed(self):
        for name, data in [('broken.zip', b'bad'), ('broken.tar.gz', b'bad'), ('broken.tar', b'bad')]:
            with self.subTest(name=name), self.assertRaises((ValueError, tarfile.TarError)):
                list(guard.archive_members(name, data))

    def test_archive_requires_notices_at_root(self):
        with tempfile.TemporaryDirectory() as folder:
            archive_path = Path(folder) / 'release.zip'
            def check():
                env = os.environ.copy()
                env.pop('CODE_EXPLORER_PRIVATE_MARKERS_FILE', None)
                return subprocess.run([sys.executable, str(Path(__file__).with_name('check-publication.py')),
                                       '--artifact', str(archive_path), '--require-notices', '--reject-user-paths'],
                                      env=env, capture_output=True, text=True)
            with zipfile.ZipFile(archive_path, 'w') as archive:
                archive.writestr('nested/LICENSE', 'example')
                archive.writestr('THIRD-PARTY-NOTICES', 'example')
            result = check()
            self.assertEqual(result.returncode, 1)
            self.assertIn('required file missing: LICENSE', result.stdout)
            with zipfile.ZipFile(archive_path, 'a') as archive:
                archive.writestr('LICENSE', 'example')
            self.assertEqual(check().returncode, 0)

    def test_user_path_guard_rejects_compressed_artifact(self):
        with tempfile.TemporaryDirectory() as folder:
            archive_path = Path(folder) / 'release.zip'
            with zipfile.ZipFile(archive_path, 'w', zipfile.ZIP_DEFLATED) as archive:
                archive.writestr('program', ('/' + 'home/builduser/project').encode())
            env = os.environ.copy()
            env.pop('CODE_EXPLORER_PRIVATE_MARKERS_FILE', None)
            result = subprocess.run([sys.executable, str(Path(__file__).with_name('check-publication.py')),
                                     '--artifact', str(archive_path), '--reject-user-paths'],
                                    env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn('program: byte 0: user profile path', result.stdout)

    def test_user_paths_detect_ascii_and_utf16_without_matching_routes(self):
        for path in ['/' + 'home/builduser/project', '/' + 'Users/builduser/project',
                     'C:\\' + r'Users\builduser\project', '/' + 'home/élève/project']:
            for encoding in ['utf-8', 'utf-16le']:
                with self.subTest(path=path, encoding=encoding):
                    self.assertTrue(list(guard.user_path_violations(path.encode(encoding))))
        self.assertFalse(list(guard.user_path_violations(b'/api/users/42 and /home/')))

    def test_uncompressed_binary_is_scanned(self):
        members = list(guard.archive_members('program', b'\0SYNTHETIC-PRIVATE-MARKER\0'))
        self.assertTrue(list(guard.violations(members[0][1], ('synthetic-private-marker',))))


if __name__ == '__main__':
    unittest.main()

class ReviewRegressionTests(unittest.TestCase):
    def test_windows_escaped_and_slash_forms_and_macos_case(self):
        samples = [b'C:' + b'\\\\Users\\\\sample\\file', b'c:/' + b'users/sample/file', b'/' + b'users/sample/project']
        for sample in samples:
            with self.subTest(sample=sample):
                self.assertTrue(list(guard.user_path_violations(sample)))
        self.assertFalse(list(guard.user_path_violations(b'/api/users/42')))

    def test_tracked_source_paths_are_scanned(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'tracked.txt').write_bytes(b'/' + b'home/sample/project')
            def git_output(command, **kwargs):
                return str(root) if '--show-toplevel' in command else b'tracked.txt\0'
            with patch.object(guard.subprocess, 'check_output', side_effect=git_output), \
                 patch.object(sys, 'argv', ['check-publication.py']), \
                 patch.dict(os.environ, {}, clear=True):
                self.assertEqual(guard.main(), 1)

    def test_compressed_tracked_source_is_scanned(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'tracked.gz').write_bytes(gzip.compress(b'/' + b'home/sample/project'))
            def git_output(command, **kwargs):
                return str(root) if '--show-toplevel' in command else b'tracked.gz\0'
            with patch.object(guard.subprocess, 'check_output', side_effect=git_output), \
                 patch.object(sys, 'argv', ['check-publication.py']), \
                 patch.dict(os.environ, {}, clear=True):
                self.assertEqual(guard.main(), 1)

    def test_tar_dot_prefix_and_empty_notice(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            archive = root / 'release.tar'
            def git_output(command, **kwargs):
                return str(root) if '--show-toplevel' in command else b''
            def check():
                with patch.object(guard.subprocess, 'check_output', side_effect=git_output), \
                     patch.object(sys, 'argv', ['check-publication.py', '--artifact', str(archive), '--require-notices']), \
                     patch.dict(os.environ, {}, clear=True):
                    return guard.main()
            def make(notice):
                with tarfile.open(archive, 'w') as tar:
                    for name, data in [('./LICENSE', b'license'), ('./THIRD-PARTY-NOTICES', notice)]:
                        info=tarfile.TarInfo(name); info.size=len(data); tar.addfile(info, io.BytesIO(data))
            make(b'notice')
            self.assertEqual(check(), 0)
            make(b'')
            self.assertEqual(check(), 1)
