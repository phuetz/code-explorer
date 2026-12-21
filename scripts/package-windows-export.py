#!/usr/bin/env python3
"""Assemble a Windows export ZIP without publishing or installing anything.

Node.js >=20 is a prerequisite. An optional prepared runtime ZIP supplies
Playwright + Windows Chromium for an offline installation; otherwise the
included installer restores the explicit npm lock locally to the package.
"""
import argparse
import hashlib
from pathlib import Path
import runpy
import shutil
import zipfile

ROOT = Path(__file__).resolve().parents[1]
# Component of Windows 10 (1903 and later) and Windows 11, already present in System32.
# The ONNX build copies one next to the executable; its licence is Microsoft's own and
# the program never selects DirectML, so the archive leaves the system copy in charge.
SYSTEM_DLLS = {'directml.dll'}


def portable_member(name):
    member = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    member.create_system = 3
    mode = 0o755 if name == 'code-explorer.exe' or name.endswith(('.exe', '.cmd')) else 0o644
    member.external_attr = (0o100000 | mode) << 16
    member.compress_type = zipfile.ZIP_DEFLATED
    return member


def add_file(archive, path, name):
    with path.open('rb') as source, archive.open(portable_member(name), 'w') as destination:
        shutil.copyfileobj(source, destination)


def package(binary, output, runtime_archive=None, extra_licenses=None, path_policy=None):
    if not binary.is_file():
        raise ValueError(f"Executable absent : {binary}")
    policy = runpy.run_path(str(ROOT / 'scripts/release-licenses.py'))
    policy['check_binary'](binary, path_policy)
    legal = policy['legal_files']()
    dlls = sorted(dll for dll in binary.parent.glob('*.dll') if dll.name.lower() not in SYSTEM_DLLS)
    payloads = {}
    for dll in dlls:
        with dll.open('rb') as stream:
            payloads[dll.name] = hashlib.file_digest(stream, 'sha256').hexdigest()
    if runtime_archive:
        with zipfile.ZipFile(runtime_archive) as runtime:
            names = runtime.namelist()
            if 'export-runtime/node_modules/playwright/package.json' not in names:
                raise ValueError('Runtime incomplet : Playwright absent')
            if len(set(names)) != len(names):
                raise ValueError('Entrees runtime dupliquees')
            for name in names:
                if (not name.startswith(('export-runtime/node_modules/', 'export-runtime/browsers/'))
                        or '..' in name.split('/') or '\\' in name or ':' in name):
                    raise ValueError(f'Entree runtime refusee : {name}')
                if not name.endswith('/'):
                    with runtime.open(name) as stream:
                        payloads[name] = hashlib.file_digest(stream, 'sha256').hexdigest()
    # Valider avant de créer le ZIP, pour ne pas laisser de paquet incomplet.
    extra = policy['extra_legal'](payloads, extra_licenses)
    with zipfile.ZipFile(output, 'x', compression=zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        add_file(z, binary, 'code-explorer.exe')
        add_file(z, ROOT / 'README-RELEASE.md', 'README.md')
        for name in legal:
            add_file(z, ROOT / name, name)
        for dll in dlls:
            add_file(z, dll, dll.name)
        for name, content in extra.items():
            z.writestr(portable_member(name), content)
        for name in ['package.json', 'package-lock.json', 'check.cjs']:
            add_file(z, ROOT / 'export-runtime' / name, f'export-runtime/{name}')
        add_file(z, ROOT / 'crates/code-explorer-output/src/browser-runtime.cjs', 'export-runtime/browser-runtime.cjs')
        add_file(z, ROOT / 'scripts/install-export.cmd', 'install-export.cmd')
        add_file(z, ROOT / 'docs/windows-export.md', 'README-EXPORT.md')
        if runtime_archive:
            with zipfile.ZipFile(runtime_archive) as runtime:
                for name in sorted(runtime.namelist()):
                    if not name.endswith('/'):
                        with runtime.open(name) as source, z.open(portable_member(name), 'w') as destination:
                            shutil.copyfileobj(source, destination)
    print(f'Paquet candidat (non publie) : {output}')


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', required=True, type=Path)
    p.add_argument('--output', required=True, type=Path)
    p.add_argument('--runtime-archive', type=Path)
    p.add_argument('--extra-licenses', type=Path,
                   help='Inventaire et notices de chaque DLL et fichier du runtime optionnel')
    p.add_argument('--path-policy', type=Path, help='Racines et marqueurs du constructeur, notamment pour un binaire reçu')
    args = p.parse_args()
    package(args.binary, args.output, args.runtime_archive, args.extra_licenses, args.path_policy)
