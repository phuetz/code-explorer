#!/usr/bin/env python3
"""Reject private host details in tracked content, including gzip assets.

Private names are loaded from an external JSON file through
CODE_EXPLORER_PRIVATE_MARKERS_FILE. Public CI explicitly uses --network-only.
The three shared-address examples below are project fixtures.
"""
import argparse
import gzip
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from unittest.mock import patch


def private_markers(network_only=False):
    if network_only:
        return ()
    filename = os.environ.get('CODE_EXPLORER_PRIVATE_MARKERS_FILE')
    if not filename:
        raise ValueError('CODE_EXPLORER_PRIVATE_MARKERS_FILE required; use --network-only for an IP-only scan')
    markers = json.loads(Path(filename).read_text(encoding='utf-8'))
    if not isinstance(markers, list) or not markers or any(not isinstance(x, str) or not x.strip() for x in markers):
        raise ValueError('Private markers must be a JSON list of nonempty strings')
    return tuple(marker.casefold() for marker in markers)


SHARED = ipaddress.ip_network('100.' + '64.0.0/10')
EXAMPLES = {'100.64.0.1', '100.64.0.10', '100.64.0.11'}
INTERNAL = tuple(ipaddress.ip_network(prefix + rest) for prefix, rest in [
    ('10.', '0.0.0/8'), ('172.', '16.0.0/12'), ('192.', '168.0.0/16')])
IPV4 = re.compile(r'(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])')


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


class GuardTests(unittest.TestCase):
    def test_absent_markers_fail_unless_network_only_is_explicit(self):
        with patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(ValueError):
                private_markers()
            self.assertEqual(private_markers(network_only=True), ())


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
        for marker in ('internal-example-host', '/home/example-operator'):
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


def source_paths(root):
    """Use tracked paths only in this tree, never in an ancestor checkout."""
    try:
        top = subprocess.run(['git', 'rev-parse', '--show-toplevel'], cwd=root,
                             capture_output=True, text=True)
        if top.returncode == 0 and Path(top.stdout.strip()).resolve() == root.resolve():
            paths = subprocess.check_output(['git', 'ls-files', '-z'], cwd=root)
            return [Path(os.fsdecode(path)) for path in paths.split(b'\0') if path]
    except FileNotFoundError:
        pass  # Git itself is optional for exported source archives.
    ignored = {'.git', 'target', 'node_modules', '_qa', '.codeexplorer', '__pycache__', '.venv'}
    paths = []
    for base, dirs, files in os.walk(root, followlinks=False):
        for name in dirs[:]:
            path = Path(base) / name
            if path.is_symlink():
                paths.append(path.relative_to(root))  # main rejects links
            if name in ignored or path.is_symlink():
                dirs.remove(name)
        paths.extend((Path(base) / name).relative_to(root) for name in files)
    return sorted(paths)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--network-only', action='store_true', help='Explicitly scan IP addresses only, without private markers')
    args = parser.parse_args()
    if args.self_test:
        result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(GuardTests))
        if not result.wasSuccessful():
            return 1
    root = Path(__file__).resolve().parents[1]
    paths = source_paths(root)
    try:
        markers = private_markers(args.network_only)
    except (ValueError, OSError) as error:
        print(f'Publication guard configuration error: {error}')
        return 2
    failures = 0
    count = 0
    for path in paths:
        count += 1
        try:
            if (root / path).is_symlink() or not (root / path).resolve().is_relative_to(root):
                raise OSError("refusing linked path")
            for number, marker in violations((root / path).read_bytes(), markers):
                print(f'{path}:{number}: forbidden private detail')
                failures += 1
        except (OSError, EOFError) as error:
            print(f'{path}: scan failed: {error}')
            failures += 1
    print(f'Publication guard: {count} source files, {failures} violation(s)')
    return int(failures != 0)


if __name__ == '__main__':
    raise SystemExit(main())
