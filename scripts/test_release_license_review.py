#!/usr/bin/env python3
"""Régressions des quatre bloquants de la relecture du 14 novembre."""
import builtins
import hashlib
import getpass
import importlib.util
import io
import os
import json
from pathlib import Path
import re
import tarfile
import tempfile
import unittest
import zipfile
from unittest.mock import patch

import yaml

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class LicenseReview(unittest.TestCase):
    def test_checkout_basename_is_not_a_private_marker(self):
        paths = load('release-paths')
        policy = paths.build_paths(root='/workspace/clone', environ={'HOME': '/builder-profile'}, username='builder')
        self.assertNotIn('clone', policy['markers'])
        expected = {str(Path('/workspace/clone').absolute()), str(Path('/workspace/clone').resolve())}
        self.assertTrue(expected & {item['from'] for item in policy['remaps']})


    def test_release_draft_uses_nonempty_versioned_notes(self):
        workflow = yaml.safe_load((ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8'))
        publish = next(step for step in workflow['jobs']['build']['steps']
                       if step.get('name') == 'Attach to release')
        notes = ROOT / publish['with']['body_path']
        self.assertEqual(notes.name, 'NOTES-RELEASE-0.2.3.md')
        self.assertGreater(len(notes.read_text(encoding='utf-8').strip()), 100)
        self.assertTrue(publish['with']['draft'])

    def test_windows_cargo_directories_follow_target_and_profile(self):
        builder = load('build-release')
        with tempfile.TemporaryDirectory() as folder:
            with patch.dict(os.environ, {'CARGO_TARGET_DIR': folder}):
                builder.prepare_cargo_directories('x86_64-pc-windows-msvc')
                builder.prepare_cargo_directories(profile='debug')
            for base in [Path(folder) / 'x86_64-pc-windows-msvc' / 'release', Path(folder) / 'debug']:
                for root in (base, base / 'build'):
                    self.assertTrue((root / 'examples').is_dir())
                    self.assertTrue((root / 'deps').is_dir())
            # Simule OUT_DIR.ancestors().nth(3) d'ort-sys 2.0.0-rc.12 pour Cargo <1.100 et >=1.100.
            legacy_out = Path(folder) / 'debug' / 'build' / 'ort-sys-7a28f7353d2c0afa' / 'out'
            cargo_1100_out = Path(folder) / 'debug' / 'build' / 'ort-sys' / '7a28f7353d2c0afa' / 'out'
            for out_dir in (legacy_out, cargo_1100_out):
                target_root = out_dir.parents[2]
                for sub in (target_root, target_root / 'examples', target_root / 'deps'):
                    self.assertTrue(sub.is_dir(), f'missing {sub} for OUT_DIR={out_dir}')

    @unittest.skipUnless(os.name == 'nt', 'Windows build hook')
    def test_release_builder_prepares_windows_directories_before_cargo(self):
        builder = load('build-release')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            target_dir = folder / 'cargo-output'
            def run(*args, **kwargs):
                base = target_dir / 'x86_64-pc-windows-msvc' / 'release'
                for root in (base, base / 'build'):
                    self.assertTrue((root / 'examples').is_dir())
                    self.assertTrue((root / 'deps').is_dir())
            with patch.dict(os.environ, {'CARGO_TARGET_DIR': str(target_dir)}), patch('subprocess.run', side_effect=run):
                builder.build(folder / 'paths.json', 'x86_64-pc-windows-msvc')

    def test_windows_ci_prepares_native_directories_before_cargo_test(self):
        workflow = yaml.safe_load((ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8'))
        steps = workflow['jobs']['test']['steps']
        prepare = next(i for i, step in enumerate(steps) if step.get('name') == 'Prepare Windows native runtime directories')
        test = next(i for i, step in enumerate(steps) if step.get('name') == 'cargo test')
        self.assertLess(prepare, test)
        self.assertEqual(steps[prepare]['if'], "runner.os == 'Windows'")
        self.assertIn("prepare_cargo_directories'](profile='debug')", steps[prepare]['run'])

    def test_windows_search_build_script_is_ordered_after_ort_sys(self):
        import tomllib

        workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        ort_version = workspace['workspace']['dependencies']['ort']
        if isinstance(ort_version, dict):
            ort_version = ort_version['version']
        search = tomllib.loads((ROOT / 'crates/code-explorer-search/Cargo.toml').read_text(encoding='utf-8'))
        win_deps = search.get('target', {}).get('cfg(windows)', {}).get('dependencies', {})
        self.assertIn('ort-sys', win_deps)
        ort_sys = win_deps['ort-sys']
        self.assertIsInstance(ort_sys, dict)
        self.assertEqual(ort_sys.get('version'), f'={ort_version}')
        self.assertTrue(ort_sys.get('optional'))
        self.assertFalse(ort_sys.get('default-features', True))
        self.assertIn('dep:ort-sys', search.get('features', {}).get('embeddings', []))
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text(encoding='utf-8'))
        search_pkg = next(pkg for pkg in lock['package'] if pkg['name'] == 'code-explorer-search')
        self.assertTrue(
            any(dep == 'ort-sys' or dep.startswith('ort-sys ') for dep in search_pkg.get('dependencies', [])),
            'code-explorer-search must directly depend on ort-sys in Cargo.lock so Cargo orders build scripts',
        )

    def test_macos_native_prefix_is_independent_of_builder_home(self):
        preparation = load('prepare-release-binary')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            policy = folder / 'paths.json'
            policy.write_text(json.dumps({'schema': 1, 'remaps': [
                {'from': '/Users/' + 'builder', 'to': '/user'}], 'markers': ['private-name']}))
            prefix = b'/Users/' + b'runner/work/ort-artifacts/ort-artifacts/onnxruntime/'
            source = b'header\0' + prefix + b'onnxruntime/core/providers/coreml/model/model.mm\0tail'
            binary, output = folder / 'binary', folder / 'portable'
            binary.write_bytes(source)
            preparation.prepare(binary, output, policy)
            self.assertEqual(len(output.read_bytes()), len(source))
            self.assertEqual(output.read_bytes(), source.replace(prefix, b'/build/runner/work/ort-artifacts/ort-artifacts/onnxruntime/'))
            for suffix in [b'not-a-source\0', b'private-name.mm\0', b'file.mm']:
                binary.write_bytes(prefix + suffix)
                with self.subTest(suffix=suffix), self.assertRaises(ValueError):
                    preparation.prepare(binary, folder / 'refused', policy)
                self.assertFalse((folder / 'refused').exists())

    def test_macos_onnx_objective_cpp_diagnostics_are_remapped(self):
        preparation = load('prepare-release-binary')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            policy = folder / 'paths.json'
            policy.write_text(json.dumps({'schema': 1, 'remaps': [
                {'from': '/Users/' + 'runner', 'to': '/user'}], 'markers': ['private-name']}))
            prefix = b'/Users/' + b'runner/'
            name = b'work/ort-artifacts/ort-artifacts/onnxruntime/onnxruntime/core/providers/coreml/model/model.mm'
            source = b'header\0' + prefix + name + b'\0tail'
            binary, output = folder / 'binary', folder / 'portable'
            binary.write_bytes(source)
            preparation.prepare(binary, output, policy)
            result = output.read_bytes()
            self.assertEqual(len(result), len(source))
            self.assertEqual(result, source.replace(preparation.MACOS_NATIVE_PREFIX, preparation.MACOS_PORTABLE_PREFIX))
            self.assertNotIn(prefix, result)
            binary.write_bytes(prefix + b'private-name.mm\0')
            with self.assertRaises(ValueError):
                preparation.prepare(binary, folder / 'refused', policy)
            self.assertFalse((folder / 'refused').exists())

    def test_native_diagnostic_preparation_is_narrow_and_preserves_input(self):
        preparation = load('prepare-release-binary')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary'
            output = folder / 'portable'
            source = b'header\0' + preparation.NATIVE_PREFIX + b'onnxruntime/core/example.cc\0tail'
            binary.write_bytes(source)
            preparation.prepare(binary, output)
            self.assertEqual(binary.read_bytes(), source)
            self.assertEqual(output.read_bytes(), source.replace(preparation.NATIVE_PREFIX, preparation.PORTABLE_PREFIX))
            self.assertEqual(output.stat().st_size, binary.stat().st_size)
            with self.assertRaises(FileExistsError):
                preparation.prepare(binary, output)
            for unsafe in [b'/home/' + b'example/private.cc', b'C:' + b'\\Users\\Example\\source.rs',
                           preparation.NATIVE_PREFIX + b'not-a-source\0']:
                binary.write_bytes(source + unsafe)
                candidate = folder / 'refused'
                with self.subTest(unsafe=unsafe), self.assertRaises(ValueError):
                    preparation.prepare(binary, candidate)
                self.assertFalse(candidate.exists())

    def test_native_preparation_remaps_foreign_roots_and_rejects_unterminated_names(self):
        preparation = load('prepare-release-binary')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            roots = {'schema': 1, 'remaps': [
                {'from': '/unusual-volume/confidential-build', 'to': '/src/project'},
                {'from': '/unusual-volume/confidential-build/cache', 'to': '/cargo'},
                {'from': '/unusual-home/build-operator', 'to': '/user'},
            ], 'markers': ['confidential-build', 'build-operator']}
            policy = folder / 'paths.json'
            policy.write_text(json.dumps(roots))
            binary, output = folder / 'binary', folder / 'portable'
            source = b'header\0/unusual-volume/confidential-build/cache/registry/example/src/scanner.c\0tail'
            binary.write_bytes(source)
            preparation.prepare(binary, output, policy)
            self.assertEqual(len(source), output.stat().st_size)
            self.assertNotIn(b'confidential-build', output.read_bytes())
            self.assertIn(b'/cargo/', output.read_bytes())
            self.assertEqual(binary.read_bytes(), source)
            binary.write_bytes(preparation.NATIVE_PREFIX + b'onnxruntime/core/file.cc')
            with self.assertRaises(ValueError):
                preparation.prepare(binary, folder / 'unterminated', policy)
            self.assertFalse((folder / 'unterminated').exists())

    def test_foreign_path_policy_reaches_both_packagers(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            policy = folder / 'paths.json'
            policy.write_text(json.dumps({'schema': 1, 'remaps': [
                {'from': '/odd-volume/private-checkout', 'to': '/src/project'}],
                'markers': ['remote-operator', 'private-checkout']}))
            for script, suffix in [('package-release', '.tar.gz'), ('package-windows-export', '.zip')]:
                for marker in [b'/odd-volume/private-checkout/src/lib.rs', b'workspace/remote-operator/src/lib.rs',
                               b'private-checkout']:
                    binary = folder / 'binary'
                    binary.write_bytes(b'header\0' + marker + b'\0')
                    output = folder / ('refused' + suffix)
                    with self.subTest(script=script, marker=marker), self.assertRaisesRegex(ValueError, 'personnel'):
                        load(script).package(binary, output, path_policy=policy)
                    self.assertFalse(output.exists())

    def test_long_source_root_crossing_chunks_is_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            policy = Path(folder) / 'paths.json'
            root = '/odd-volume/' + 'q' * 200
            policy.write_text(json.dumps({'schema': 1, 'remaps': [{'from': root, 'to': '/cargo'}], 'markers': []}))
            marker = root.encode()
            content = b'x' * ((1 << 20) - len(marker)) + b'\0' + marker + b'/file.rs\0'
            with self.assertRaisesRegex(ValueError, 'personnel'):
                load('release-licenses').check_binary_stream(io.BytesIO(content), policy)

    def test_release_builder_keeps_existing_flags_and_maps_complete_cargo_root(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            policy = folder / 'paths.json'
            cargo = folder / 'private-dependencies'
            env = {'CARGO_HOME': str(cargo), 'CARGO_ENCODED_RUSTFLAGS': '--cfg\x1fexisting_flag'}
            with patch.dict(os.environ, env), patch('subprocess.run') as execute:
                load('build-release').build(policy, 'x86_64-unknown-linux-gnu')
            command = execute.call_args.args[0]
            flags = execute.call_args.kwargs['env']['CARGO_ENCODED_RUSTFLAGS'].split('\x1f')
            self.assertEqual(command, ['cargo', 'build', '--locked', '--release', '-p', 'code-explorer-cli',
                                       '--target', 'x86_64-unknown-linux-gnu'])
            self.assertEqual(flags[:2], ['--cfg', 'existing_flag'])
            self.assertIn('--remap-path-prefix=' + str(cargo) + '=/cargo', flags)
            recorded = load('release-paths').load_policy(policy)
            self.assertTrue(all(item['to'] in ['/src/project', '/cargo', '/rust', '/user'] for item in recorded['remaps']))

    def mutate_inventory(self, mutation):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            for name in [*policy.input_paths(), policy.INVENTORY, policy.NOTICES]:
                destination = folder / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes((ROOT / name).read_bytes())
            inventory = json.loads((folder / policy.INVENTORY).read_text())
            mutation(folder, inventory, policy)
            (folder / policy.INVENTORY).write_text(json.dumps(inventory))
            with patch.object(policy, 'ROOT', folder):
                policy.check()

    def test_removed_ring_component_is_rejected(self):
        def remove(folder, inventory, policy):
            inventory['components'] = [c for c in inventory['components']
                                       if not (c['ecosystem'] == 'cargo' and c['name'] == 'ring')]
        with self.assertRaisesRegex(ValueError, 'Cargo|cargo'):
            self.mutate_inventory(remove)

    def test_emptied_license_block_with_updated_global_hash_is_rejected(self):
        def empty(folder, inventory, policy):
            path = folder / policy.NOTICES
            text = path.read_text(encoding='utf-8')
            first = text.index('===== TEXT ')
            body = text.index('\n', first) + 1
            end = text.index('===== TEXT ', body)
            path.write_text(text[:body] + '\n' + text[end:], encoding='utf-8')
            inventory['notices_sha256'] = policy.digest(path)
        with self.assertRaisesRegex(ValueError, 'Texte|texte|bloc'):
            self.mutate_inventory(empty)

    def test_removed_npm_and_native_components_are_rejected(self):
        for ecosystem in ['npm', 'native']:
            def remove(folder, inventory, policy):
                victim = next(c for c in inventory['components'] if c['ecosystem'] == ecosystem)
                inventory['components'].remove(victim)
            with self.subTest(ecosystem=ecosystem), self.assertRaises(ValueError):
                self.mutate_inventory(remove)


    # Le compte de la CI GitHub (« runner ») est volontairement ignoré par la garde
    # (GENERIC_NAMES) : ces tests fixent donc une identité de compilation non générique.
    @patch('getpass.getuser', return_value='fixture-builder')
    def test_packagers_reject_personal_paths_before_creating_archive(self, _user):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary'
            for script, suffix in [('package-release', '.tar.gz'), ('package-windows-export', '.zip')]:
                for marker in [b'/home/' + b'example/.cargo', b'C:' + b'\\Users\\Example\\src', b'c:' + b'/users/' + b'Example/src', b'/data/example/private.c',
                               f'workspace/{getpass.getuser()}/checkout/lib.rs'.encode(),
                               f'/unusual-volume/{getpass.getuser()}/checkout/file.cc'.encode(),
                               b'D:' + b'\\Users\\Example\\src']:
                    binary.write_bytes(b'fixture\x00' + marker)
                    output = folder / ('candidate' + suffix)
                    with self.subTest(script=script, marker=marker), self.assertRaisesRegex(ValueError, 'personnel'):
                        load(script).package(binary, output)
                    self.assertFalse(output.exists())

    @patch('getpass.getuser', return_value='fixture-builder')
    def test_binary_guard_rejects_real_builder_identity_across_chunks(self, _user):
        marker = ('workspace/' + getpass.getuser() + '/checkout/source.rs').encode()
        content = b'x' * ((1 << 20) - 2) + b'\0' + marker + b'\0'
        with self.assertRaisesRegex(ValueError, 'personnel'):
            load('release-licenses').check_binary_stream(io.BytesIO(content))

    def test_binary_guard_allows_public_routes_and_neutral_source_directories(self):
        load('release-licenses').check_binary_stream(io.BytesIO(
            b'Route /api/users/:id\0/cargo/registry/crate/src/data/file.rs\0'))

    def test_binary_guard_checks_chunk_boundaries(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / 'binary'
            binary.write_bytes(b'x' * ((1 << 20) - 3) + b'/home/' + b'example')
            with self.assertRaisesRegex(ValueError, 'personnel'):
                load('release-licenses').check_binary(binary)

    def test_packaged_documents_contain_no_internal_decisions(self):
        for name in load('release-licenses').legal_files():
            content = (ROOT / name).read_text(encoding='utf-8')
            for marker in ['À DÉCIDER', 'Décisions à prendre', 'Il ne vaut pas qualification de publication']:
                with self.subTest(document=name, marker=marker):
                    self.assertFalse(marker in content, f'{name}: {marker}')

    def test_tree_sitter_has_its_own_mit_and_unicode_licenses(self):
        inventory = json.loads((ROOT / 'licenses/inventory.json').read_text(encoding='utf-8'))
        component = next(c for c in inventory['components']
                         if c['ecosystem'] == 'cargo' and c['name'] == 'tree-sitter')
        documents = {d['source']: d for d in component['documents']}
        self.assertEqual(component['version'], '0.25.10')
        self.assertEqual(component['source_revision'], 'da6fe9beb4f7f67beb75914ca8e0d48ae48d6406')
        own = 'https://raw.githubusercontent.com/tree-sitter/tree-sitter/da6fe9beb4f7f67beb75914ca8e0d48ae48d6406/LICENSE'
        self.assertIn(own, documents)
        self.assertIn('crate:tree-sitter@0.25.10/src/unicode/LICENSE', documents)
        notices = (ROOT / 'THIRD-PARTY-NOTICES').read_text(encoding='utf-8')
        text = notices.split(f'===== TEXT {documents[own]["sha256"]}\n', 1)[1].split('\n===== TEXT ', 1)[0]
        self.assertIn('Permission is hereby granted, free of charge', text)
        self.assertIn('Max Brunsfeld', text)

    def test_hcl_grammar_keeps_both_apache_and_tree_sitter_notices(self):
        inventory = json.loads((ROOT / 'licenses/inventory.json').read_text(encoding='utf-8'))
        component = next(c for c in inventory['components']
                         if c['ecosystem'] == 'vendored' and c['name'] == 'tree-sitter-hcl')
        self.assertEqual(component['license'], 'Apache-2.0')
        sources = {document['source'] for document in component['documents']}
        self.assertIn('vendor/tree-sitter-hcl/LICENSE', sources)
        self.assertIn('vendor/tree-sitter-hcl/LICENSE.tree-sitter', sources)

    def test_four_omitted_attributions_are_in_the_generated_inventory(self):
        inventory = json.loads((ROOT / 'licenses/inventory.json').read_text(encoding='utf-8'))
        expected = [('playwright', 'package/ThirdPartyNotices.txt'),
                    ('playwright-core', 'package/ThirdPartyNotices.txt'),
                    ('tinyexec', 'package/dist/LICENSES.txt'), ('cfg_aliases', '/NOTICES.md')]
        for name, suffix in expected:
            with self.subTest(name=name):
                component = next(c for c in inventory['components'] if c['name'] == name)
                self.assertTrue(any(d['source'].endswith(suffix) for d in component['documents']))

    def test_legal_names_include_plural_third_party_and_unlicense(self):
        policy = load('release-licenses')
        for name in ['LICENSES.txt', 'NOTICES.md', 'ThirdPartyNotices.txt',
                     'THIRD-PARTY-NOTICES', 'THIRD_PARTY_LICENSES.md', 'UNLICENSE',
                     'LICENSE-MIT', 'COPYING', 'Copyright.txt']:
            with self.subTest(name=name):
                self.assertIsNotNone(policy.LICENSE_NAME.match(name))
        for name in ['a-source-file.py', 'license_checker.py', 'licenses.js', 'licenses.d.ts', 'license-update.mjs']:
            with self.subTest(source_file=name):
                self.assertIsNone(policy.LICENSE_NAME.match(name))

    def test_cargo_honors_explicit_license_file(self):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            (base / 'legal').mkdir()
            custom = base / 'legal/terms.txt'
            custom.write_text('Custom license fixture', encoding='utf-8')
            paths, primary = policy.cargo_legal_files(base, 'legal/terms.txt')
            self.assertTrue(primary)
            self.assertIn(custom, paths)
            with self.assertRaises(ValueError):
                policy.cargo_legal_files(base, 'missing.txt')

    def test_nested_license_does_not_replace_primary_monorepo_license(self):
        policy = load('release-licenses')
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            nested = base / 'src/unicode/LICENSE'
            nested.parent.mkdir(parents=True)
            nested.write_text('Unicode license fixture', encoding='utf-8')
            paths, primary = policy.cargo_legal_files(base)
            self.assertEqual(paths, [nested])
            self.assertFalse(primary)
            vcs = {'git': {'sha1': '5e8760bf462ce7b19b3d2396d5b7860f3906a297'}, 'path_in_vcs': 'lib'}
            urls = list(policy.upstream_license_urls('https://github.com/tree-sitter/tree-sitter', vcs))
            prefix = 'https://raw.githubusercontent.com/tree-sitter/tree-sitter/' + vcs['git']['sha1']
            self.assertIn(prefix + '/lib/LICENSE', urls)
            self.assertIn(prefix + '/LICENSE', urls)
            self.assertLess(urls.index(prefix + '/lib/LICENSE'), urls.index(prefix + '/LICENSE'))

    def test_npm_needs_a_primary_license_at_the_package_root(self):
        policy = load('release-licenses')
        for root, own in [('package', False), ('d3', True)]:
            with self.subTest(root=root):
                buffer = io.BytesIO()
                with tarfile.open(fileobj=buffer, mode='w') as archive:
                    names = [f'{root}/dist/LICENSES.txt', f'{root}/ThirdPartyNotices.txt']
                    if own:
                        names.append(f'{root}/LICENSE')
                    for name in names:
                        member = tarfile.TarInfo(name)
                        member.size = len(b'license fixture')
                        archive.addfile(member, io.BytesIO(b'license fixture'))
                buffer.seek(0)
                with tarfile.open(fileobj=buffer) as archive:
                    members, primary = policy.npm_legal_members(archive, root)
                    self.assertEqual(primary, own)
                    self.assertEqual({m.name for m in members}, set(names))

    def assert_release_python_setup(self, source):
        workflow = yaml.safe_load(source)
        commands = 0
        for name, job in workflow['jobs'].items():
            configured = False
            for step in job.get('steps', []):
                if step.get('uses') == 'actions/setup-python@v5':
                    version = str(step.get('with', {}).get('python-version', ''))
                    self.assertRegex(version, r'^\d+\.\d+$')
                    self.assertGreaterEqual(tuple(map(int, version.split('.'))), (3, 11))
                    configured = True
                runs = re.findall(r'(?:^|\n)\s*(python3?)\s', step.get('run', ''))
                for executable in runs:
                    self.assertTrue(configured, f'{name}: Python command before setup-python')
                    self.assertEqual(executable, 'python')
                    commands += 1
        self.assertGreaterEqual(commands, 4)

    def test_release_sets_python_before_every_python_command(self):
        self.assert_release_python_setup((ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8'))

    def test_release_rejects_commented_or_wrong_job_python_setup(self):
        source = (ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8')
        commented = source.replace('uses: actions/setup-python@v5', '# uses: actions/setup-python@v5')
        setup = "      - uses: actions/setup-python@v5\n        with:\n          python-version: \"3.11\"\n"
        wrong_job = source.replace(setup, '') + '\n  unrelated:\n    runs-on: ubuntu-latest\n    steps:\n' + setup
        for mutation in [commented, wrong_job]:
            with self.subTest(mutation=mutation[:30]), self.assertRaises(AssertionError):
                self.assert_release_python_setup(mutation)

    def test_check_and_packaging_import_without_tomllib(self):
        original = builtins.__import__

        def without_tomllib(name, *args, **kwargs):
            if name == 'tomllib':
                raise ModuleNotFoundError('tomllib absent, older Python check fixture')
            return original(name, *args, **kwargs)

        with patch('builtins.__import__', side_effect=without_tomllib):
            load('release-licenses').check()

    def test_archives_are_reproducible_with_fixed_headers(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary'
            binary.write_bytes(b'archive fixture')
            for script, suffix in [('package-release', '.tar.gz'), ('package-windows-export', '.zip')]:
                first, second = folder / ('a' + suffix), folder / ('b' + suffix)
                binary.chmod(0o700)
                load(script).package(binary, first)
                binary.chmod(0o777)
                os.utime(binary, (1700000000, 1700000000))
                load(script).package(binary, second)
                self.assertEqual(hashlib.sha256(first.read_bytes()).hexdigest(),
                                 hashlib.sha256(second.read_bytes()).hexdigest(), script)
                if suffix == '.tar.gz':
                    self.assertEqual(first.read_bytes()[3:8], b'\x00' * 5)
                    with tarfile.open(first) as archive:
                        for member in archive:
                            self.assertEqual(member.mtime, 0)
                            self.assertEqual(member.pax_headers, {})
                else:
                    with zipfile.ZipFile(first) as archive:
                        for member in archive.infolist():
                            self.assertEqual(member.date_time, (1980, 1, 1, 0, 0, 0))
                            self.assertEqual(member.create_system, 3)

    def test_tar_owners_permissions_and_four_legal_documents(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            binary = folder / 'binary'
            binary.write_bytes(b'non executable input fixture')
            binary.chmod(0o644)
            original = tarfile.TarFile.gettarinfo

            def local_owner(archive, *args, **kwargs):
                member = original(archive, *args, **kwargs)
                member.uid, member.gid = 23456, 34567
                member.uname, member.gname = 'local-operator', 'local-group'
                member.pax_headers = {'uname': 'local-operator', 'gname': 'local-group'}
                return member

            output = folder / 'candidate.tar.gz'
            with patch.object(tarfile.TarFile, 'gettarinfo', local_owner):
                load('package-release').package(binary, output)
            with tarfile.open(output) as archive:
                self.assertEqual(set(archive.getnames()), {'code-explorer', 'README.md', 'LICENSE',
                                 'THIRD-PARTY-NOTICES', 'licenses/inventory.json', 'docs/RELEASE-LICENSES.md'})
                for member in archive.getmembers():
                    self.assertEqual((member.uid, member.gid, member.uname, member.gname), (0, 0, '', ''))
                    self.assertEqual(member.mode, 0o755 if member.name == 'code-explorer' else 0o644)
                    self.assertNotIn('uname', member.pax_headers)
                    self.assertNotIn('gname', member.pax_headers)
                    self.assertTrue(member.isfile())
                    expected = binary if member.name == 'code-explorer' else ROOT / ('README-RELEASE.md' if member.name == 'README.md' else member.name)
                    self.assertEqual(archive.extractfile(member).read(), expected.read_bytes())


if __name__ == '__main__':
    unittest.main()
