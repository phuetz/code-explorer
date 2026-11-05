#!/usr/bin/env python3
"""Reject private host details in tracked content, including gzip assets.

The three CGNAT addresses below are project examples, not an IANA-reserved
range. No other address in the shared-address block is accepted.
"""
import argparse
import gzip
import ipaddress
from pathlib import Path
import re
import subprocess
import unittest

# Assemble private markers so the checker also checks its own source unchanged.
PRIVATE = ('/home/' + 'patrice', '/data/' + 'patrice', 'mini' + 'star', 'dark' + 'star')
SHARED = ipaddress.ip_network('100.' + '64.0.0/10')
EXAMPLES = {'100.64.0.1', '100.64.0.10', '100.64.0.11'}
INTERNAL = tuple(ipaddress.ip_network(prefix + rest) for prefix, rest in [
    ('10.', '0.0.0/8'), ('172.', '16.0.0/12'), ('192.', '168.0.0/16')])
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
            if ((address in SHARED and str(address) not in EXAMPLES)
                    or any(address in network for network in INTERNAL)):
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

    def test_rfc1918_addresses_are_not_public_examples(self):
        for address in ['10.' + '0.0.1', '172.' + '16.0.1', '192.' + '168.1.10']:
            with self.subTest(address=address):
                self.assertTrue(list(violations(address.encode())))
        self.assertFalse(list(violations(b'192.0.2.10')))

    def test_padded_shared_address_is_not_an_escape(self):
        self.assertTrue(list(violations(f"100.{64:03d}.0.2".encode())))

    def test_binary_and_gzip(self):
        private = PRIVATE[0].encode()
        self.assertTrue(list(violations(b'\x00' + private)))
        self.assertTrue(list(violations(gzip.compress(private))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(GuardTests))
        if not result.wasSuccessful():
            return 1
    root = Path(subprocess.check_output(['git', 'rev-parse', '--show-toplevel'], text=True).strip())
    paths = subprocess.check_output(['git', 'ls-files', '-z'], cwd=root).split(b'\0')
    failures = 0
    count = 0
    for raw in paths:
        if not raw:
            continue
        path = Path(raw.decode('utf-8'))
        count += 1
        try:
            for number, marker in violations((root / path).read_bytes()):
                print(f'{path}:{number}: forbidden private detail ({marker})')
                failures += 1
        except (OSError, EOFError) as error:
            print(f'{path}: scan failed: {error}')
            failures += 1
    print(f'Publication guard: {count} tracked files, {failures} violation(s)')
    return int(failures != 0)


if __name__ == '__main__':
    raise SystemExit(main())
