#!/usr/bin/env python3
"""Build the release CLI with Rust source paths remapped for distribution."""
import argparse
import os
from pathlib import Path
import runpy
import shlex
import subprocess
import tempfile


def configure_native(env, prefixes, target):
    # Native C/C++ dependencies can embed paths independently of rustc.
    target = target or env.get('CARGO_BUILD_TARGET', '')
    msvc = target.endswith('-msvc') or (os.name == 'nt' and not target)
    if msvc:
        native_maps = ['/Brepro'] + [f'/d1trimfile:{source}' for source, _ in prefixes if source]
    else:
        native_maps = [f'-ffile-prefix-map={source}={replacement}' for source, replacement in prefixes if source]
    shell_flags = env.get('CC_SHELL_ESCAPED_FLAGS', '').lower() not in ('', '0', 'false')
    for variable in ('CFLAGS', 'CXXFLAGS'):
        current = env.get(variable, '')
        existing = shlex.split(current) if shell_flags else current.split()
        env[variable] = shlex.join(existing + native_maps)
    env['CC_SHELL_ESCAPED_FLAGS'] = '1'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target')
    parser.add_argument('--offline', action='store_true')
    args = parser.parse_args()
    root = Path(os.path.abspath(__file__)).parent.parent
    env = os.environ.copy()
    sysroot = subprocess.check_output(['rustc', '--print', 'sysroot'], text=True, cwd=root).strip()
    def absolute_path(value):
        path = Path(value).expanduser()
        return path if path.is_absolute() else root / path

    cargo_home = absolute_path(env.get('CARGO_HOME', Path.home() / '.cargo'))
    target_dir = absolute_path(env.get('CARGO_TARGET_DIR', root / 'target'))
    prefixes = []
    def add_path(path, label):
        path = absolute_path(path)
        for candidate in (path, path.resolve()):
            pair = (str(candidate), label)
            if pair not in prefixes:
                prefixes.append(pair)

    add_path(Path.home(), '/build/home')
    add_path(root, '/build/source')
    add_path(cargo_home, '/build/cargo')
    add_path(cargo_home / 'registry', '/build/cargo/registry')
    add_path(cargo_home / 'git', '/build/cargo/git')
    add_path(sysroot, '/build/toolchain')
    add_path(target_dir, '/build/target')
    add_path(tempfile.gettempdir(), '/build/temp')
    if any('=' in source for source, _ in prefixes):
        raise ValueError('Cannot safely remap a path containing an equals sign')
    # Rust uses the last matching prefix. Broad prefixes precede specific ones.
    prefixes.sort(key=lambda item: len(item[0]))
    flags = env.get('CARGO_ENCODED_RUSTFLAGS', '').split('\x1f') if env.get('CARGO_ENCODED_RUSTFLAGS') else env.get('RUSTFLAGS', '').split()
    flags.extend(f'--remap-path-prefix={source}={replacement}' for source, replacement in prefixes if source)
    env['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join(flags)
    configure_native(env, prefixes, args.target)
    if os.name == 'nt':
        builder = runpy.run_path(str(root / 'scripts/build-release.py'))
        builder['prepare_cargo_directories'](args.target)
    command = ['cargo', 'build', '--locked', '--release', '-p', 'code-explorer-cli']
    if args.target:
        command += ['--target', args.target]
    if args.offline:
        command.append('--offline')
    return subprocess.call(command, cwd=root, env=env)


if __name__ == '__main__':
    raise SystemExit(main())
