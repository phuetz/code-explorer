#!/usr/bin/env python3
"""Reject private host details in tracked content, including gzip assets.

The three CGNAT addresses below are project examples, not an IANA-reserved
range. No other address in the shared-address block is accepted.
"""
import argparse
import gzip
import ipaddress
import os
from pathlib import Path
import re
import subprocess
import unittest

# Assemble private markers so the checker also checks its own source unchanged.
PRIVATE = ('/home/' + 'patrice', '/data/' + 'patrice', 'mini' + 'star', 'dark' + 'star')
SHARED = ipaddress.ip_network('100.' + '64.0.0/10')
EXAMPLES = {'100.64.0.1', '100.64.0.10', '100.64.0.11'}
IPV4 = re.compile(r'(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])')


def violations(data):
    if data.startswith(b'\x1f\x8b'):
        data = gzip.decompress(data)
    # Decode binary files too: embedded ASCII private paths must not bypass CI.
    for number, line in enumerate(data.decode('utf-8', 'replace').splitlines(), 1):
        for marker in PRIVATE:
            if marker in line.lower():
                yield number, marker
        for match in IPV4.finditer(line):
            try:
                address = ipaddress.ip_address(".".join(str(int(part)) for part in match.group().split(".")))
            except ValueError:
                continue
            if address in SHARED and str(address) not in EXAMPLES:
                yield number, str(address)


class GuardTests(unittest.TestCase):
    def test_private_markers_case_insensitive(self):
        for marker in PRIVATE:
            with self.subTest(marker=marker):
                self.assertTrue(list(violations(marker.upper().encode())))

    def test_shared_range_boundaries(self):
        for address in ['100.' + '64.0.0', '100.' + '64.0.2', '100.' + '127.255.255']:
            self.assertTrue(list(violations(address.encode())))
        for address in [*EXAMPLES, '100.63.255.255', '100.128.0.0', '192.0.2.1']:
            self.assertFalse(list(violations(address.encode())))

    def test_padded_shared_address_is_not_an_escape(self):
        self.assertTrue(list(violations(f"100.{64:03d}.0.2".encode())))

    def test_binary_and_gzip(self):
        private = PRIVATE[0].encode()
        self.assertTrue(list(violations(b'\x00' + private)))
        self.assertTrue(list(violations(gzip.compress(private))))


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
    args = parser.parse_args()
    if args.self_test:
        result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(GuardTests))
        if not result.wasSuccessful():
            return 1
    root = Path(__file__).resolve().parents[1]
    paths = source_paths(root)
    failures = 0
    count = 0
    for path in paths:
        count += 1
        try:
            if (root / path).is_symlink() or not (root / path).resolve().is_relative_to(root):
                raise OSError("refusing linked path")
            for number, marker in violations((root / path).read_bytes()):
                print(f'{path}:{number}: forbidden private detail ({marker})')
                failures += 1
        except (OSError, EOFError) as error:
            print(f'{path}: scan failed: {error}')
            failures += 1
    print(f'Publication guard: {count} source files, {failures} violation(s)')
    return int(failures != 0)


if __name__ == '__main__':
    raise SystemExit(main())
