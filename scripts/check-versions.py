#!/usr/bin/env python3
"""Check first-party release manifests and, optionally, the shipped CLI."""
import argparse
import json
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]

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

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary')
    args = parser.parse_args()
    check(args.binary)
