#!/usr/bin/env python3
"""Remapper les noms de sources ONNX précompilés avant l'assemblage CLI."""
import argparse
import io
from pathlib import Path
import re
import runpy

ROOT = Path(__file__).resolve().parents[1]
NATIVE_PREFIX = b'/home/runner/work/ort-artifacts/ort-artifacts/onnxruntime/'
PORTABLE_PREFIX = b'/build/agent/work/ort-artifacts/ort-artifacts/onnxruntime/'


def prepare(binary, output):
    data = binary.read_bytes()
    # Ces noms de sources sont des littéraux des bibliothèques C++ ONNX déjà
    # compilées : --remap-path-prefix de Rust ne peut pas les transformer.
    # Ne toucher qu'au préfixe connu de noms de fichiers diagnostics terminés
    # par NUL ; conserver exactement la taille et les offsets du binaire.
    assert len(NATIVE_PREFIX) == len(PORTABLE_PREFIX)
    count = data.count(NATIVE_PREFIX)
    for part in data.split(NATIVE_PREFIX)[1:]:
        suffix = part.split(b'\0', 1)[0]
        if not re.fullmatch(rb'[A-Za-z0-9_./+-]+\.(?:cc|cpp|h|inc)', suffix):
            raise ValueError('Préfixe ONNX hors nom de source connu ; examen nécessaire')
    prepared = data.replace(NATIVE_PREFIX, PORTABLE_PREFIX)
    policy = runpy.run_path(str(ROOT / 'scripts/release-licenses.py'))
    policy['check_binary_stream'](io.BytesIO(prepared))
    with output.open('xb') as stream:
        stream.write(prepared)
    output.chmod(0o755)
    print(f'Binaire préparé : {count} chemins diagnostics ONNX remappés ; {len(prepared)} octets ; {output}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    prepare(args.binary, args.output)
