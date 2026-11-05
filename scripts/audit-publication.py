#!/usr/bin/env python3
"""Audit a complete exported Git tree; report locations, never matched values.

Dependencies for pixels: Pillow, PyGObject/Rsvg, Pycairo, Tesseract. Gitleaks is a
separate mandatory release gate. A clean result only covers these detectors.
"""
import argparse
import gzip
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import copy
import sys

spec = importlib.util.spec_from_file_location('guard', Path(__file__).with_name('check-publication.py'))
guard = importlib.util.module_from_spec(spec)
# Importing our local guard must not create a .pyc inside the exported tree.
_previous_bytecode_setting = sys.dont_write_bytecode
try:
    sys.dont_write_bytecode = True
    spec.loader.exec_module(guard)
finally:
    sys.dont_write_bytecode = _previous_bytecode_setting
PATTERNS = {
    'private-project-or-person': re.compile(r'(?i)\b(?:cc[a]s|ali[s][eé]|rag\s*[c]hat|li[s]a|am[b]re|ja[d]e)\b'),
    'personal-domain': re.compile(r'(?i)(?:patricehuetz[.]fr|agile[-]up[.]com)'),
    'personal-windows-path': re.compile(r'(?i)[a-z]:[\\/]+Users[\\/]+(?:patri[c]e|patri)(?:[\\/]|\b)'),
}


# Exact lexical alias in Mermaid's bundled language enum (`r.Pug="<alias>"`), the
# legacy id of the Pug template language. Only this exact assignment is ignored.
PUG_ALIAS = re.compile(r'(?<![\w$.])r\.Pug="ja[d]e"')


EMAIL = re.compile(r'(?<![a-zA-Z0-9_.+-])[a-zA-Z0-9][a-zA-Z0-9_.+-]*@([a-zA-Z0-9.-]+\.[a-z]{2,})')
# Match inside a token as well: same-case concatenation has no word boundary.
EMBEDDED_PRIVATE = re.compile(PATTERNS['private-project-or-person'].pattern.replace(r'\b', ''))
# Exact ordinary words, never prefixes: appending a marker must still be flagged.
ORDINARY_WORDS = frozenset('''
    normalisation initialisation utilisation chambre jadeite
    utilisateur utilisateurs actualiser localisation journalisation initialiser
    réutilisation visualisation moccasin normalised balises personnalisés
    utilisable normalise virtualisation reutilisation inutilisation personnalisées
    utilisant sérialisation occasionally sérialisés utilisait canonicaliser
    journaliser reutilisant contextualisee centralisé finalisé spécialisées
    matérialisation normalisé sérialiser personnalisation visualisations visualiser
    utilisations localiser initialise journalisée réalise sérialisées initialised
'''.split())


def identifier_words(text, split_acronyms=True):
    """Expose camelCase, acronym, digit and underscore boundaries to the guard."""
    words = []
    for index, char in enumerate(text):
        previous = text[index - 1] if index else ''
        following = text[index + 1] if index + 1 < len(text) else ''
        if char == '_':
            words.append(' ')
            continue
        if ((previous.islower() and char.isupper())
                or (split_acronyms and previous.isupper() and char.isupper()
                    and following.islower())
                or (previous.isalpha() and char.isdigit())
                or (previous.isdigit() and char.isalpha())):
            words.append(' ')
        words.append(char)
    return ''.join(words)


def findings(data):
    if data.startswith(b'\x1f\x8b'):
        data = gzip.decompress(data)
    for line, _value in guard.violations(data):
        yield {'line': line, 'rule': 'private-host-detail'}
    for number, line in enumerate(data.decode('utf-8', 'replace').splitlines(), 1):
        for match in EMAIL.finditer(line):
            # Tauri icon filenames use dimensions plus a retina scale suffix;
            # this is a filename convention, not a contact address.
            if re.fullmatch(r'\d+x\d+@\d+x\.(?:png|webp|jpg)', match.group()):
                continue
            domain = match.group(1).lower()
            if not (domain.endswith(('.invalid', '.example')) or domain in {
                    'example.com', 'example.org', 'example.net', 'y.tld'}):
                yield {'line': number, 'rule': 'contact-needs-review'}
        for name, pattern in PATTERNS.items():
            if name == 'private-project-or-person':
                line = PUG_ALIAS.sub('r.Pug=""', line)
            if (pattern.search(line)
                    or (name == 'private-project-or-person'
                        and (pattern.search(identifier_words(line))
                             or any(EMBEDDED_PRIVATE.search(word)
                                    and word.casefold() not in ORDINARY_WORDS
                                    # Preserve acronyms in a second view: splitting
                                    # before a lowercase suffix can sever a marker.
                                    # Keep camelCase boundaries for ordinary words.
                                    for text in (identifier_words(line),
                                                 identifier_words(line, split_acronyms=False))
                                    for word in re.findall(r'[^\W\d_]+',
                                        re.sub(r'\\[nrt]', ' ', text)))))):
                yield {'line': number, 'rule': name}


def main():
    # Text regression tests and CI need only the standard library. Pixel audits
    # still require all rendering dependencies and fail if they are absent.
    import gi
    import cairo
    gi.require_version("Rsvg", "2.0")
    from gi.repository import Rsvg
    from PIL import Image

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tree', required=True, type=Path)
    parser.add_argument('--report', required=True, type=Path)
    args = parser.parse_args()
    root = args.tree.resolve(strict=True)
    result = {'files': [], 'media': [], 'findings': [], 'errors': [],
              'scope': 'all exported files, metadata, rendered SVG and every ICO size; no history'}
    with tempfile.TemporaryDirectory(prefix='publication-ocr-', dir=root.parent) as tmp:
        for path in sorted(root.rglob('*')):
            if path.is_dir():
                continue
            rel = path.relative_to(root).as_posix()
            if path.is_symlink():
                result['errors'].append({'path': rel, 'error': 'symlink needs review'})
                continue
            data = path.read_bytes()
            result['files'].append({'path': rel, 'sha256': hashlib.sha256(data).hexdigest()})
            try:
                for hit in findings(data):
                    result['findings'].append(dict(path=rel, layer='bytes', **hit))
                suffix = path.suffix.lower()
                images = []
                if suffix == '.svg':
                    document = ET.fromstring(data)
                    symbols = list(document.iter('{http://www.w3.org/2000/svg}symbol'))
                    variants = []
                    if symbols:
                        for symbol in symbols:
                            rendered = ET.Element('{http://www.w3.org/2000/svg}svg', {
                                'width': '512', 'height': '512',
                                'viewBox': symbol.attrib.get('viewBox', '0 0 512 512')})
                            defs = ET.SubElement(rendered, '{http://www.w3.org/2000/svg}defs')
                            for child in document:
                                defs.append(copy.deepcopy(child))
                            ET.SubElement(rendered, '{http://www.w3.org/2000/svg}use', {
                                '{http://www.w3.org/1999/xlink}href': '#' + symbol.attrib['id']})
                            variants.append((ET.tostring(rendered), symbol.attrib['id']))
                    else:
                        variants = [(data, 'rendered-svg')]
                    for content, label in variants:
                        handle = Rsvg.Handle.new_from_data(content)
                        valid, width, height = handle.get_intrinsic_size_in_pixels()
                        if not valid:
                            width = height = 512
                        width, height = max(1, int(width * 2)), max(1, int(height * 2))
                        surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, width, height)
                        context = cairo.Context(surface)
                        context.set_source_rgb(1, 1, 1)
                        context.paint()
                        viewport = Rsvg.Rectangle()
                        viewport.x = viewport.y = 0
                        viewport.width, viewport.height = width, height
                        if not handle.render_document(context, viewport):
                            raise RuntimeError('SVG rendering failed')
                        raster = Path(tmp) / 'vector.png'
                        surface.write_to_png(str(raster))
                        images.append((Image.open(raster).convert('RGB'), label))
                elif suffix in {'.png', '.ico', '.webp', '.jpg', '.jpeg', '.gif'}:
                    with Image.open(path) as original:
                        for hit in findings(json.dumps(original.info, default=str).encode()):
                            result['findings'].append(dict(path=rel, layer='metadata', **hit))
                        if suffix == '.ico':
                            images = [(original.ico.getimage(size).convert('RGB'), str(size))
                                      for size in sorted(original.ico.sizes())]
                        else:
                            for frame in range(getattr(original, 'n_frames', 1)):
                                original.seek(frame)
                                images.append((original.convert('RGB'), str(frame)))
                elif b'\0' in data and not data.startswith(b'\x1f\x8b'):
                    raise RuntimeError('unsupported binary needs review')
                for index, (picture, frame) in enumerate(images):
                    raster = Path(tmp) / f'frame-{index}.png'
                    # Upscale small icons for OCR without changing the source.
                    if max(picture.size) < 512:
                        scale = max(1, 512 // max(picture.size))
                        picture = picture.resize((picture.width * scale, picture.height * scale))
                    picture.save(raster)
                    proc = subprocess.run(['tesseract', str(raster), 'stdout'], capture_output=True)
                    if proc.returncode:
                        raise RuntimeError('OCR failed')
                    result['media'].append({'path': rel, 'frame': frame, 'ocr_bytes': len(proc.stdout)})
                    for hit in findings(proc.stdout):
                        result['findings'].append(dict(path=rel, layer='pixels', frame=frame, **hit))
            except Exception as error:
                result['errors'].append({'path': rel, 'error': str(error)})
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({k: len(result[k]) for k in ['files', 'media', 'findings', 'errors']}))
    return int(bool(result['findings'] or result['errors']))


if __name__ == '__main__':
    raise SystemExit(main())
