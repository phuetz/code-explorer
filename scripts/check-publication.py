#!/usr/bin/env python3
"""Reject private host details in tracked content, including gzip assets.

Private names are loaded from an external JSON file through
CODE_EXPLORER_PRIVATE_MARKERS_FILE. Public CI explicitly uses --network-only.
The three shared-address examples below are project fixtures.
"""
import argparse
import gzip
import hashlib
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


EMAIL_PATTERNS = (
    (re.compile(rb'(?i)(?<![\w.+-])[a-z0-9._%+-]{1,64}@[a-z0-9.-]{1,253}\.[a-z]{2,63}(?![\w.-])'), 'utf-8'),
    (re.compile(rb'(?i)(?:[a-z0-9._%+-]\x00){1,64}@\x00(?:[a-z0-9.-]\x00){1,253}\.\x00(?:[a-z]\x00){2,63}'), 'utf-16le'),
    (re.compile(rb'(?i)(?:\x00[a-z0-9._%+-]){1,64}\x00@(?:\x00[a-z0-9.-]){1,253}\x00\.(?:\x00[a-z]){2,63}'), 'utf-16be'),
)
EXAMPLE_EMAIL_DOMAINS = {'example.com', 'example.org', 'example.net', 'y.tld'}
# The maintainer's public business contact, printed on the overview. Exact address and
# folder only: any other address there, or this one elsewhere, is still reported.
OVERVIEW = 'docs/plaquette/'
OVERVIEW_CONTACT = 'contact' + '@' + 'agile-up.com'
# These strings are asset/template syntax in the tracked source, not addresses.
FALSE_EMAIL_DOMAINS = {'2x.png', 'html.partial'}
# Upstream attributions compiled into every release binary, qualified by their
# exact surrounding text only (ring 0.17 assembly banners: "<algorithm>,
# CRYPTOGAMS by <...>", and the one ARMv8 banner worded differently, taken
# whole from ghash-neon-armv8; ring is listed in THIRD-PARTY-NOTICES).
CRYPTOGAMS_PREFIXES = (
    b', CRYPTOGAMS by <',
    b'\0GHASH for ARMv8, derived from ARMv4 version by <',
)
CRYPTOGAMS_ADDRESS = b'appro' + b'@' + b'openssl.org'
NATIVE_BINARY_MAGIC = (
    b'\x7fELF', b'MZ',
    b'\xfe\xed\xfa\xce', b'\xce\xfa\xed\xfe',
    b'\xfe\xed\xfa\xcf', b'\xcf\xfa\xed\xfe',
    b'\xca\xfe\xba\xbe', b'\xbe\xba\xfe\xca',
    b'\xca\xfe\xba\xbf', b'\xbf\xba\xfe\xca',
)


def qualified_attribution(data, start, end):
    return (any(data.endswith(prefix, 0, start) for prefix in CRYPTOGAMS_PREFIXES)
            and data[start:end] == CRYPTOGAMS_ADDRESS
            and data[end:end + 2] == b'>\0')


def example_domain(domain):
    # Subdomains of the reserved example domains are reserved too (RFC 2606).
    return (domain in EXAMPLE_EMAIL_DOMAINS or domain.endswith('.invalid')
            or domain.endswith(('.example.com', '.example.org', '.example.net')))


def email_violations(data, *, compiled_attributions=False, approved=()):
    """Yield offsets only; address values are never copied into diagnostics."""
    native = data.startswith(NATIVE_BINARY_MAGIC)
    for pattern, encoding in EMAIL_PATTERNS:
        for match in pattern.finditer(data):
            value = match.group().decode(encoding).casefold()
            domain = value.rsplit('@', 1)[-1]
            # A percent sign right before the at sign is the Objective-C object placeholder.
            if native and value.split('@', 1)[0].endswith('%'):
                continue
            if (compiled_attributions and encoding == 'utf-8'
                    and qualified_attribution(data, match.start(), match.end())):
                continue
            if value not in approved and domain not in FALSE_EMAIL_DOMAINS and not example_domain(domain):
                yield match.start()


def email_shape(data, offset):
    """Describe a refused candidate without its value: masked text and Mach-O section."""
    for pattern, encoding in EMAIL_PATTERNS:
        match = pattern.match(data, offset)
        if match:
            text = match.group().decode(encoding)[:120]
            shape = re.sub(r'[0-9]', '9', re.sub(r'[A-Za-z]', 'a', text))
            return f'{encoding} {shape}{macho_section(data, offset)}'
    return 'unknown'


def macho_section(data, offset):
    """Name the 64-bit little-endian Mach-O segment and section holding an offset."""
    if not data.startswith(b'\xcf\xfa\xed\xfe') or len(data) < 32:
        return ''
    place, position = '', 32
    for _ in range(int.from_bytes(data[16:20], 'little')):
        command = int.from_bytes(data[position:position + 4], 'little')
        size = int.from_bytes(data[position + 4:position + 8], 'little')
        if size < 8 or position + size > len(data):
            break
        if command == 0x19 and size >= 72:  # LC_SEGMENT_64
            start = int.from_bytes(data[position + 40:position + 48], 'little')
            length = int.from_bytes(data[position + 48:position + 56], 'little')
            if start <= offset < start + length:
                place = data[position + 8:position + 24].rstrip(b'\0').decode('ascii', 'replace')
                for index in range(int.from_bytes(data[position + 64:position + 68], 'little')):
                    head = position + 72 + index * 80
                    first = int.from_bytes(data[head + 48:head + 52], 'little')
                    if first <= offset < first + int.from_bytes(data[head + 40:head + 48], 'little'):
                        place += ',' + data[head:head + 16].rstrip(b'\0').decode('ascii', 'replace')
        position += size
    return f' in {place}' if place else ''


def payload_email_violations(label, data, notices_digest, *, artifact=False):
    # The legal inventory pins the complete upstream attribution text.
    if label.split('!')[-1].removeprefix('./') == 'THIRD-PARTY-NOTICES' and notices_digest:
        if hashlib.sha256(data.replace(b'\r\n', b'\n')).hexdigest() == notices_digest:
            return
    yield from email_violations(
        data, compiled_attributions=artifact and data.startswith(NATIVE_BINARY_MAGIC),
        approved=() if artifact or not label.replace('\\', '/').startswith(OVERVIEW) else (OVERVIEW_CONTACT,)
    )


def user_path_violations(data):
    for pattern in USER_PATHS:
        for match in pattern.finditer(data):
            yield match.start()



def violations(data, markers=()):
    if data.startswith(b'\x1f\x8b'):
        data = gzip.decompress(data)
    # UTF-16 markers can occur in native Windows resources at either alignment.
    # The ordinary UTF-8 line scan below remains authoritative for text files.
    for marker in markers:
        if marker.isascii():
            for encoding in ('utf-16le', 'utf-16be'):
                if re.search(re.escape(marker.encode(encoding)), data, re.IGNORECASE):
                    yield 0, marker
        else:
            for encoding in ('utf-16le', 'utf-16be'):
                for alignment in (0, 1):
                    if marker in data[alignment:].decode(encoding, 'ignore').casefold():
                        yield 0, marker
                        break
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


def archive_metadata(label, data, depth=0, neutral_owner=False):
    """Inspect archive names, comments, PAX fields and ownership without extracting."""
    if depth > 8:
        raise ValueError(f'{label}: archive nesting too deep')
    lower = label.lower()
    if data.startswith((b'PK\x03\x04', b'PK\x05\x06', b'PK\x07\x08')):
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            yield f'{label}!metadata', archive.comment
            for member in archive.infolist():
                metadata = member.filename.encode('utf-8') + b'\0' + member.comment + b'\0' + member.extra
                yield f'{label}!member metadata', metadata
                if not member.is_dir():
                    yield from archive_metadata(f'{label}!{member.filename}', archive.read(member), depth + 1, neutral_owner)
    elif data.startswith(b'\x1f\x8b'):
        if len(data) < 10:
            raise ValueError(f'{label}: incomplete gzip header')
        flags = data[3]
        pos = 10
        if flags & 4:
            if pos + 2 > len(data):
                raise ValueError(f'{label}: incomplete gzip extra length')
            length = int.from_bytes(data[pos:pos + 2], 'little')
            pos += 2
            if pos + length > len(data):
                raise ValueError(f'{label}: incomplete gzip extra')
            yield f'{label}!gzip metadata', data[pos:pos + length]
            pos += length
        for bit in (8, 16):
            if flags & bit:
                end = data.find(b'\0', pos)
                if end < 0:
                    raise ValueError(f'{label}: unterminated gzip header')
                yield f'{label}!gzip metadata', data[pos:end]
                pos = end + 1
        inner = label[:-3] if lower.endswith('.gz') else (label[:-4] + '.tar' if lower.endswith('.tgz') else label)
        yield from archive_metadata(inner, gzip.decompress(data), depth + 1, neutral_owner)
    elif lower.endswith('.tar') or (len(data) >= 512 and data[257:262] == b'ustar'):
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:') as archive:
            yield f'{label}!archive metadata', json.dumps(archive.pax_headers, ensure_ascii=False).encode()
            for member in archive:
                if neutral_owner and (member.uid != 0 or member.gid != 0 or member.uname or member.gname):
                    raise ValueError(f'{label}: non-neutral tar ownership')
                fields = (member.name, member.linkname, member.uname, member.gname,
                          json.dumps(member.pax_headers, ensure_ascii=False))
                yield f'{label}!member metadata', '\0'.join(fields).encode('utf-8')
                if member.isfile():
                    stream = archive.extractfile(member)
                    if stream is None:
                        raise ValueError(f'{label}: cannot read member')
                    yield from archive_metadata(f'{label}!{member.name}', stream.read(), depth + 1, neutral_owner)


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

    def test_business_contact_is_accepted_only_on_the_overview(self):
        contact, other = OVERVIEW_CONTACT.encode(), b'person' + b'@' + b'agile-up.com'
        page = OVERVIEW + 'page.mjs'
        self.assertFalse(list(payload_email_violations(page, contact, None)))
        self.assertFalse(list(payload_email_violations(page.replace('/', '\\'), contact, None)))
        for label, data, artifact in [(page, other, False), (page, b'x' + contact, False),
                                      ('README.md', contact, False), ('other/' + page, contact, False),
                                      (page, contact, True), ('release.zip!' + page, contact, True)]:
            with self.subTest(label=label, artifact=artifact):
                self.assertTrue(list(payload_email_violations(label, data, None, artifact=artifact)))

    def test_reserved_example_subdomains_are_not_addresses(self):
        self.assertFalse(list(email_violations(b'http://localhost:80' + b'@' + b'evil.example.com/v1')))
        self.assertTrue(list(email_violations(b'user' + b'@' + b'evil-example.com')))

    def test_objective_c_placeholder_is_not_an_address_in_a_native_binary(self):
        text = b'\0name-%' + b'@' + b'.part.model\0'
        macho = b'\xcf\xfa\xed\xfe' + b'\0' * 28
        self.assertFalse(list(email_violations(macho + text)))
        self.assertTrue(list(email_violations(text)))
        self.assertTrue(list(email_violations(macho + b'\0name' + b'@' + b'private.model\0')))

    def test_refused_candidate_is_located_and_masked(self):
        address = b'jane.doe7' + b'@' + b'private-host.fr'
        word = lambda value, size=4: value.to_bytes(size, 'little')
        section = b'__cstring'.ljust(16, b'\0') + b'__TEXT'.ljust(16, b'\0') + word(0, 8) + word(64, 8) + word(184) + b'\0' * 28
        segment = (word(0x19) + word(152) + b'__TEXT'.ljust(16, b'\0') + word(0, 8) + word(248, 8) + word(0, 8)
                   + word(248, 8) + b'\0' * 8 + word(1) + word(0) + section)
        data = b'\xcf\xfa\xed\xfe' + b'\0' * 12 + word(1) + word(152) + b'\0' * 8 + segment + address.ljust(64, b'\0')
        offsets = list(email_violations(data))
        self.assertEqual(offsets, [184])
        shape = email_shape(data, offsets[0])
        self.assertEqual(shape, 'utf-8 aaaa.aaa9' + '@' + 'aaaaaaa-aaaa.aa in __TEXT,__cstring')
        self.assertNotIn('jane', shape)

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


def main(root=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--network-only', action='store_true', help='Explicitly scan IP addresses only, without private markers')
    parser.add_argument('--artifact', action='append', type=Path, default=[],
                        help='Also scan a release archive or binary; repeat for each artifact')
    parser.add_argument('--reject-user-paths', action='store_true',
                        help='Reject user profile paths in release artifacts')
    parser.add_argument('--reject-emails', action='store_true',
                        help='Reject unqualified email-like strings in sources and artifacts')
    parser.add_argument('--require-notices', action='store_true',
                        help='Require LICENSE and THIRD-PARTY-NOTICES at each archive root')
    args = parser.parse_args()
    if args.require_notices and not args.artifact:
        parser.error('--require-notices requires --artifact')
    if args.self_test:
        result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(GuardTests))
        if not result.wasSuccessful():
            return 1
    root = root or Path(__file__).resolve().parents[1]
    paths = source_paths(root)
    notices_digest = None
    inventory = root / 'licenses/inventory.json'
    if args.reject_emails and inventory.is_file():
        notices_digest = json.loads(inventory.read_text(encoding='utf-8'))['notices_sha256']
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
            source_data = (root / path).read_bytes()
            for label, metadata in archive_metadata(str(path), source_data):
                for offset in user_path_violations(metadata):
                    print(f'{label}: byte {offset}: user profile path')
                    failures += 1
                if args.reject_emails:
                    for offset in email_violations(metadata):
                        print(f'{label}: byte {offset}: unqualified email candidate')
                        failures += 1
                for number, _ in violations(metadata, markers):
                    print(f'{label}:{number}: forbidden private detail')
                    failures += 1
            for label, data in archive_members(str(path), source_data):
                for offset in user_path_violations(data):
                    print(f'{label}: byte {offset}: user profile path')
                    failures += 1
                if args.reject_emails:
                    for offset in payload_email_violations(label, data, notices_digest):
                        print(f'{label}: byte {offset}: unqualified email candidate')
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
            artifact_data = artifact.read_bytes()
            for label, metadata in archive_metadata(str(artifact), artifact_data, neutral_owner=args.require_notices):
                if args.reject_user_paths:
                    for offset in user_path_violations(metadata):
                        print(f'{label}: byte {offset}: user profile path')
                        failures += 1
                if args.reject_emails:
                    for offset in email_violations(metadata):
                        print(f'{label}: byte {offset}: unqualified email candidate')
                        failures += 1
                for number, _ in violations(metadata, markers):
                    print(f'{label}:{number}: forbidden private detail')
                    failures += 1
            for label, payload in archive_members(str(artifact), artifact_data):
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
                if args.reject_emails:
                    for offset in payload_email_violations(label, payload, notices_digest, artifact=True):
                        print(f'{label}: byte {offset}: unqualified email candidate ({email_shape(payload, offset)})')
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
