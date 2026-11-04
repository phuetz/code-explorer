"""Phone detector of scan-history.py: standalone numbers only, never digest fragments."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name('scan-history.py')
AUDIT = Path(__file__).with_name('audit-publication.py')


def scan(text):
    """Commit `text` in a throwaway repository, run the scanner, return phone hits."""
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        (root / 'scripts').mkdir()
        (root / 'scripts' / 'audit-publication.py').write_bytes(AUDIT.read_bytes())
        for name in ('check-publication.py',):
            (root / 'scripts' / name).write_bytes(AUDIT.with_name(name).read_bytes())
        (root / 'sample.txt').write_text(text, encoding='utf-8')
        git = ['git', '-C', str(root), '-c', 'user.name=t', '-c', 'user.email=t@example.com']
        subprocess.run([*git, 'init', '-q'], check=True)
        subprocess.run([*git, 'add', 'sample.txt'], check=True)
        subprocess.run([*git, 'commit', '-q', '-m', 'sample'], check=True)
        report = root.parent / (root.name + '-report.json')
        try:
            subprocess.run([sys.executable, '-I', '-B', str(SCRIPT), '--single-tree',
                            '--revision', 'HEAD', '--git-dir', str(root / '.git'),
                            '--report', str(report), '--media-dir', str(root / 'media')],
                           cwd=root, capture_output=True)
            found = json.loads(report.read_text())['findings']
        finally:
            report.unlink(missing_ok=True)
    return [f for f in found if f['path'] == 'sample.txt' and f['rule'] == 'phone-needs-review']


def spaced(pairs, sep):
    """Join digit pairs at run time: no phone-shaped literal in this file."""
    return sep.join(pairs)


class PhoneDetectorTests(unittest.TestCase):
    # Assembled at run time so this file holds no phone-shaped literal itself.
    standalone = ('06 12 3' + '4 56 78', '06.12.3' + '4.56.78', '06123' + '45678',
                  '+33 6 12 3' + '4 56 78')
    digest_fragments = ('checksum = "94fb8275041c72129eb51b7d0322c29b8387a0386' + '127718b096429201"',
                        'key=a0612' + '345678', '0612' + '345678z', 'x_0612' + '345678')
    pairs = ('01', '23', '45', '67', '89')
    # The French national forms the counting placeholder used to hide.
    national = tuple(map(spaced, (pairs,) * 3, (' ', '.', '-')))
    p = pairs
    # Assembled from pieces: every shape the mission lists, none written out.
    other_forms = (
        '+33 1 ' + spaced(p[1:], ' '),
        '+33' + '1' + spaced(p[1:], ''),
        '0033 1 ' + spaced(p[1:], ' '),
        '+33 (0)1 ' + spaced(p[1:], ' '),
        '(' + p[0] + ') ' + spaced(p[1:], ' '),
        spaced(('06', '12', '34', '56', '78'), ' '),
        spaced(('07', '12', '34', '56', '78'), '.'),
        spaced(('06', '12', '34', '56', '78'), '\u00a0'),
        spaced(p[:4] + ('88',), ''),  # compact, not the counting placeholder
        '(' + p[0] + ')' + spaced(p[1:], ''),
    )
    not_numbers = (
        'sha256 ' + 'ab' * 32,
        'digits only: ' + '01234' + '56789',
        'version 1.2.3 and 10.0.19045.5073',
        'at 2026-11-04T14:42:00Z',
        'epoch 17' + '30731320',
        'id 20261104' + '144200',
        'too long 0' + '6123456789' + '0',
        'range 2026-01-23 up',
    )
    placeholder = '01234' + '56789'

    def test_standalone_numbers_are_still_flagged(self):
        for number in self.standalone:
            with self.subTest(number=number):
                self.assertEqual(len(scan('tel: ' + number + '\n')), 1)

    def test_national_numbers_with_separators_are_flagged(self):
        for number in self.national:
            with self.subTest(number=number):
                self.assertEqual(len(scan('tel: ' + number + '\n')), 1)

    def test_every_listed_shape_is_flagged(self):
        for number in self.other_forms:
            with self.subTest(number=number):
                self.assertEqual(len(scan('tel: ' + number + '\n')), 1)

    def test_non_numbers_are_not_flagged(self):
        for text in self.not_numbers:
            with self.subTest(text=text):
                self.assertEqual(scan(text + '\n'), [])

    def test_digits_inside_a_longer_token_are_not_numbers(self):
        for text in self.digest_fragments:
            with self.subTest(text=text):
                self.assertEqual(scan(text + '\n'), [])

    def test_digit_alphabet_placeholder_is_not_a_number(self):
        self.assertEqual(scan("const d = '" + self.placeholder + "/@.';\n"), [])
        self.assertEqual(scan('abc' + self.placeholder + '+/=\n'), [])


if __name__ == '__main__':
    unittest.main()
