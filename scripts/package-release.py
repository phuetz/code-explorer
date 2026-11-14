#!/usr/bin/env python3
"""Assemble une archive CLI Unix avec les licences, sans publication."""
import argparse
from pathlib import Path
import runpy
import tarfile

ROOT = Path(__file__).resolve().parents[1]


def package(binary, output):
    if not binary.is_file():
        raise ValueError(f'Exécutable absent : {binary}')
    policy = runpy.run_path(str(ROOT / 'scripts/release-licenses.py'))
    files = policy['legal_files']()
    # Mode exclusif : une archive existante n'est jamais écrasée.
    with output.open('xb') as stream:
        with tarfile.open(fileobj=stream, mode='w:gz') as archive:
            archive.add(binary, arcname='code-explorer')
            for name in files:
                archive.add(ROOT / name, arcname=name)
    print(f'Paquet candidat (non publié) : {output}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    package(args.binary, args.output)
