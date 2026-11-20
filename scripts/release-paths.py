#!/usr/bin/env python3
"""Racines complètes de compilation et marqueurs privés du constructeur."""
import getpass
import json
import os
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DESTINATIONS = {'/src/project', '/cargo', '/rust', '/user'}
GENERIC_NAMES = {'root', 'runner', 'runneradmin', 'build', 'user', 'admin',
                 'administrator', 'default', 'public', 'project', 'src', 'repo', 'code-explorer'}


def source_variants(source):
    variants = {source, source.replace('\\', '/')}
    if re.match(r'^[A-Za-z]:[/\\]', source):
        variants.add(source.replace('/', '\\'))
        variants |= {value[0].swapcase() + value[1:] for value in list(variants)}
    return sorted(variants)


def build_paths(root=ROOT, environ=None, username=None):
    env = os.environ if environ is None else environ
    home = Path(env.get('USERPROFILE' if os.name == 'nt' else 'HOME', str(Path.home())))
    roots = [(Path(root), '/src/project'),
             (Path(env.get('CARGO_HOME', home / '.cargo')), '/cargo'),
             (Path(env.get('RUSTUP_HOME', home / '.rustup')), '/rust'), (home, '/user')]
    mappings = {}
    for path, destination in reversed(roots):
        for source in {str(path.absolute()), str(path.resolve())}:
            if len(source.rstrip('/\\')) > 1:
                mappings[source.rstrip('/\\')] = destination
    # Les racines les plus spécifiques gagnent dans rustc (dernière règle).
    remaps = [{'from': source, 'to': target} for source, target in
              sorted(mappings.items(), key=lambda item: (len(item[0]), item[0]))]
    names = {username if username is not None else getpass.getuser(), Path(root).name}
    markers = sorted(name for name in names if len(name) >= 3 and name.casefold() not in GENERIC_NAMES)
    filename = env.get('CODE_EXPLORER_PRIVATE_MARKERS_FILE')
    if filename:
        extra = json.loads(Path(filename).read_text(encoding='utf-8'))
        if not isinstance(extra, list) or any(not isinstance(value, str) or not value.strip() for value in extra):
            raise ValueError('Marqueurs personnels : liste de chaînes non vides exigée')
        markers = sorted(set(markers + extra))
    return {'schema': 1, 'remaps': remaps, 'markers': markers}


def load_policy(filename):
    policy = json.loads(Path(filename).read_text(encoding='utf-8'))
    if (policy.get('schema') != 1 or not isinstance(policy.get('remaps'), list) or not policy['remaps']
            or not isinstance(policy.get('markers'), list)):
        raise ValueError('Politique de chemins de compilation invalide')
    for item in policy['remaps']:
        source = item.get('from', '')
        if (not isinstance(source, str) or len(source.rstrip('/\\')) < 2
                or not (source.startswith('/') or re.match(r'^[A-Za-z]:[/\\]', source))
                or item.get('to') not in DESTINATIONS):
            raise ValueError('Remappage de racine invalide')
    if any(not isinstance(value, str) or not value.strip() for value in policy['markers']):
        raise ValueError('Marqueur personnel invalide')
    return policy


def rust_flags(policy):
    return [f'--remap-path-prefix={source}={item["to"]}'
            for item in policy['remaps'] for source in source_variants(item['from'])]


def guard_patterns(policy):
    markers = [item['from'].replace('\\', '/').lower().encode() for item in policy['remaps']]
    markers += [value.replace('\\', '/').lower().encode() for value in policy['markers']]
    identities = re.compile(rb'(?<![a-z0-9])(?:' + b'|'.join(re.escape(value) for value in markers) + rb')(?![a-z0-9])')
    # /api/users/:id est une route publique, pas une racine de profils macOS.
    paths = re.compile(rb'/home/' rb'|(?<![a-z0-9_./])/(?:users|data)/|[a-z]:/+users/', re.I)
    return paths, identities, max(32, *(len(value) + 2 for value in markers))
