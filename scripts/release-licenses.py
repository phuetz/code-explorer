#!/usr/bin/env python3
"""Inventaire CLI reproductible : Cargo verrouillé + paquets npm vérifiés.

--generate reconstruit les notices (réseau pour les licences amont manquantes).
--check contrôle hors ligne les entrées, les choix et tous les textes conservés.
Aucun compilateur, gestionnaire de licences ou module Python tiers requis.
"""
import argparse
import base64
import hashlib
import io
import json
import lzma
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
TARGETS = ['x86_64-unknown-linux-gnu', 'x86_64-pc-windows-msvc', 'aarch64-apple-darwin']
ALLOWED = ['MIT', 'Apache-2.0', 'BSD-3-Clause', 'BSD-2-Clause', 'ISC', '0BSD',
           'Zlib', 'Unicode-3.0', 'CC0-1.0', 'Unlicense', 'BSL-1.0',
           'CDLA-Permissive-2.0', 'MPL-2.0', 'EPL-2.0']
LICENSE_NAME = re.compile(
    r'^(?!.*\.(?:[cm]?js|[jt]sx?|py|rs|c|cpp|h|hpp|java|go)$)'
    r'(?:(?:licen[cs]es?|copying|notices?|copyright|unlicense)(?:[._-]|$)'
    r'|(?:third[._ -]?party|3rd[._ -]?party)(?:[._ -]?(?:licen[cs]es?|notices?))?(?:[._-]|$))', re.I)
PRIMARY_LICENSE_NAME = re.compile(r'^(?:licen[cs]es?|copying|unlicense)(?:[._-]|$)', re.I)
INVENTORY = 'licenses/inventory.json'
NOTICES = 'THIRD-PARTY-NOTICES'


def digest(path):
    # Les entrées sont des textes : git peut les extraire en CRLF sur Windows.
    # Les empreintes de payloads natifs/npm, elles, portent sur les octets bruts.
    return hashlib.sha256(path.read_bytes().replace(b'\r\n', b'\n')).hexdigest()


def cargo_legal_files(base, license_file=None):
    """Conserver les sous-notices sans les confondre avec la licence du paquet."""
    paths = {path for path in base.rglob('*') if path.is_file() and LICENSE_NAME.match(path.name)}
    primary = any(path.parent == base and PRIMARY_LICENSE_NAME.match(path.name) for path in paths)
    if license_file:
        explicit = Path(license_file)
        explicit = explicit if explicit.is_absolute() else base / explicit
        if not explicit.is_file() or not explicit.resolve().is_relative_to(base.resolve()):
            raise ValueError('license_file absent ou hors du paquet Cargo')
        paths.add(explicit)
        primary = True
    return sorted(paths), primary


def upstream_license_urls(repository, vcs):
    """Chercher à la révision publiée, du sous-dossier VCS jusqu'à la racine."""
    repo = (repository or '').removesuffix('.git')
    revision = vcs.get('git', {}).get('sha1', '')
    folder = PurePosixPath(vcs.get('path_in_vcs', ''))
    if (not repo.startswith('https://github.com/') or not re.fullmatch(r'[0-9a-f]{40}', revision)
            or folder.is_absolute() or '..' in folder.parts):
        raise ValueError('Licence primaire manquante : source amont non épinglée ou non prise en charge')
    prefix = repo.replace('https://github.com/', 'https://raw.githubusercontent.com/') + '/' + revision
    for directory in [folder, *folder.parents]:
        path = '' if directory == PurePosixPath('.') else directory.as_posix() + '/'
        for filename in ['LICENSE', 'LICENSE-MIT', 'LICENSE.md', 'LICENCE', 'LICENCE.md', 'COPYING', 'UNLICENSE']:
            yield prefix + '/' + path + filename


def npm_legal_members(archive, package_root):
    root = PurePosixPath(package_root)
    members = [member for member in sorted(archive.getmembers(), key=lambda m: m.name)
               if member.isfile() and LICENSE_NAME.match(PurePosixPath(member.name).name)]
    primary = any(PurePosixPath(member.name).parent == root and
                  PRIMARY_LICENSE_NAME.match(PurePosixPath(member.name).name) for member in members)
    return members, primary


def choose(expression):
    """Petit parseur SPDX strict : OR choisit, AND conserve toutes les obligations.

    Les anciens manifestes Cargo emploient aussi / pour OR. Aucune exception
    ni licence inconnue, GPL ou LGPL n'est acceptée implicitement.
    """
    if not isinstance(expression, str) or not expression.strip():
        raise ValueError('Déclaration de licence absente')
    expression = expression.replace('/', ' OR ')
    tokens = re.findall(r'[A-Za-z0-9.+-]+|[()]|\S', expression)
    position = 0

    def atom():
        nonlocal position
        if position >= len(tokens):
            raise ValueError('Expression de licence incomplète')
        value = tokens[position]
        position += 1
        if value == '(':
            result = either()
            if position >= len(tokens) or tokens[position] != ')':
                raise ValueError('Parenthèse de licence absente')
            position += 1
            return result
        if value in ['AND', 'OR', 'WITH', ')']:
            raise ValueError(f'Expression de licence invalide : {expression}')
        if position < len(tokens) and tokens[position] == 'WITH':
            position += 1
            if position >= len(tokens):
                raise ValueError('Exception de licence absente')
            value += ' WITH ' + tokens[position]
            position += 1
        return [value] if value in ALLOWED else None

    def both():
        nonlocal position
        result = atom()
        while position < len(tokens) and tokens[position] == 'AND':
            position += 1
            other = atom()
            result = list(dict.fromkeys(result + other)) if result is not None and other is not None else None
        return result

    def either():
        nonlocal position
        result = both()
        while position < len(tokens) and tokens[position] == 'OR':
            position += 1
            other = both()
            if result is None or (other is not None and score(other) < score(result)):
                result = other
        return result

    def score(licenses):
        return (sum(ALLOWED.index(license) for license in licenses), len(licenses))

    result = either()
    if position != len(tokens) or result is None:
        raise ValueError(f'Licence à examiner, aucune sélection autorisée : {expression}')
    return ' AND '.join(result)


def input_paths():
    return sorted(set(['Cargo.toml', 'Cargo.lock', 'LICENSE', 'chat-ui/LICENSE',
                       '.github/workflows/release.yml', 'scripts/release-licenses.py',
                       'scripts/package-release.py', 'scripts/package-windows-export.py',
                       'docs/RELEASE-LICENSES.md', '.cargo/config.toml',
                       'scripts/prepare-release-binary.py',
                       'crates/code-explorer-output/build.rs',
                       'crates/code-explorer-output/assets/mermaid/package.json',
                       'crates/code-explorer-output/assets/mermaid/LICENSE',
                       'crates/code-explorer-output/assets/mermaid/dist/mermaid.min.js',
                       'crates/code-explorer-desktop/ui/package-lock.json',
                       'export-runtime/package-lock.json'] +
                      [path.relative_to(ROOT).as_posix() for path in (ROOT / 'crates').glob('*/Cargo.toml')]))


def check():
    inventory = json.loads((ROOT / INVENTORY).read_text(encoding='utf-8'))
    if inventory['schema'] != 1 or inventory['targets'] != TARGETS:
        raise ValueError('Schéma ou cibles de l’inventaire invalides')
    if sorted(inventory['inputs']) != input_paths():
        raise ValueError('Liste des entrées de licence périmée')
    for name, expected in inventory['inputs'].items():
        if digest(ROOT / name) != expected:
            raise ValueError(f'Inventaire de licences périmé : {name}')
    if digest(ROOT / NOTICES) != inventory['notices_sha256']:
        raise ValueError(f'{NOTICES} incomplet ou modifié ; régénérer l’inventaire')
    notices = (ROOT / NOTICES).read_text(encoding='utf-8')
    for component in inventory['components']:
        if choose(component['license']) != component['selected']:
            raise ValueError(f'Sélection de licence invalide : {component["name"]}')
        if not component['documents']:
            raise ValueError(f'Notice absente : {component["name"]}')
        for document in component['documents']:
            if f'TEXT {document["sha256"]}\n' not in notices:
                raise ValueError(f'Texte de licence absent : {component["name"]}')
    reserves = sum(bool(c.get('review_required')) for c in inventory['components'])
    print(f'Inventaire cohérent : {len(inventory["components"])} composants ; 3 cibles ; entrées et notices SHA-256 identiques ; {reserves} réserves à relire')
    return inventory


def legal_files():
    check()
    return ['LICENSE', NOTICES, INVENTORY, 'docs/RELEASE-LICENSES.md']


def check_binary(binary):
    """Refuser les chemins personnels, même à cheval sur deux blocs de lecture."""
    with binary.open('rb') as stream:
        check_binary_stream(stream)


def check_binary_stream(stream):
    pattern = re.compile(rb'/home/|c:[/\\]+users[/\\]+', re.I)
    tail = b''
    while chunk := stream.read(1 << 20):
        data = tail + chunk
        if pattern.search(data):
            raise ValueError('Chemin personnel dans le binaire ; reconstruire avec le remappage release')
        tail = data[-32:]


def extra_legal(payloads, manifest=None):
    """Les DLL et runtimes ajoutés exigent un inventaire exhaustif du préparateur.

    Les empreintes lient les déclarations et notices aux octets empaquetés.
    Une LGPL n'est acceptée que pour un fichier séparé DLL/SO/EXE, déclaré comme
    tel par le préparateur. Ce contrôle ne remplace pas sa revue de la licence.
    """
    if not payloads and manifest is None:
        return {}
    if manifest is None:
        raise ValueError('Payload supplémentaire sans inventaire de licences/notice ; fournir --extra-licenses')
    inventory = json.loads(Path(manifest).read_text(encoding='utf-8'))
    if inventory.get('schema') != 1 or set(inventory.get('files', {})) != set(payloads):
        raise ValueError('Inventaire de licences supplémentaires incomplet ou excédentaire')
    parts = ['THIRD-PARTY-NOTICES — additional payload\n\n']
    for path, sha256 in sorted(payloads.items()):
        record = inventory['files'][path]
        if sha256 != record.get('sha256'):
            raise ValueError(f'Empreinte différente de l’inventaire : {path}')
        license = record.get('license')
        if license in ['LGPL-2.1-only', 'LGPL-2.1-or-later', 'LGPL-3.0-only', 'LGPL-3.0-or-later']:
            if not record.get('separate_library') or Path(path).suffix.lower() not in ['.dll', '.so', '.dylib', '.exe']:
                raise ValueError(f'LGPL sans bibliothèque séparée documentée : {path}')
            selected = license
        else:
            selected = choose(license)
        notice = record.get('notice', '').strip()
        if not notice:
            raise ValueError(f'Notice supplémentaire absente : {path}')
        parts.append(f'{path}\nDeclared: {license}\nSelected: {selected}\n{notice}\n\n')
    return {'licenses/extra-inventory.json': (json.dumps(inventory, ensure_ascii=False, indent=2) + '\n').encode(),
            'THIRD-PARTY-NOTICES-EXTRAS': ''.join(parts).encode()}


def run(*arguments):
    return subprocess.check_output(arguments, cwd=ROOT, text=True)


def download(url, cache):
    key = hashlib.sha256(url.encode()).hexdigest()
    path = cache / key
    if not path.exists():
        request = urllib.request.Request(url, headers={'User-Agent': 'Code-Explorer-license-inventory/1'})
        with urllib.request.urlopen(request, timeout=60) as response:
            data = response.read()
        path.write_bytes(data)
    return path.read_bytes()


def generate(cache):
    import tomllib

    cache.mkdir(parents=True, exist_ok=True)
    components, texts = [], {}

    def document(content, source):
        decoded = content.decode('utf-8-sig').replace('\r\n', '\n')
        text = '\n'.join(line.rstrip() for line in decoded.split('\n')).strip() + '\n'
        key = hashlib.sha256(text.encode()).hexdigest()
        texts[key] = text
        return {'source': source, 'sha256': key}

    metadata = json.loads(run('cargo', 'metadata', '--locked', '--offline', '--format-version', '1'))
    packages = {(p['name'], p['version']): p for p in metadata['packages']}
    checksums = {(p['name'], p['version']): p.get('checksum') for p in
                 tomllib.loads((ROOT / 'Cargo.lock').read_text(encoding='utf-8'))['package']}
    selected = {}
    for target in TARGETS:
        tree = run('cargo', 'tree', '--locked', '--offline', '-p', 'code-explorer-cli',
                   '--target', target, '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}')
        for name, version in re.findall(r'^([\w-]+) v([^\s]+)', tree, re.M):
            if packages[(name, version)]['source']:
                selected.setdefault((name, version), []).append(target)
    for (name, version), targets in sorted(selected.items()):
        package = packages[(name, version)]
        base = Path(package['manifest_path']).parent
        vcs_path = base / '.cargo_vcs_info.json'
        vcs = json.loads(vcs_path.read_text(encoding='utf-8')) if vcs_path.exists() else {}
        expression = package['license']
        paths, primary_license = cargo_legal_files(base, package.get('license_file'))
        documents = [document(path.read_bytes(), f'crate:{name}@{version}/{path.relative_to(base).as_posix()}')
                     for path in paths]
        recovered_license = not primary_license
        if recovered_license:
            # Certaines grammaires tree-sitter omettent LICENSE dans leur .crate.
            # La révision est celle enregistrée par cargo package, jamais HEAD.
            for url in upstream_license_urls(package['repository'], vcs):
                try:
                    documents.append(document(download(url, cache), url))
                    primary_license = True
                    break
                except urllib.error.HTTPError as error:
                    if error.code != 404:
                        raise
            if not primary_license:
                raise ValueError(f'Aucune licence primaire amont trouvée : {name}@{version}')
        components.append({'ecosystem': 'cargo', 'name': name, 'version': version,
                           'license': expression, 'selected': choose(expression),
                           'targets': sorted(set(targets)),
                           'source': f'https://crates.io/api/v1/crates/{name}/{version}/download',
                           'crate_sha256': checksums[(name, version)],
                           'source_revision': vcs.get('git', {}).get('sha1'),
                           'source_dirty': vcs.get('git', {}).get('dirty', False),
                           'repository': package['repository'], 'documents': documents})
        if recovered_license and vcs.get('git', {}).get('dirty'):
            components[-1]['review_required'] = 'Le paquet amont indique une source Git dirty ; vérifier la correspondance du texte de licence récupéré à sa révision déclarée.'

    # ort-sys télécharge une archive native distincte du paquet Cargo.
    # Les trois archives CPU sont identifiées et vérifiées sans les exécuter.
    ort = Path(packages[('ort-sys', '2.0.0-rc.12')]['manifest_path']).parent
    native_documents = []
    for filename in ['LICENSE', 'ThirdPartyNotices.txt']:
        url = f'https://raw.githubusercontent.com/microsoft/onnxruntime/v1.24.2/{filename}'
        native_documents.append(document(download(url, cache), url))
    for line in (ort / 'build/download/dist.txt').read_text(encoding='utf-8').splitlines():
        feature, target, url, expected = line.split('\t')
        if feature != 'none' or target not in TARGETS:
            continue
        payload = download(url, cache)
        if hashlib.sha256(payload).hexdigest() != expected:
            raise ValueError(f'Intégrité ONNX Runtime invalide : {target}')
        unpacked = lzma.decompress(payload, format=lzma.FORMAT_RAW,
                                   filters=[{'id': lzma.FILTER_LZMA2, 'dict_size': 1 << 26}])
        with tarfile.open(fileobj=io.BytesIO(unpacked)) as archive:
            members = [{'path': m.name, 'sha256': hashlib.sha256(archive.extractfile(m).read()).hexdigest()}
                       for m in archive.getmembers() if m.isfile()]
        components.append({'ecosystem': 'native', 'name': 'onnxruntime-prebuilt', 'version': '1.24.2',
                           'license': 'MIT', 'selected': 'MIT', 'targets': [target],
                           'source': url, 'sha256': expected, 'members': members,
                           'documents': native_documents,
                           'review_required': 'La notice Microsoft couvre plusieurs variantes ; confronter les composants natifs effectivement liés à la recette native. La sélection MIT concerne ONNX Runtime lui-même.'})

    lock_path = 'crates/code-explorer-desktop/ui/package-lock.json'
    lock = json.loads((ROOT / lock_path).read_text(encoding='utf-8'))['packages']

    def closure(packages, start):
        seen = set()
        pending = list(start)
        while pending:
            path = pending.pop()
            if path in seen:
                continue
            seen.add(path)
            package = packages[path]
            for name in {**package.get('dependencies', {}), **package.get('optionalDependencies', {})}:
                parent = path
                while True:
                    candidate = f'{parent}/node_modules/{name}' if parent else f'node_modules/{name}'
                    if candidate in packages:
                        pending.append(candidate)
                        break
                    if not parent:
                        raise ValueError(f'Dépendance npm introuvable : {name}')
                    parent = parent.rpartition('/node_modules/')[0] if '/node_modules/' in parent else ''
        return seen

    npm_sets = [(lock_path, lock, closure(lock, ['node_modules/mermaid']), 'mermaid-bundle')]
    runtime_path = 'export-runtime/package-lock.json'
    runtime = json.loads((ROOT / runtime_path).read_text(encoding='utf-8'))['packages']
    npm_sets.append((runtime_path, runtime, closure(runtime, ['node_modules/playwright']), 'export-runtime-npm'))
    for source_lock, packages, paths, scope in npm_sets:
        for path in sorted(paths):
            package = packages[path]
            name = path.split('node_modules/')[-1]
            version = package['version']
            url = package['resolved']
            payload = download(url, cache)
            algorithm, expected = package['integrity'].split('-', 1)
            actual = base64.b64encode(hashlib.new(algorithm, payload).digest()).decode()
            if actual != expected:
                raise ValueError(f'Intégrité npm invalide : {name}@{version}')
            documents = []
            with tarfile.open(fileobj=io.BytesIO(payload), mode='r:gz') as archive:
                manifests = [m for m in archive.getmembers() if m.isfile() and
                             m.name.endswith('/package.json') and m.name.count('/') == 1]
                if len(manifests) != 1:
                    raise ValueError(f'Manifeste npm ambigu : {name}@{version}')
                manifest = json.load(archive.extractfile(manifests[0]))
                members, primary_license = npm_legal_members(archive, PurePosixPath(manifests[0].name).parent)
                for member in members:
                    documents.append(document(archive.extractfile(member).read(), f'{url}#{member.name}'))
            if not primary_license:
                raise ValueError(f'Licence primaire npm absente à la racine : {name}@{version}')
            expression = package.get('license', manifest.get('license'))
            if not expression and manifest.get('licenses'):
                expression = ' OR '.join(item['type'] for item in manifest['licenses'])
            # Le manifeste khroma omet ce champ ; package/license dit MIT.
            if not expression and (name, version) == ('khroma', '2.1.0'):
                if not any(texts[d['sha256']].startswith('The MIT License (MIT)') for d in documents):
                    raise ValueError('Texte MIT de khroma modifié')
                expression = 'MIT'
            if not expression:
                raise ValueError(f'Déclaration de licence npm absente : {name}@{version}')
            components.append({'ecosystem': 'npm', 'name': name, 'version': version,
                               'license': expression, 'selected': choose(expression),
                               'scope': scope, 'lock': source_lock, 'lock_path': path,
                               'source': url, 'integrity': package['integrity'], 'documents': documents})

    # Les commentaires de licence du bundle restent eux aussi conservés en entier.
    bundle = ROOT / 'crates/code-explorer-output/assets/mermaid/dist/mermaid.min.js'
    bundled = re.search(r'/\*! Bundled license information:[\s\S]*?\*/', bundle.read_text(encoding='utf-8'))
    if not bundled:
        raise ValueError('Commentaires de licence du bundle Mermaid absents')
    extra = document(bundled.group().encode(), bundle.relative_to(ROOT).as_posix())
    for component in components:
        if component['ecosystem'] == 'npm' and component['name'] == 'mermaid':
            component['documents'].append(extra)

    parts = ['THIRD-PARTY-NOTICES — Code Explorer CLI\n',
             'Generated by scripts/release-licenses.py; see licenses/inventory.json and docs/RELEASE-LICENSES.md.\n',
             'These third-party components retain their own licenses; the root BUSL-1.1 does not replace them.\n',
             'Cargo: union of normal/build closures for the three release targets, including build tools conservatively.\n',
             'Mermaid: conservative locked runtime closure, including dependencies possibly eliminated by bundling.\n',
             'Playwright npm: restored by the Windows installer; browser binaries and arbitrary DLLs are NOT covered.\n\n']
    for component in components:
        parts.append(f'{component["ecosystem"]}: {component["name"]}@{component["version"]}\n')
        parts.append(f'Declared: {component["license"]}\nSelected: {component["selected"]}\nSource: {component["source"]}\n')
        for doc in component['documents']:
            parts.append(f'  TEXT {doc["sha256"]} — {doc["source"]}\n')
        parts.append('\n')
    for key, text in sorted(texts.items()):
        parts.append(f'===== TEXT {key}\n{text}\n')
    (ROOT / NOTICES).write_text(''.join(parts).rstrip() + '\n', encoding='utf-8', newline='\n')
    inventory = {'schema': 1, 'targets': TARGETS,
                 'inputs': {name: digest(ROOT / name) for name in input_paths()},
                 'notices_sha256': digest(ROOT / NOTICES), 'components': components}
    (ROOT / INVENTORY).parent.mkdir(exist_ok=True)
    (ROOT / INVENTORY).write_text(json.dumps(inventory, ensure_ascii=False, indent=2) + '\n', encoding='utf-8', newline='\n')
    check()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--check', action='store_true')
    action.add_argument('--generate', action='store_true')
    parser.add_argument('--cache', type=Path, default=ROOT / '_qa/license-cache')
    args = parser.parse_args()
    try:
        generate(args.cache) if args.generate else check()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
