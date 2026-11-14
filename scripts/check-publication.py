#!/usr/bin/env python3
"""Reject private host details in tracked content, including gzip assets.

Private names are loaded from an optional external JSON file through
CODE_EXPLORER_PRIVATE_MARKERS_FILE. Public CI checks network details by default.
The three shared-address examples below are project fixtures.
"""
import argparse
import gzip
import io
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
import zlib
from unittest.mock import patch


def private_markers():
    filename = os.environ.get('CODE_EXPLORER_PRIVATE_MARKERS_FILE')
    if not filename:
        return ()
    markers = json.loads(Path(filename).read_text(encoding='utf-8'))
    if not isinstance(markers, list) or any(not isinstance(x, str) or not x.strip() for x in markers):
        raise ValueError('Private markers must be a JSON list of nonempty strings')
    return tuple(marker.casefold() for marker in markers)


SHARED = ipaddress.ip_network('100.' + '64.0.0/10')
EXAMPLES = {'100.64.0.1', '100.64.0.10', '100.64.0.11'}
INTERNAL = tuple(ipaddress.ip_network(prefix + rest) for prefix, rest in [
    ('10.', '0.0.0/8'), ('172.', '16.0.0/12'), ('192.', '168.0.0/16')])
IPV4 = re.compile(r'(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])')

# No private names are embedded here. Match profile paths in ASCII and UTF-16LE.
USER_PATHS = (
    re.compile(rb'(?<![\w/])/home/[^/\x00\s"\'\[\]]+'),
    re.compile(rb'(?i)(?<![\w/])/users/[A-Za-z0-9_.-][^/\x00\s"\']*'),
    re.compile(rb'(?i)[a-z]:/{1,2}users/{1,2}[^/\x00\s"\']+'),
    re.compile(rb'(?i)[a-z]:\\\\users\\\\[^\\\x00\s"\']+'),
    re.compile(rb'(?i)[a-z]:\\users\\[^\\\x00\s"\']+'),
    re.compile('/home/'.encode('utf-16le') + rb'(?:(?![/\x00]\x00).{2})+', re.DOTALL),
    re.compile('/Users/'.encode('utf-16le') + rb'(?:(?![/\x00]\x00).{2})+', re.DOTALL | re.IGNORECASE),
    re.compile(rb'(?i)[a-z]\x00:\x00\\\x00u\x00s\x00e\x00r\x00s\x00\\\x00(?:(?![\\/\x00]\x00).{2})+', re.DOTALL),
)


def user_path_violations(data):
    for pattern in USER_PATHS:
        for match in pattern.finditer(data):
            yield match.start()



def violations(data, markers=()):
    if data.startswith(b'\x1f\x8b'):
        data = gzip.decompress(data)
    # Decode binary files too: embedded ASCII private paths must not bypass CI.
    for number, line in enumerate(data.decode('utf-8', 'replace').splitlines(), 1):
        for marker in markers:
            if marker in line.casefold():
                yield number, marker
        for match in IPV4.finditer(line):
            try:
                address = ipaddress.ip_address(".".join(str(int(part)) for part in match.group().split(".")))
            except ValueError:
                continue
            if ((address in SHARED and str(address) not in EXAMPLES)
                    or any(address in network for network in INTERNAL)):
                yield number, str(address)


def archive_members(label, data, depth=0):
    """Yield payloads without extracting files from ZIP, tar or gzip archives."""
    if depth > 8:
        raise ValueError(f'{label}: archive nesting too deep')
    lower = label.lower()
    zip_header = data.startswith((b'PK\x03\x04', b'PK\x05\x06', b'PK\x07\x08'))
    if lower.endswith('.zip') and not zip_header:
        raise ValueError(f'{label}: invalid ZIP header')
    if lower.endswith(('.gz', '.tgz')) and not data.startswith(b'\x1f\x8b'):
        raise ValueError(f'{label}: invalid gzip header')
    if zip_header:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            for member in archive.infolist():
                if not member.is_dir():
                    yield from archive_members(f'{label}!{member.filename}', archive.read(member), depth + 1)
    elif data.startswith(b'\x1f\x8b'):
        uncompressed_label = label[:-3] if lower.endswith('.gz') else (label[:-4] + '.tar' if lower.endswith('.tgz') else label)
        for child_label, payload in archive_members(uncompressed_label, gzip.decompress(data), depth + 1):
            yield label + child_label[len(uncompressed_label):], payload
    elif lower.endswith('.tar') or (len(data) >= 512 and data[257:262] == b'ustar'):
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:') as archive:
            for member in archive:
                if member.isfile():
                    stream = archive.extractfile(member)
                    if stream is None:
                        raise ValueError(f'{label}!{member.name}: cannot read member')
                    yield from archive_members(f'{label}!{member.name}', stream.read(), depth + 1)
    else:
        yield label, data


class GuardTests(unittest.TestCase):
    def test_external_policy_is_loaded_and_casefolded(self):
        with tempfile.TemporaryDirectory() as folder:
            policy = Path(folder) / 'markers.json'
            policy.write_text('["Example Internal Project"]')
            with patch.dict(os.environ, {'CODE_EXPLORER_PRIVATE_MARKERS_FILE': str(policy)}):
                self.assertTrue(list(violations(b'EXAMPLE INTERNAL PROJECT', private_markers())))
                policy.write_text('{"invalid": "shape"}')
                with self.assertRaises(ValueError):
                    private_markers()

    def test_private_markers_case_insensitive(self):
        for marker in ('internal-example-host', '/private/example-operator'):
            with self.subTest(marker=marker):
                self.assertTrue(list(violations(marker.upper().encode(), (marker,))))

    def test_shared_range_boundaries(self):
        for address in ['100.' + '64.0.0', '100.' + '64.0.2', '100.' + '127.255.255']:
            self.assertTrue(list(violations(address.encode())))
        for address in [*EXAMPLES, '100.63.255.255', '100.128.0.0', '192.0.2.1']:
            self.assertFalse(list(violations(address.encode())))

    def test_rfc1918_addresses_are_not_public_examples(self):
        for address in ['10.' + '0.0.1', '172.' + '16.0.1', '192.' + '168.1.10']:
            with self.subTest(address=address):
                self.assertTrue(list(violations(address.encode())))
        self.assertFalse(list(violations(b'192.0.2.10')))

    def test_padded_shared_address_is_not_an_escape(self):
        self.assertTrue(list(violations(f"100.{64:03d}.0.2".encode())))

    def test_binary_and_gzip(self):
        private = b'internal-example-host'
        self.assertTrue(list(violations(b'\x00' + private, (private.decode(),))))
        self.assertTrue(list(violations(gzip.compress(private), (private.decode(),))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--artifact', action='append', type=Path, default=[],
                        help='Also scan a release archive or binary; repeat for each artifact')
    parser.add_argument('--reject-user-paths', action='store_true',
                        help='Reject user profile paths in release artifacts')
    parser.add_argument('--require-notices', action='store_true',
                        help='Require LICENSE and THIRD-PARTY-NOTICES at each archive root')
    args = parser.parse_args()
    if args.require_notices and not args.artifact:
        parser.error('--require-notices requires --artifact')
    if args.self_test:
        result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(GuardTests))
        if not result.wasSuccessful():
            return 1
    root = Path(subprocess.check_output(['git', 'rev-parse', '--show-toplevel'], text=True).strip())
    paths = subprocess.check_output(['git', 'ls-files', '-z'], cwd=root).split(b'\0')
    markers = private_markers()
    failures = 0
    count = 0
    for raw in paths:
        if not raw:
            continue
        path = Path(raw.decode('utf-8'))
        count += 1
        try:
            for label, data in archive_members(str(path), (root / path).read_bytes()):
                for offset in user_path_violations(data):
                    print(f'{label}: byte {offset}: user profile path')
                    failures += 1
                for number, marker in violations(data, markers):
                    print(f'{label}:{number}: forbidden private detail')
                    failures += 1
        except (OSError, EOFError, ValueError, RuntimeError, zipfile.BadZipFile, tarfile.TarError, zlib.error) as error:
            print(f'{path}: scan failed: {error}')
            failures += 1
    for artifact in args.artifact:
        try:
            root_members = {}
            for label, payload in archive_members(str(artifact), artifact.read_bytes()):
                parts = label.split('!')
                if len(parts) == 2:
                    name = parts[1]
                    while name.startswith('./'):
                        name = name[2:]
                    if name in {'LICENSE', 'THIRD-PARTY-NOTICES'}:
                        root_members.setdefault(name, []).append(len(payload))
                if args.reject_user_paths:
                    for offset in user_path_violations(payload):
                        print(f'{label}: byte {offset}: user profile path')
                        failures += 1
                for number, _ in violations(payload, markers):
                    print(f'{label}:{number}: forbidden private detail')
                    failures += 1
            if args.require_notices:
                for name in sorted({'LICENSE', 'THIRD-PARTY-NOTICES'}):
                    if name not in root_members:
                        print(f'{artifact}: required file missing: {name}')
                        failures += 1
                    elif len(root_members[name]) != 1 or root_members[name][0] == 0:
                        print(f'{artifact}: required file empty or duplicated: {name}')
                        failures += 1
        except (OSError, EOFError, ValueError, RuntimeError, zipfile.BadZipFile, tarfile.TarError, zlib.error) as error:
            print(f'{artifact}: scan failed: {error}')
            failures += 1
    print(f'Publication guard: {count} tracked files, {len(args.artifact)} artifact(s), {failures} violation(s)')
    return int(failures != 0)


if __name__ == '__main__':
    raise SystemExit(main())
