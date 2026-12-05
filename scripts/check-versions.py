#!/usr/bin/env python3
"""Check release versions and links on the published landing pages."""
import argparse
from html.parser import HTMLParser
import json
from pathlib import Path
import subprocess
import tomllib
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]


class PageLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = set()
        self.links = []
        self.nav_links = []
        self.in_nav = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == 'nav':
            self.in_nav = True
        if attrs.get('id'):
            self.ids.add(attrs['id'])
        for attr in ('href', 'src'):
            if attrs.get(attr):
                self.links.append(attrs[attr])
        if self.in_nav and tag == 'a' and attrs.get('href'):
            self.nav_links.append(attrs['href'])

    def handle_endtag(self, tag):
        if tag == 'nav':
            self.in_nav = False


def check_page_links():
    docs = (ROOT / 'docs').resolve()
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
    repository = workspace['workspace']['package']['repository'].rstrip('/')
    license_url = f'{repository}/blob/main/LICENSE'
    errors = []
    for page in [docs / 'index.html', docs / 'index.fr.html']:
        parsed = PageLinks()
        parsed.feed(page.read_text(encoding='utf-8'))
        if '#features' not in parsed.nav_links:
            errors.append(f'{page.name}: navigation does not link to #features')
        if license_url not in parsed.links:
            errors.append(f'{page.name}: missing repository LICENSE link')
        for link in parsed.links:
            parts = urlsplit(link)
            if parts.scheme or parts.netloc:
                continue
            target = (page.parent / unquote(parts.path)).resolve() if parts.path else page
            if not target.is_relative_to(docs):
                errors.append(f'{page.name}: {link} escapes the published docs directory')
            elif not target.is_file():
                errors.append(f'{page.name}: {link} does not exist in docs')
            elif target == page and parts.fragment and unquote(parts.fragment) not in parsed.ids:
                errors.append(f'{page.name}: {link} has no matching id')
    if errors:
        raise ValueError('\n'.join(errors))
    print('Landing page links: OK')


def check(binary=None):
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
    expected = workspace['workspace']['package']['version']
    checked = []
    def verify(label, actual):
        if actual != expected:
            raise ValueError(f'{label}: {actual!r}, expected {expected}')
        checked.append(label)
    packages = {}
    manifests = sorted(ROOT.glob('crates/*/Cargo.toml')) + [ROOT / 'nexus-brain/src-tauri/Cargo.toml']
    for path in manifests:
        package = tomllib.loads(path.read_text())['package']
        version = package['version']
        verify(str(path.relative_to(ROOT)), expected if version == {'workspace': True} else version)
        packages[package['name']] = expected
    for filename in ['Cargo.lock', 'nexus-brain/src-tauri/Cargo.lock']:
        for package in tomllib.loads((ROOT / filename).read_text())['package']:
            if package['name'] in packages:
                verify(f'{filename}:{package["name"]}', package['version'])
    for directory in ['chat-ui', 'nexus-brain', 'export-runtime', 'crates/code-explorer-desktop/ui']:
        for filename in ['package.json', 'package-lock.json']:
            path = ROOT / directory / filename
            data = json.loads(path.read_text())
            verify(f'{directory}/{filename}', data['version'])
            if filename == 'package-lock.json':
                verify(f'{directory}/{filename}:root', data['packages']['']['version'])
    for filename in ['nexus-brain/src-tauri/tauri.conf.json', 'crates/code-explorer-desktop/tauri.conf.json']:
        verify(filename, json.loads((ROOT / filename).read_text())['version'])
    verify('.claude-plugin/plugin.json', json.loads((ROOT / '.claude-plugin/plugin.json').read_text())['version'])
    marketplace = json.loads((ROOT / '.claude-plugin/marketplace.json').read_text())
    for plugin in marketplace['plugins']:
        verify('.claude-plugin/marketplace.json:' + plugin['name'], plugin['version'])
    if binary:
        verify('--version', subprocess.check_output([str(Path(binary).resolve()), '--version'], text=True).strip().split()[-1])
    print(f'Version coherence: {len(checked)} checks passed ({expected})')
    check_page_links()

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary')
    args = parser.parse_args()
    check(args.binary)
