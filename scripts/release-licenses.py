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
import urllib.parse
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
CARGO_EXCLUDED = 'licenses/cargo-excluded.json'


def digest(path):
    # Les entrées sont des textes : git peut les extraire en CRLF sur Windows.
    # Les empreintes de payloads natifs/npm, elles, portent sur les octets bruts.
    return hashlib.sha256(path.read_bytes().replace(b'\r\n', b'\n')).hexdigest()


def license_text(content):
    decoded = content.decode('utf-8-sig').replace('\r\n', '\n')
    return '\n'.join(line.rstrip() for line in decoded.split('\n')).strip() + '\n'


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


def vendored_grammars():
    grammars = {}
    for manifest in sorted((ROOT / 'vendor').glob('tree-sitter-*/Cargo.toml')):
        documents, primary = cargo_legal_files(manifest.parent)
        if not primary:
            raise ValueError(f'Licence primaire absente : {manifest.relative_to(ROOT)}')
        grammars[manifest] = documents
    return grammars


def vendored_components(document):
    import tomllib

    components = []
    for manifest, documents in vendored_grammars().items():
        package = tomllib.loads(manifest.read_text(encoding='utf-8'))['package']
        expression = package['license']
        components.append({'ecosystem': 'vendored', 'name': package['name'],
                           'version': package['version'], 'license': expression,
                           'selected': choose(expression), 'targets': TARGETS,
                           'manifest': manifest.relative_to(ROOT).as_posix(),
                           'source': manifest.with_name('PROVENANCE.md').relative_to(ROOT).as_posix(),
                           'repository': package['repository'],
                           'documents': [document(path.read_bytes(), path.relative_to(ROOT).as_posix())
                                         for path in documents]})
    return components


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
    vendor_inputs = [path.relative_to(ROOT).as_posix()
                     for manifest, documents in vendored_grammars().items()
                     for path in [manifest, manifest.with_name('PROVENANCE.md'), *documents]]
    return sorted(set(['Cargo.toml', 'Cargo.lock', 'LICENSE', 'chat-ui/LICENSE',
                       '.github/workflows/release.yml', 'scripts/release-licenses.py',
                       'scripts/package-release.py', 'scripts/package-windows-export.py',
                       'docs/RELEASE-LICENSES.md', '.cargo/config.toml', CARGO_EXCLUDED,
                       'scripts/prepare-release-binary.py', 'scripts/prepare-onnx-release.py',
                       'scripts/build-release-cli.py',
                       'scripts/build-release.py', 'scripts/release-paths.py',
                       'crates/code-explorer-output/build.rs',
                       'crates/code-explorer-output/assets/mermaid/package.json',
                       'crates/code-explorer-output/assets/mermaid/LICENSE',
                       'crates/code-explorer-output/assets/mermaid/dist/mermaid.min.js',
                       'crates/code-explorer-desktop/ui/package-lock.json',
                       'export-runtime/package-lock.json'] +
                      [path.relative_to(ROOT).as_posix() for path in (ROOT / 'crates').glob('*/Cargo.toml')] +
                      vendor_inputs))


def cargo_lock_packages():
    """Lire les identités du Cargo.lock généré, sans imposer tomllib à --check.

    Cargo écrit ces quatre champs en chaînes simples compatibles JSON.
    Les dépendances sont résolues par cargo tree pendant --generate ; ici la
    partition composants/exclusions doit couvrir exactement le verrou externe.
    """
    text = (ROOT / 'Cargo.lock').read_text(encoding='utf-8')
    packages = {}
    for block in re.split(r'(?m)^\[\[package\]\]\s*$', text)[1:]:
        fields = {}
        for name in ['name', 'version', 'source', 'checksum']:
            values = re.findall(r'^' + name + r' = ("[^\n]*")$', block, re.M)
            if len(values) > 1 or (name in ['name', 'version'] and not values):
                raise ValueError('Identité de paquet Cargo.lock invalide')
            if values:
                fields[name] = json.loads(values[0])
        if 'source' in fields:
            key = (fields['name'], fields['version'])
            if key in packages or 'checksum' not in fields:
                raise ValueError('Paquet Cargo.lock ambigu ou sans empreinte')
            packages[key] = fields['checksum']
    if not packages:
        raise ValueError('Cargo.lock sans paquet externe')
    return packages


def npm_closure(packages, start):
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


def check_components(components):
    cargo = {}
    npm = {}
    native = []
    vendor = {}
    for component in components:
        ecosystem = component['ecosystem']
        if ecosystem == 'cargo':
            key = (component['name'], component['version'])
            if key in cargo:
                raise ValueError(f'Composant Cargo dupliqué : {key}')
            cargo[key] = component['crate_sha256']
        elif ecosystem == 'npm':
            key = (component['lock'], component['lock_path'])
            if key in npm:
                raise ValueError(f'Composant npm dupliqué : {key}')
            npm[key] = component
        elif ecosystem == 'native':
            native.append(component)
        elif ecosystem == 'vendored':
            manifest = component['manifest']
            if manifest in vendor:
                raise ValueError(f'Composant local dupliqué : {manifest}')
            vendor[manifest] = component['documents']
        else:
            raise ValueError(f'Écosystème inconnu : {ecosystem}')

    expected_vendor = {
        manifest.relative_to(ROOT).as_posix(): [
            {'source': path.relative_to(ROOT).as_posix(),
             'sha256': hashlib.sha256(license_text(path.read_bytes()).encode()).hexdigest()}
            for path in paths
        ]
        for manifest, paths in vendored_grammars().items()
    }
    if vendor != expected_vendor:
        raise ValueError('Licences des grammaires locales incomplètes ou différentes des sources')

    exclusions = json.loads((ROOT / CARGO_EXCLUDED).read_text(encoding='utf-8'))
    if exclusions['schema'] != 1:
        raise ValueError('Schéma des exclusions Cargo invalide')
    excluded = {(p['name'], p['version']): p['checksum'] for p in exclusions['packages']}
    if (len(excluded) != len(exclusions['packages']) or cargo.keys() & excluded.keys()
            or {**cargo, **excluded} != cargo_lock_packages()):
        raise ValueError('Composants Cargo incomplets ou différents du verrou et de ses exclusions explicites')

    expected_npm = set()
    for lock_path, start, scope in [
            ('crates/code-explorer-desktop/ui/package-lock.json', 'mermaid', 'mermaid-bundle'),
            ('export-runtime/package-lock.json', 'playwright', 'export-runtime-npm')]:
        packages = json.loads((ROOT / lock_path).read_text(encoding='utf-8'))['packages']
        for path in npm_closure(packages, ['node_modules/' + start]):
            key = (lock_path, path)
            expected_npm.add(key)
            package = packages[path]
            component = npm.get(key, {})
            expected = {'name': path.split('node_modules/')[-1], 'version': package['version'],
                        'source': package['resolved'], 'integrity': package['integrity'], 'scope': scope}
            if any(component.get(field) != value for field, value in expected.items()):
                raise ValueError(f'Composant npm absent ou différent du verrou : {path}')
    if set(npm) != expected_npm:
        raise ValueError('Composants npm excédentaires')
    if (len(native) != len(TARGETS) or sorted(c['targets'] for c in native) != sorted([t] for t in TARGETS)
            or any(c['name'] != 'onnxruntime-prebuilt' or c['version'] != '1.24.2' for c in native)):
        raise ValueError('Composants natifs ONNX incomplets ou inattendus')


def notice_blocks(notices):
    blocks = {}
    parts = re.split(r'^===== TEXT ([0-9a-f]{64})\n', notices, flags=re.M)
    for key, body in zip(parts[1::2], parts[2::2]):
        # Le générateur normalise chaque texte, puis ajoute une ligne séparatrice.
        text = body.rstrip() + '\n'
        if key in blocks or not body.strip() or hashlib.sha256(text.encode()).hexdigest() != key:
            raise ValueError(f'Texte de licence vide, dupliqué ou différent de sa clé : {key}')
        blocks[key] = text
    return blocks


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
    check_components(inventory['components'])
    blocks = notice_blocks((ROOT / NOTICES).read_text(encoding='utf-8'))
    referenced = set()
    for component in inventory['components']:
        if choose(component['license']) != component['selected']:
            raise ValueError(f'Sélection de licence invalide : {component["name"]}')
        if not component['documents']:
            raise ValueError(f'Notice absente : {component["name"]}')
        for document in component['documents']:
            referenced.add(document['sha256'])
            if document['sha256'] not in blocks:
                raise ValueError(f'Texte de licence absent : {component["name"]}')
    if referenced != set(blocks):
        raise ValueError('Blocs de texte sans composant dans l’inventaire')
    reserves = sum(bool(c.get('review_required')) for c in inventory['components'])
    print(f'Inventaire cohérent : {len(inventory["components"])} composants ; 3 cibles ; composants comparés aux verrous ; {len(blocks)} blocs SHA-256 vérifiés ; {reserves} réserves à relire')
    return inventory


def legal_files():
    check()
    return ['LICENSE', NOTICES, INVENTORY, 'docs/RELEASE-LICENSES.md']


def check_binary(binary, path_policy=None):
    """Refuser les chemins personnels, même à cheval sur deux blocs de lecture."""
    with binary.open('rb') as stream:
        check_binary_stream(stream, path_policy)


def check_binary_stream(stream, path_policy=None):
    import runpy

    paths = runpy.run_path(str(ROOT / 'scripts/release-paths.py'))
    policies = [paths['build_paths'](ROOT)]
    if path_policy is not None:
        policies.append(paths['load_policy'](path_policy))
    patterns = [paths['guard_patterns'](policy) for policy in policies]
    overlap = max(item[2] for item in patterns)
    tail = b''
    while chunk := stream.read(1 << 20):
        data = tail + chunk
        normalized = data.replace(b'\\', b'/').lower()
        if any(path.search(normalized) or marker.search(normalized) for path, marker, _ in patterns):
            raise ValueError('Chemin ou marqueur personnel dans le binaire ; reconstruire avec le remappage release')
        tail = data[-overlap:]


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
            separate = record.get('separate_library')
            if not isinstance(separate, dict):
                raise ValueError(f'LGPL sans bibliothèque séparée documentée : {path}')
            source = separate.get('source')
            source = source if isinstance(source, dict) else {}
            url = source.get('url', '')
            url = urllib.parse.urlsplit(url) if isinstance(url, str) else urllib.parse.urlsplit('')
            replacement = separate.get('replacement')
            if (separate.get('file') != path or Path(path).suffix.lower() not in ['.dll', '.so', '.dylib', '.exe']
                    or url.scheme != 'https' or not url.netloc
                    or not isinstance(source.get('sha256'), str)
                    or not re.fullmatch(r'[0-9a-f]{64}', source['sha256'])
                    or not isinstance(replacement, str) or not replacement.strip()):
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
        text = license_text(content)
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
    exclusions = {'schema': 1,
                  'selection': 'Outside the default CLI normal/build closure generated by cargo tree on the inventory host.',
                  'packages': [{'name': name, 'version': version, 'checksum': checksum}
                               for (name, version), checksum in sorted(cargo_lock_packages().items())
                               if (name, version) not in selected]}
    (ROOT / CARGO_EXCLUDED).parent.mkdir(exist_ok=True)
    (ROOT / CARGO_EXCLUDED).write_text(json.dumps(exclusions, ensure_ascii=False, indent=2) + '\n',
                                      encoding='utf-8', newline='\n')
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

    components.extend(vendored_components(document))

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

    npm_sets = [(lock_path, lock, npm_closure(lock, ['node_modules/mermaid']), 'mermaid-bundle')]
    runtime_path = 'export-runtime/package-lock.json'
    runtime = json.loads((ROOT / runtime_path).read_text(encoding='utf-8'))['packages']
    npm_sets.append((runtime_path, runtime, npm_closure(runtime, ['node_modules/playwright']), 'export-runtime-npm'))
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

    write_inventory(components, texts)


def write_inventory(components, texts):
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
