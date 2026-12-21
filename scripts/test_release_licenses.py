#!/usr/bin/env python3
"""Contrôles ciblés des notices et des archives CLI, sans compilation."""
import importlib.util
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class ReleaseLicenses(unittest.TestCase):
    def test_inventory_matches_inputs_and_notices(self):
        result = subprocess.run([sys.executable, str(ROOT / 'scripts/release-licenses.py'), '--check'],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_non_gpl_choices_and_conjunctions(self):
        policy = load('release-licenses')
        self.assertEqual(policy.choose('EPL-2.0 OR GPL-3.0-or-later'), 'EPL-2.0')
        self.assertEqual(policy.choose('(MPL-2.0 OR Apache-2.0)'), 'Apache-2.0')
        self.assertEqual(policy.choose('(MIT OR Apache-2.0) AND Unicode-3.0'), 'MIT AND Unicode-3.0')
        for expression in ['GPL-3.0-only', 'MIT AND GPL-2.0-only', 'LGPL-2.1-only',
                           'LicenseRef-Unknown', 'MIT OR', 'MIT garbage']:
            with self.subTest(expression=expression), self.assertRaises(ValueError):
                policy.choose(expression)

    def test_stale_lock_is_rejected(self):
        policy = load('release-licenses')
        original = policy.digest
        with patch.object(policy, 'digest', side_effect=lambda p: 'changed' if p.name == 'Cargo.lock' else original(p)):
            with self.assertRaisesRegex(ValueError, 'Cargo.lock'):
                policy.check()

    def test_windows_crlf_checkout_remains_current(self):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            for name in [*policy.input_paths(), policy.INVENTORY, policy.NOTICES]:
                target = folder / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes((ROOT / name).read_bytes().replace(b'\r\n', b'\n').replace(b'\n', b'\r\n'))
            with patch.object(policy, 'ROOT', folder):
                policy.check()

    def test_incomplete_notices_are_rejected(self):
        policy = load('release-licenses')
        original = policy.digest
        with patch.object(policy, 'digest', side_effect=lambda p: 'changed' if p.name == 'THIRD-PARTY-NOTICES' else original(p)):
            with self.assertRaisesRegex(ValueError, 'THIRD-PARTY-NOTICES'):
                policy.check()

    def test_windows_archive_contains_licenses(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary.exe'
            binary.write_bytes(b'fixture executable, no build')
            output = folder / 'windows.zip'
            load('package-windows-export').package(binary, output)
            with zipfile.ZipFile(output) as archive:
                for name in ['LICENSE', 'THIRD-PARTY-NOTICES', 'licenses/inventory.json', 'docs/RELEASE-LICENSES.md']:
                    self.assertEqual(archive.read(name), (ROOT / name).read_bytes())

    def test_unix_archives_contain_licenses(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'code-explorer'
            binary.write_bytes(b'fixture executable, no build')
            for target in ['linux', 'macos']:
                output = folder / f'{target}.tar.gz'
                result = subprocess.run([sys.executable, str(ROOT / 'scripts/package-release.py'),
                                         '--binary', str(binary), '--output', str(output)],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                with tarfile.open(output) as archive:
                    for name in ['LICENSE', 'THIRD-PARTY-NOTICES', 'licenses/inventory.json', 'docs/RELEASE-LICENSES.md']:
                        self.assertEqual(archive.extractfile(name).read(), (ROOT / name).read_bytes())
                    for member in archive.getmembers():
                        self.assertEqual((member.uid, member.gid, member.uname, member.gname), (0, 0, '', ''))
                        self.assertEqual(member.mode, 0o755 if member.name == 'code-explorer' else 0o644)

    def test_uninventoried_extra_payload_is_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary.exe'
            binary.write_bytes(b'fixture')
            (folder / 'unknown.dll').write_bytes(b'unknown license')
            with self.assertRaisesRegex(ValueError, 'notice|licence|invent'):
                load('package-windows-export').package(binary, folder / 'windows.zip')
            self.assertFalse((folder / 'windows.zip').exists())

    def test_system_directml_copy_is_left_out_of_the_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary.exe'
            binary.write_bytes(b'fixture')
            (folder / 'DirectML.dll').write_bytes(b'system component')
            load('package-windows-export').package(binary, folder / 'windows.zip')
            with zipfile.ZipFile(folder / 'windows.zip') as archive:
                self.assertFalse([name for name in archive.namelist() if name.lower().endswith('.dll')])
                self.assertEqual(archive.read('code-explorer.exe'), b'fixture')
            (folder / 'other.dll').write_bytes(b'unknown license')
            with self.assertRaisesRegex(ValueError, 'notice|licence|invent'):
                load('package-windows-export').package(binary, folder / 'second.zip')

    def test_extra_payload_inventory_is_enforced_and_packaged(self):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary.exe'
            binary.write_bytes(b'fixture')
            data = b'example separate DLL'
            (folder / 'example.dll').write_bytes(data)
            manifest = folder / 'extra.json'
            record = {'sha256': hashlib.sha256(data).hexdigest(), 'license': 'MIT',
                      'notice': 'MIT fixture attribution (test data only)'}
            manifest.write_text(json.dumps({'schema': 1, 'files': {'example.dll': record}}))
            output = folder / 'windows.zip'
            load('package-windows-export').package(binary, output, extra_licenses=manifest)
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(archive.read('example.dll'), data)
                self.assertIn(record['notice'].encode(), archive.read('THIRD-PARTY-NOTICES-EXTRAS'))
                self.assertEqual(json.loads(archive.read('licenses/extra-inventory.json'))['files']['example.dll'], record)
            for field, value in [('sha256', 'different'), ('license', 'GPL-3.0-only'), ('notice', '')]:
                bad = {**record, field: value}
                manifest.write_text(json.dumps({'schema': 1, 'files': {'example.dll': bad}}))
                with self.subTest(field=field), self.assertRaises(ValueError):
                    policy.extra_legal({'example.dll': record['sha256']}, manifest)
            manifest.write_text(json.dumps({'schema': 1, 'files': {}}))
            with self.assertRaises(ValueError):
                policy.extra_legal({'example.dll': record['sha256']}, manifest)

    def test_lgpl_extra_requires_separate_library_and_notice(self):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            manifest = Path(folder) / 'extra.json'
            record = {'sha256': 'fixture-hash', 'license': 'LGPL-2.1-only', 'notice': 'LGPL fixture notice'}
            for path, separate, accepted in [('example.dll', False, False), ('example.lib', True, False),
                                              ('example.dll', True, False), ('example.dll', 'oui', False),
                                              ('example.dll', {'file': 'example.dll', 'source': {'url': 'https://example.com/source.tar.gz', 'sha256': 'a' * 64}, 'replacement': 'Replace the adjacent DLL and restart.'}, True)]:
                manifest.write_text(json.dumps({'schema': 1, 'files': {path: {**record, 'separate_library': separate}}}))
                if accepted:
                    self.assertIn('THIRD-PARTY-NOTICES-EXTRAS', policy.extra_legal({path: 'fixture-hash'}, manifest))
                else:
                    with self.assertRaises(ValueError):
                        policy.extra_legal({path: 'fixture-hash'}, manifest)

    def test_optional_runtime_requires_inventory(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary.exe'
            binary.write_bytes(b'fixture')
            runtime = folder / 'runtime.zip'
            with zipfile.ZipFile(runtime, 'x') as archive:
                archive.writestr('export-runtime/node_modules/playwright/package.json', '{}')
            with self.assertRaisesRegex(ValueError, 'notice|licence|invent'):
                load('package-windows-export').package(binary, folder / 'windows.zip', runtime)
            self.assertFalse((folder / 'windows.zip').exists())
            entry = 'export-runtime/node_modules/playwright/package.json'
            manifest = folder / 'runtime-licenses.json'
            manifest.write_text(json.dumps({'schema': 1, 'files': {entry: {
                'sha256': hashlib.sha256(b'{}').hexdigest(), 'license': 'MIT',
                'notice': 'Synthetic runtime fixture, test only'
            }}}))
            load('package-windows-export').package(binary, folder / 'windows.zip', runtime, manifest)
            with zipfile.ZipFile(folder / 'windows.zip') as archive:
                self.assertEqual(archive.read(entry), b'{}')
                self.assertIn('THIRD-PARTY-NOTICES-EXTRAS', archive.namelist())


if __name__ == '__main__':
    unittest.main()
