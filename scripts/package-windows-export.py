#!/usr/bin/env python3
"""Assemble a Windows export ZIP without publishing or installing anything.

Node.js >=20 is a prerequisite. An optional prepared runtime ZIP supplies
Playwright + Windows Chromium for an offline installation; otherwise the
included installer restores the explicit npm lock locally to the package.
"""
import argparse
from pathlib import Path
import zipfile

ROOT = Path(__file__).resolve().parents[1]


def package(binary, output, runtime_archive=None):
    if not binary.is_file():
        raise ValueError(f"Executable absent : {binary}")
    legal = ['LICENSE', 'THIRD-PARTY-NOTICES']
    for name in legal:
        if not (ROOT / name).is_file() or not (ROOT / name).stat().st_size:
            raise ValueError(f'Notice absente ou vide : {name}')
    with zipfile.ZipFile(output, 'x', compression=zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for name in legal:
            z.write(ROOT / name, name)
        z.write(binary, 'code-explorer.exe')
        for dll in sorted(binary.parent.glob('*.dll')):
            z.write(dll, dll.name)
        for name in ['package.json', 'package-lock.json', 'check.cjs']:
            z.write(ROOT / 'export-runtime' / name, f'export-runtime/{name}')
        z.write(ROOT / 'crates/code-explorer-output/src/browser-runtime.cjs', 'export-runtime/browser-runtime.cjs')
        z.write(ROOT / 'scripts/install-export.cmd', 'install-export.cmd')
        z.write(ROOT / 'docs/windows-export.md', 'README-EXPORT.md')
        if runtime_archive:
            with zipfile.ZipFile(runtime_archive) as runtime:
                names = runtime.namelist()
                if 'export-runtime/node_modules/playwright/package.json' not in names:
                    raise ValueError('Runtime incomplet : Playwright absent')
                for name in names:
                    if (not name.startswith(('export-runtime/node_modules/', 'export-runtime/browsers/'))
                            or '..' in name.split('/') or '\\' in name or ':' in name):
                        raise ValueError(f'Entree runtime refusee : {name}')
                    z.writestr(runtime.getinfo(name), runtime.read(name))
    print(f'Paquet candidat (non publie) : {output}')


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', required=True, type=Path)
    p.add_argument('--output', required=True, type=Path)
    p.add_argument('--runtime-archive', type=Path)
    args = p.parse_args()
    package(args.binary, args.output, args.runtime_archive)
