"""Regression checks for privacy markers embedded in source identifiers."""
import gzip
from pathlib import Path
import runpy
import unittest
import tempfile
import shutil
import subprocess
import sys


audit = runpy.run_path(str(Path(__file__).with_name('audit-publication.py')))


class IdentifierPrivacyTests(unittest.TestCase):
    # Assemble detector fixtures so the tests do not themselves publish markers.
    markers = ('Li' + 'sa', 'Am' + 'bre', 'Ja' + 'de',
               'CC' + 'AS', 'Ali' + 'sé', 'Rag' + 'Chat')

    def test_import_does_not_add_bytecode_to_audited_tree(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name in ('audit-publication.py', 'check-publication.py'):
                shutil.copyfile(Path(__file__).with_name(name), root / name)
            subprocess.run([sys.executable, '-c',
                            'import runpy,sys; runpy.run_path(sys.argv[1])',
                            str(root / 'audit-publication.py')], check=True)
            self.assertEqual(sorted(p.name for p in root.iterdir()),
                             ['audit-publication.py', 'check-publication.py'])

    def test_embedded_identifiers_are_detected(self):
        for marker_index, marker in enumerate(self.markers):
            for shape_index, identifier in enumerate((
                    'texte' + marker, 'hide' + marker + 'Bubble',
                    'hide_' + marker.lower() + '_bubble',
                    marker + 'Widget', 'hide' + marker.upper() + 'Bubble',
                    'widget2' + marker + '3')):
                with self.subTest(marker=marker_index, shape=shape_index):
                    self.assertEqual(list(audit['findings'](identifier.encode())), [
                        {'line': 1, 'rule': 'private-project-or-person'}])

    def test_ordinary_words_and_neutral_identifiers_are_allowed(self):
        text = ('normalisation initialisation utilisation chambre jadeite\n'
                'normalisationHelper HTTPServer hideInfoBubble texteWidget\n'
                '128x128@2x.png contact@example.com')
        self.assertEqual(list(audit['findings'](text.encode())), [])

    def test_pug_language_alias_is_the_only_allowed_use(self):
        # Mermaid's bundled enum maps Pug to the legacy language id; that exact
        # assignment is a lexical alias, not a person or project reference.
        alias = 'Ja' + 'de'
        lower = alias.lower()
        allowed = 'r.Powershell="powershell",r.Pug="' + lower + '",r.Python="python"'
        self.assertEqual(list(audit['findings'](allowed.encode())), [])
        for text in ('"' + lower + '"', 'r.Pug="' + lower + '" ' + lower,
                     'r.Pug="' + lower + 'x"', 'r.Other="' + lower + '"',
                     'Pug="' + alias + ' Martin"'):
            with self.subTest(text=text):
                self.assertEqual(list(audit['findings'](text.encode())), [
                    {'line': 1, 'rule': 'private-project-or-person'}])

    def test_same_case_concatenation_is_detected(self):
        for marker_index, marker in enumerate(self.markers):
            for shape_index, identifier in enumerate((
                    'texte' + marker.lower(), 'hide' + marker.lower() + 'bubble',
                    marker.lower() + 'widget', 'TEXTE' + marker.upper(),
                    'HIDE' + marker.upper() + 'BUBBLE', marker.upper() + 'WIDGET')):
                with self.subTest(marker=marker_index, shape=shape_index):
                    self.assertEqual(list(audit['findings'](identifier.encode())), [
                        {'line': 1, 'rule': 'private-project-or-person'}])

    def test_same_case_gzip_and_ordinary_word_prefix(self):
        text = 'neutral\nnormalisation' + self.markers[0].lower() + '\n'
        self.assertEqual(list(audit['findings'](gzip.compress(text.encode()))), [
            {'line': 2, 'rule': 'private-project-or-person'}])

    def test_acronym_followed_by_lowercase_is_detected(self):
        for marker_index, marker in enumerate(self.markers):
            for prefix in ('', 'prefix', 'PREFIX'):
                for compressed in (False, True):
                    with self.subTest(marker=marker_index, prefix=prefix,
                                      compressed=compressed):
                        data = ('neutral\n' + prefix + marker.upper() + 'widget\n').encode()
                        if compressed:
                            data = gzip.compress(data)
                        self.assertEqual(list(audit['findings'](data)), [
                            {'line': 2, 'rule': 'private-project-or-person'}])

    def test_ordinary_words_are_exact_exceptions(self):
        for word in audit['ORDINARY_WORDS']:
            with self.subTest(word=word):
                self.assertEqual(list(audit['findings'](word.encode())), [])
                self.assertEqual(list(audit['findings'](
                    (word + self.markers[0].lower()).encode())), [
                        {'line': 1, 'rule': 'private-project-or-person'}])

    def test_gzip_keeps_line_numbers_and_redacts_values(self):
        text = 'neutral\nhide' + self.markers[0] + 'Bubble\n'
        self.assertEqual(list(audit['findings'](gzip.compress(text.encode()))), [
            {'line': 2, 'rule': 'private-project-or-person'}])

    def test_existing_plain_text_detection_is_preserved(self):
        for index, marker in enumerate(self.markers):
            with self.subTest(marker=index):
                self.assertEqual(list(audit['findings'](marker.lower().encode())), [
                    {'line': 1, 'rule': 'private-project-or-person'}])

    def test_ordinary_inflections_in_notes_and_upstream_are_not_private(self):
        self.assertEqual(list(audit['findings']('sérialisées initialised'.encode())), [])

    def test_personal_domain_without_email_is_detected(self):
        domain = 'agile' + '-up.com'
        self.assertEqual(list(audit['findings'](domain.encode())), [
            {'line': 1, 'rule': 'personal-domain'}])

    def test_real_contact_domains_require_review(self):
        address = 'contact@' + 'github.com'
        self.assertEqual(list(audit['findings'](address.encode())), [
            {'line': 1, 'rule': 'contact-needs-review'}])


if __name__ == '__main__':
    unittest.main()
