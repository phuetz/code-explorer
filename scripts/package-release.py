#!/usr/bin/env python3
"""Assemble une archive CLI Unix avec les licences, sans publication."""
import argparse
import gzip
from pathlib import Path
import runpy
import tarfile

ROOT = Path(__file__).resolve().parents[1]


def portable_metadata(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ''
    member.mode = 0o755 if member.name == 'code-explorer' else 0o644
    member.mtime = 0
    member.pax_headers = {}
    return member


def package(binary, output, path_policy=None):
    if not binary.is_file():
        raise ValueError(f'Exécutable absent : {binary}')
    policy = runpy.run_path(str(ROOT / 'scripts/release-licenses.py'))
    policy['check_binary'](binary, path_policy)
    files = policy['legal_files']()
    # Mode exclusif : une archive existante n'est jamais écrasée.
    with output.open('xb') as stream:
        with gzip.GzipFile(fileobj=stream, mode='wb', filename='', mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode='w', dereference=True) as archive:
                archive.add(binary, arcname='code-explorer', filter=portable_metadata)
                archive.add(ROOT / 'README-RELEASE.md', arcname='README.md', filter=portable_metadata)
                for name in files:
                    archive.add(ROOT / name, arcname=name, filter=portable_metadata)
    print(f'Paquet candidat (non publié) : {output}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--path-policy', type=Path, help='Racines et marqueurs du constructeur, notamment pour un binaire reçu')
    args = parser.parse_args()
    package(args.binary, args.output, args.path_policy)
