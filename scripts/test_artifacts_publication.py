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
            script = Path(folder) / 'scripts/check-publication.py'
            script.parent.mkdir()
            script.write_bytes(Path(__file__).with_name(script.name).read_bytes())
            archive_path = Path(folder) / 'release.zip'
            def check():
                env = os.environ.copy()
                env.pop('CODE_EXPLORER_PRIVATE_MARKERS_FILE', None)
                return subprocess.run([sys.executable, str(script), '--network-only',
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
            script = Path(folder) / 'scripts/check-publication.py'
            script.parent.mkdir()
            script.write_bytes(Path(__file__).with_name(script.name).read_bytes())
            archive_path = Path(folder) / 'release.zip'
            with zipfile.ZipFile(archive_path, 'w', zipfile.ZIP_DEFLATED) as archive:
                archive.writestr('program', ('/' + 'home/builduser/project').encode())
            env = os.environ.copy()
            env.pop('CODE_EXPLORER_PRIVATE_MARKERS_FILE', None)
            result = subprocess.run([sys.executable, str(script), '--network-only',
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
            with patch.object(guard, 'source_paths', return_value=[Path('tracked.txt')]), \
                 patch.object(sys, 'argv', ['check-publication.py','--network-only']), \
                 patch.dict(os.environ, {}, clear=True):
                self.assertEqual(guard.main(root), 1)

    def test_compressed_tracked_source_is_scanned(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'tracked.gz').write_bytes(gzip.compress(b'/' + b'home/sample/project'))
            with patch.object(guard, 'source_paths', return_value=[Path('tracked.gz')]), \
                 patch.object(sys, 'argv', ['check-publication.py','--network-only']), \
                 patch.dict(os.environ, {}, clear=True):
                self.assertEqual(guard.main(root), 1)

    def test_tar_dot_prefix_and_empty_notice(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            archive = root / 'release.tar'
            def check():
                with patch.object(guard, 'source_paths', return_value=[]), \
                     patch.object(sys, 'argv', ['check-publication.py','--network-only', '--artifact', str(archive), '--require-notices']), \
                     patch.dict(os.environ, {}, clear=True):
                    return guard.main(root)
            def make(notice):
                with tarfile.open(archive, 'w') as tar:
                    for name, data in [('./LICENSE', b'license'), ('./THIRD-PARTY-NOTICES', notice)]:
                        info=tarfile.TarInfo(name); info.size=len(data); tar.addfile(info, io.BytesIO(data))
            make(b'notice')
            self.assertEqual(check(), 0)
            make(b'')
            self.assertEqual(check(), 1)

class EncodedMarkerTests(unittest.TestCase):
    def test_private_markers_in_utf16_binary_are_detected(self):
        for codec in ('utf-16le', 'utf-16be'):
            with self.subTest(codec=codec):
                data=b'X'+('SeNsItIvE-FiXtUrE'.encode(codec))+b'\0'
                self.assertTrue(list(guard.violations(data, ('sensitive-fixture',))))
                self.assertTrue(list(guard.violations(b'X' + 'ÉLÈVE'.encode(codec), ('élève',))))


class ArchiveMetadataTests(unittest.TestCase):
    def test_gzip_original_name_and_non_neutral_tar_owner(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            gzip_path=root/'asset.gz'
            with gzip_path.open('wb') as stream:
                with gzip.GzipFile(filename='sensitive-fixture-name', mode='wb', fileobj=stream) as out: out.write(b'clean')
            with patch.object(guard, 'source_paths', return_value=[]), \
                 patch.object(guard,'private_markers',return_value=('sensitive-fixture-name',)), \
                 patch.object(sys,'argv',['check-publication.py','--network-only','--artifact',str(gzip_path)]):
                self.assertEqual(guard.main(root),1)
            tar_path=root/'release.tar'
            with tarfile.open(tar_path,'w') as t:
                for name in ('LICENSE','THIRD-PARTY-NOTICES'):
                    info=tarfile.TarInfo(name);info.uid=123;info.size=1;t.addfile(info,io.BytesIO(b'x'))
            with patch.object(guard, 'source_paths', return_value=[]), \
                 patch.object(guard,'private_markers',return_value=()), \
                 patch.object(sys,'argv',['check-publication.py','--network-only','--artifact',str(tar_path),'--require-notices']):
                self.assertEqual(guard.main(root),1)

    def test_private_marker_in_archive_names_and_tar_owner_is_rejected(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            for kind in ('zip_name','tar_owner'):
                with self.subTest(kind=kind):
                    path=root/(kind+'.zip' if kind=='zip_name' else kind+'.tar')
                    if kind=='zip_name':
                        with zipfile.ZipFile(path,'w') as z:z.writestr('sensitive-fixture-name/file',b'clean')
                    else:
                        with tarfile.open(path,'w') as t:
                            item=tarfile.TarInfo('file');item.uname='sensitive-fixture-name';item.size=5;t.addfile(item,io.BytesIO(b'clean'))
                    with patch.object(guard, 'source_paths', return_value=[]), \
                         patch.object(guard,'private_markers',return_value=('sensitive-fixture-name',)), \
                         patch.object(sys,'argv',['check-publication.py','--network-only','--artifact',str(path)]):
                        self.assertEqual(guard.main(root),1)

class EmailGuardTests(unittest.TestCase):
    def test_only_the_pinned_notice_payload_qualifies_attributions(self):
        import hashlib
        data = b'contact' + b'@' + b'privacy.test\n'
        digest = hashlib.sha256(data).hexdigest()
        scan = guard.payload_email_violations
        self.assertFalse(list(scan('release.zip!THIRD-PARTY-NOTICES', data, digest)))
        self.assertTrue(list(scan('release.zip!THIRD-PARTY-NOTICES', data + b'x', digest)))
        self.assertTrue(list(scan('release.zip!other', data, digest)))

    def test_email_candidates_in_ascii_and_utf16(self):
        address='contact'+'@'+'privacy.test'
        for encoding in ('utf-8','utf-16le','utf-16be'):
            with self.subTest(encoding=encoding):
                self.assertTrue(list(guard.email_violations(b'X'+address.encode(encoding)+b'\0')))
        for data in (b'contact'+b'@'+b'example.com', b'128x128'+b'@'+b'2x.png', b'n'+b'@'+b'Html.Partial'):
            self.assertFalse(list(guard.email_violations(data)))

    def test_compiled_cryptogams_banner_is_qualified_only_in_its_exact_form(self):
        # ring embeds the upstream CRYPTOGAMS attribution in every compiled
        # binary; only that exact banner is qualified, never the bare address.
        address = b'appro' + b'@' + b'openssl.org'
        banner = b'\x7fELF\0ChaCha20 for x86_64, CRYPTOGAMS by <' + address + b'>\0'
        scan = guard.payload_email_violations
        self.assertFalse(list(scan('package!code-explorer', banner, None, artifact=True)))
        self.assertTrue(list(scan('tracked', banner, None)))
        self.assertTrue(list(scan('package!text', banner[4:], None, artifact=True)))
        self.assertTrue(list(guard.email_violations(banner)))
        for data in (b'X' + address + b'\0', b'CRYPTOGAMS by ' + address,
                     b'CRYPTOGAMS by <' + address + b'.evil>', b'NOTCRYPTOGAMS by <' + address + b'>',
                     b'FOO_CRYPTOGAMS by <' + address + b'>\0',
                     b'FOO-CRYPTOGAMS by <' + address + b'>\0',
                     b'GHASH, CRYPTOGAMS by <' + address.upper() + b'>\0',
                     b'GHASH, CRYPTOGAMS by <' + address + b'>',
                     b'CRYPTOGAMS by <contact' + b'@' + b'privacy.test>'):
            with self.subTest(data=data):
                self.assertTrue(list(scan('package!code-explorer', b'\x7fELF\0' + data, None, artifact=True)))

    def test_compiled_armv8_ghash_banner_is_qualified_only_in_its_exact_form(self):
        # ring words this single ARMv8 banner differently from all the others.
        address = b'appro' + b'@' + b'openssl.org'
        words = b'GHASH for ARMv8, derived from ARMv4 version by <'
        banner = b'\xcf\xfa\xed\xfe' + b'\0' * 8 + words + address + b'>\0'
        scan = guard.payload_email_violations
        self.assertFalse(list(scan('package!code-explorer', banner, None, artifact=True)))
        self.assertTrue(list(scan('tracked', banner, None)))
        self.assertTrue(list(scan('package!text', banner[4:], None, artifact=True)))
        for data in (words + address + b'>', b'X' + words + address + b'>\0',
                     words.replace(b'ARMv4', b'ARMv7') + address + b'>\0',
                     b'derived from ARMv4 version by <' + address + b'>\0',
                     words + b'contact' + b'@' + b'privacy.test>\0',
                     words + address + b'.evil>\0'):
            with self.subTest(data=data):
                self.assertTrue(list(scan('package!code-explorer', b'\xcf\xfa\xed\xfe\0' + data, None, artifact=True)))

    def test_email_candidates_in_archive_are_refused_without_printing_value(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder);archive=root/'release.zip';address=b'contact'+b'@'+b'privacy.test'
            with zipfile.ZipFile(archive,'w',zipfile.ZIP_DEFLATED) as z:z.writestr('payload',address)
            with patch.object(guard, 'source_paths', return_value=[]), \
                 patch.object(guard,'private_markers',return_value=()), \
                 patch.object(sys,'argv',['check-publication.py','--network-only','--artifact',str(archive),'--reject-emails']), \
                 patch('sys.stdout',new_callable=io.StringIO) as output:
                self.assertEqual(guard.main(root),1)
                self.assertNotIn(address.decode(),output.getvalue())
