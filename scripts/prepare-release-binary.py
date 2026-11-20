#!/usr/bin/env python3
"""Remapper les diagnostics natifs puis contrôler l'identité du constructeur."""
import argparse
import io
from pathlib import Path
import re
import runpy

ROOT = Path(__file__).resolve().parents[1]
NATIVE_PREFIX = b'/home/' + b'runner/work/ort-artifacts/ort-artifacts/onnxruntime/'
PORTABLE_PREFIX = b'/build/agent/work/ort-artifacts/ort-artifacts/onnxruntime/'
MACOS_NATIVE_PREFIX = b'/Users/' + b'runner/work/ort-artifacts/ort-artifacts/onnxruntime/'
MACOS_PORTABLE_PREFIX = b'/build/runner/work/ort-artifacts/ort-artifacts/onnxruntime/'


def prepare(binary, output, path_policy=None):
    data = binary.read_bytes()
    # Ces noms de sources sont des littéraux de bibliothèques C/C++ déjà
    # compilées : --remap-path-prefix de Rust ne peut pas les transformer.
    # Ne toucher qu’aux préfixes connus de noms de fichiers diagnostics terminés
    # par NUL ; conserver exactement la taille et les offsets du binaire.
    assert len(NATIVE_PREFIX) == len(PORTABLE_PREFIX)
    assert len(MACOS_NATIVE_PREFIX) == len(MACOS_PORTABLE_PREFIX)
    paths = runpy.run_path(str(ROOT / 'scripts/release-paths.py'))
    origins = paths['load_policy'](path_policy) if path_policy is not None else paths['build_paths'](ROOT)
    mappings = [(NATIVE_PREFIX, PORTABLE_PREFIX), (MACOS_NATIVE_PREFIX, MACOS_PORTABLE_PREFIX)]
    for item in sorted(origins['remaps'], key=lambda item: len(item['from']), reverse=True):
        for source in paths['source_variants'](item['from']):
            separator = '\\' if '\\' in source else '/'
            prefix = (source.rstrip('/\\') + separator).encode()
            target = (item['to'] + '/').encode()
            if len(target) > len(prefix):
                if prefix in data:
                    raise ValueError('Racine native trop courte pour un remappage de taille constante')
                continue
            mappings.append((prefix, target.ljust(len(prefix), b'/')))
    if data.startswith(b'\x7fELF') and NATIVE_PREFIX in data:
        native = runpy.run_path(str(ROOT / 'scripts/prepare-onnx-release.py'))
        native['validate_diagnostics'](data)
    prepared = data
    count = 0
    for prefix, target in mappings:
        for part in prepared.split(prefix)[1:]:
            suffix, delimiter, _ = part.partition(b'\0')
            if not delimiter or not re.fullmatch(rb'[A-Za-z0-9_./+\\-]+\.(?:c|cc|cpp|mm|h|hpp|inc|rs)', suffix):
                raise ValueError('Préfixe natif hors nom de source connu terminé par NUL ; examen nécessaire')
        count += prepared.count(prefix)
        prepared = prepared.replace(prefix, target)
    policy = runpy.run_path(str(ROOT / 'scripts/release-licenses.py'))
    policy['check_binary_stream'](io.BytesIO(prepared), path_policy)
    with output.open('xb') as stream:
        stream.write(prepared)
    output.chmod(0o755)
    print(f'Binaire préparé : {count} chemins diagnostics natifs remappés ; {len(prepared)} octets ; {output}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--path-policy', type=Path, help='Racines et marqueurs du constructeur fournis par build-release.py')
    args = parser.parse_args()
    prepare(args.binary, args.output, args.path_policy)
