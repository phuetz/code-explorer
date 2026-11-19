"""Release packages must contain the exact legal files provided by the product."""
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def module_for(name):
    spec = importlib.util.spec_from_file_location('package_test', ROOT / 'scripts' / name)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class LegalPackageTests(unittest.TestCase):
    def test_windows_and_unix_archive_include_legal_files(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); (root/'export-runtime').mkdir(); (root/'scripts').mkdir(); (root/'docs').mkdir()
            browser=root/'crates/code-explorer-output/src'; browser.mkdir(parents=True)
            for name in ('package.json','package-lock.json','check.cjs'):
                (root/'export-runtime'/name).write_text('fixture')
            (browser/'browser-runtime.cjs').write_text('fixture')
            (root/'scripts/install-export.cmd').write_text('fixture')
            (root/'docs/windows-export.md').write_text('fixture')
            (root/'LICENSE').write_bytes(b'product license')
            (root/'THIRD-PARTY-NOTICES').write_bytes(b'third party notices')
            binary=root/'binary'; binary.write_bytes(b'fixture')
            for script, suffix in [('package-windows-export.py','zip'),('package-release.py','tar.gz')]:
                with self.subTest(script=script):
                    module=module_for(script); module.ROOT=root; output=root/('release.'+suffix)
                    module.package(binary,output)
                    if suffix=='zip':
                        with zipfile.ZipFile(output) as archive:
                            self.assertEqual(archive.read('LICENSE'),b'product license')
                            self.assertEqual(archive.read('THIRD-PARTY-NOTICES'),b'third party notices')
                    else:
                        with tarfile.open(output) as archive:
                            self.assertEqual(archive.extractfile('LICENSE').read(),b'product license')
                            self.assertEqual(archive.extractfile('THIRD-PARTY-NOTICES').read(),b'third party notices')

    def test_tar_owner_and_permissions_are_portable(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); binary=root/'binary'; binary.write_bytes(b'fixture'); binary.chmod(0o644)
            (root/'LICENSE').write_bytes(b'license'); (root/'THIRD-PARTY-NOTICES').write_bytes(b'notices')
            module=module_for('package-release.py'); module.ROOT=root; output=root/'release.tar.gz'
            module.package(binary,output)
            with tarfile.open(output) as archive:
                members={item.name:item for item in archive.getmembers()}
                for name,item in members.items():
                    with self.subTest(name=name):
                        self.assertEqual((item.uid,item.gid,item.uname,item.gname),(0,0,'',''))
                        self.assertEqual(item.mode,0o755 if name=='code-explorer' else 0o644)

    def test_refuse_missing_notice_before_creating_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); binary=root/'binary'; binary.write_bytes(b'fixture'); (root/'LICENSE').write_bytes(b'license')
            for script in ('package-windows-export.py','package-release.py'):
                with self.subTest(script=script):
                    module=module_for(script); module.ROOT=root; output=root/(script+'.out')
                    with self.assertRaises((ValueError,FileNotFoundError)):
                        module.package(binary,output)
                    self.assertFalse(output.exists())
