#!/usr/bin/env python3
"""Construire la CLI release en remappant les racines entières du constructeur."""
import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def build(path_policy, target=None):
    paths = runpy.run_path(str(ROOT / 'scripts/release-paths.py'))
    policy = paths['build_paths'](ROOT)
    content = json.dumps(policy, ensure_ascii=False, indent=2) + '\n'
    path_policy.parent.mkdir(parents=True, exist_ok=True)
    if path_policy.exists():
        if path_policy.read_text(encoding='utf-8') != content:
            raise ValueError('Politique existante différente ; choisir un autre --path-policy')
    else:
        path_policy.write_text(content, encoding='utf-8')
    env = os.environ.copy()
    flags = (env['CARGO_ENCODED_RUSTFLAGS'].split('\x1f') if env.get('CARGO_ENCODED_RUSTFLAGS')
             else env.get('RUSTFLAGS', '').split())
    env['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join(flags + paths['rust_flags'](policy))
    command = ['cargo', 'build', '--locked', '--release', '-p', 'code-explorer-cli']
    if target:
        command += ['--target', target]
    print('Build release : racines complètes du dépôt, de Cargo, de Rustup et du HOME remappées.', flush=True)
    subprocess.run(command, cwd=ROOT, env=env, check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--path-policy', required=True, type=Path)
    parser.add_argument('--target')
    args = parser.parse_args()
    build(args.path_policy, args.target)
