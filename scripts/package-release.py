#!/usr/bin/env python3
"""Assemble a CLI tar archive, including the product's legal notices."""
import argparse
from pathlib import Path
import tarfile

ROOT = Path(__file__).resolve().parents[1]


def portable_metadata(info):
    """Strip builder identities and set portable modes in distributed archives."""
    info.uid = info.gid = 0
    info.uname = info.gname = ''
    info.pax_headers = {}
    info.mode = 0o755 if info.name == 'code-explorer' else 0o644
    return info


def package(binary, output):
    if not binary.is_file():
        raise ValueError(f'Executable absent: {binary}')
    legal = ['LICENSE', 'THIRD-PARTY-NOTICES']
    for name in legal:
        if not (ROOT / name).is_file() or not (ROOT / name).stat().st_size:
            raise ValueError(f'Notice absent or empty: {name}')
    with output.open('xb') as stream:
        with tarfile.open(fileobj=stream, mode='w:gz', dereference=True) as archive:
            archive.add(binary, arcname='code-explorer', filter=portable_metadata)
            for name in legal:
                archive.add(ROOT / name, arcname=name, filter=portable_metadata)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    package(args.binary, args.output)
