"""Release packages must contain the exact legal files provided by the product."""
import importlib.util
import json
import shutil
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
            root=Path(folder)
            binary=root/'binary'; binary.write_bytes(b'fixture')
            for script, suffix in [('package-windows-export.py','zip'),('package-release.py','tar.gz')]:
                with self.subTest(script=script):
                    module=module_for(script); output=root/('release.'+suffix)
                    module.package(binary,output)
                    if suffix=='zip':
                        with zipfile.ZipFile(output) as archive:
                            self.assertEqual(archive.read('LICENSE'),(ROOT/'LICENSE').read_bytes())
                            self.assertEqual(archive.read('THIRD-PARTY-NOTICES'),(ROOT/'THIRD-PARTY-NOTICES').read_bytes())
                    else:
                        with tarfile.open(output) as archive:
                            self.assertEqual(archive.extractfile('LICENSE').read(),(ROOT/'LICENSE').read_bytes())
                            self.assertEqual(archive.extractfile('THIRD-PARTY-NOTICES').read(),(ROOT/'THIRD-PARTY-NOTICES').read_bytes())

    def test_tar_owner_and_permissions_are_portable(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); binary=root/'binary'; binary.write_bytes(b'fixture'); binary.chmod(0o644)
            module=module_for('package-release.py'); output=root/'release.tar.gz'
            module.package(binary,output)
            with tarfile.open(output) as archive:
                members={item.name:item for item in archive.getmembers()}
                for name,item in members.items():
                    with self.subTest(name=name):
                        self.assertEqual((item.uid,item.gid,item.uname,item.gname),(0,0,'',''))
                        self.assertEqual(item.mode,0o755 if name=='code-explorer' else 0o644)

    def test_refuse_missing_notice_before_creating_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            inventory_path = Path('licenses/inventory.json')
            inputs = json.loads((ROOT / inventory_path).read_text())['inputs']
            for name in [*inputs, inventory_path, 'scripts/release-paths.py']:
                destination = root / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / name, destination)
            (root / 'THIRD-PARTY-NOTICES').unlink(missing_ok=True)
            binary = root / 'binary'
            binary.write_bytes(b'fixture')
            for script in ('package-windows-export.py', 'package-release.py'):
                with self.subTest(script=script):
                    module = module_for(script)
                    module.ROOT = root
                    output = root / (script + '.out')
                    with self.assertRaises(FileNotFoundError) as caught:
                        module.package(binary, output)
                    self.assertEqual(Path(caught.exception.filename), root / 'THIRD-PARTY-NOTICES')
                    self.assertFalse(output.exists())
