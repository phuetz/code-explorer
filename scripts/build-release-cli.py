#!/usr/bin/env python3
"""Build the release CLI with Rust source paths remapped for distribution."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target')
    parser.add_argument('--offline', action='store_true')
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    env = os.environ.copy()
    sysroot = subprocess.check_output(['rustc', '--print', 'sysroot'], text=True, cwd=root).strip()
    def absolute_path(value):
        path = Path(value).expanduser()
        return path if path.is_absolute() else root / path

    cargo_home = absolute_path(env.get('CARGO_HOME', Path.home() / '.cargo'))
    target_dir = absolute_path(env.get('CARGO_TARGET_DIR', root / 'target'))
    prefixes = [
        (str(Path.home()), '/build/home'),
        (str(root), '/build/source'),
        (str(cargo_home), '/build/cargo'),
        (sysroot, '/build/toolchain'),
        (str(target_dir), '/build/target'),
        (tempfile.gettempdir(), '/build/temp'),
    ]
    if any('=' in source for source, _ in prefixes):
        raise ValueError('Cannot safely remap a path containing an equals sign')
    # Rust uses the last matching prefix. Broad prefixes precede specific ones.
    prefixes.sort(key=lambda item: len(item[0]))
    flags = env.get('CARGO_ENCODED_RUSTFLAGS', '').split('\x1f') if env.get('CARGO_ENCODED_RUSTFLAGS') else env.get('RUSTFLAGS', '').split()
    flags.extend(f'--remap-path-prefix={source}={replacement}' for source, replacement in prefixes if source)
    env['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join(flags)
    if os.name != 'nt':
        # Native C/C++ code can embed __FILE__ independently of rustc.
        shell_flags = env.get('CC_SHELL_ESCAPED_FLAGS', '').lower() not in ('', '0', 'false')
        native_maps = [f'-ffile-prefix-map={source}={replacement}' for source, replacement in prefixes if source]
        for variable in ('CFLAGS', 'CXXFLAGS'):
            current = env.get(variable, '')
            existing = shlex.split(current) if shell_flags else current.split()
            env[variable] = shlex.join(existing + native_maps)
        env['CC_SHELL_ESCAPED_FLAGS'] = '1'
    command = ['cargo', 'build', '--locked', '--release', '-p', 'code-explorer-cli']
    if args.target:
        command += ['--target', args.target]
    if args.offline:
        command.append('--offline')
    return subprocess.call(command, cwd=root, env=env)


if __name__ == '__main__':
    raise SystemExit(main())
