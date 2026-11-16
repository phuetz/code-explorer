#!/usr/bin/env python3
"""Offline Windows acceptance recipe. Writes only to the transported checkout.
Dependencies must already exist; nothing is installed on the remote host.
The prepared runtime is extracted with the candidate package, then verified.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--runtime-archive', type=Path, required=True)
    p.add_argument('--extra-licenses', type=Path, required=True,
                   help='Inventaire et notices qualifiés du runtime et des DLL')
    p.add_argument('--ort-cache-source', type=Path)
    args = p.parse_args()
    if os.name != 'nt':
        p.error('This recipe requires Windows; no local Linux success is a Windows proof.')
    root = Path.cwd()
    qa = root / '_qa' / 'windows-export'
    qa.mkdir(parents=True, exist_ok=False)
    results = []
    env = os.environ.copy()
    env['PYTHONUTF8'] = '1'
    # Fleet PATH can exceed cmd.exe's capacity. Scope a short PATH to this
    # recipe only; do not alter the user's environment or system settings.
    tool_dirs = [str(Path(shutil.which(tool)).parent) for tool in ['cargo', 'node', 'git'] if shutil.which(tool)]
    win = Path(os.environ['SystemRoot'])
    tool_dirs.extend([str(Path(sys.executable).parent), str(win / 'System32'), str(win), str(win / 'System32' / 'Wbem')])
    env['PATH'] = ';'.join(dict.fromkeys(tool_dirs))
    print('SCOPED_PATH_LENGTH', len(env['PATH']), flush=True)
    env['CARGO_TARGET_DIR'] = env.get('CE_QA_TARGET', str(root / 'target'))
    for name in ['NODE_PATH', 'PLAYWRIGHT_BROWSERS_PATH', 'CODE_EXPLORER_EXPORT_RUNTIME',
                 'CODE_EXPLORER_CHROMIUM_EXECUTABLE', 'CODE_EXPLORER_CHROMIUM_CHANNEL',
                 'CODE_EXPLORER_PDF_NO_SANDBOX', 'CODE_EXPLORER_CHROMIUM_NO_SANDBOX']:
        env.pop(name, None)
    if args.ort_cache_source:
        shutil.copytree(args.ort_cache_source, qa / 'ort-cache')
        env['ORT_CACHE_DIR'] = str(qa / 'ort-cache')
        # ort-sys ignores even a populated cache when ORT_OFFLINE or
        # CARGO_NET_OFFLINE is set. Cargo itself still runs with --offline.
        # Check the EXACT locked native distribution before allowing its
        # cache lookup; no native download is needed or allowed by this recipe.
        import tomllib
        lock = tomllib.loads((root / 'Cargo.lock').read_text(encoding='utf-8'))
        version = next(item['version'] for item in lock['package'] if item['name'] == 'ort-sys')
        dist_files = list((Path(env['CARGO_HOME']) / 'registry' / 'src').glob(f'*/ort-sys-{version}/build/download/dist.txt'))
        if len(dist_files) != 1:
            raise RuntimeError('Cache source ort-sys verrouille absent ; aucune installation distante.')
        dist = next(line.split()[-1] for line in dist_files[0].read_text().splitlines() if line.startswith('none\tx86_64-pc-windows-msvc\t'))
        library = qa / 'ort-cache' / 'dfbin' / 'x86_64-pc-windows-msvc' / dist / 'onnxruntime.lib'
        if not library.is_file():
            raise RuntimeError(f'Bibliotheque native verrouillee absente : {library}. Aucune installation distante.')
        print('ORT_CACHE_VERIFIED', str(library), flush=True)
        env.pop('ORT_OFFLINE', None)
        env.pop('CARGO_NET_OFFLINE', None)
    else:
        raise RuntimeError('Le cache ORT existant est requis pour cette recette hors ligne.')

    def run(name, command, expected=0, contains=(), overrides=None):
        child_env = env | (overrides or {})
        print('COMMAND', name, json.dumps(command, ensure_ascii=False), flush=True)
        r = subprocess.run(command, env=child_env, capture_output=True)
        out = r.stdout.decode('utf-8', errors='replace')
        err = r.stderr.decode('utf-8', errors='replace')
        (qa / (name + '.stdout.log')).write_bytes(r.stdout)
        (qa / (name + '.stderr.log')).write_bytes(r.stderr)
        print(out, flush=True); print(err, flush=True)
        passed = r.returncode == expected and all(text in out + err for text in contains)
        results.append(dict(name=name, command=command, exit_code=r.returncode,
                            expected=expected, contains=contains, passed=passed))
        (qa / 'results.json').write_text(json.dumps(results, ensure_ascii=False, indent=2), encoding='utf-8')
        print('RESULT', json.dumps(results[-1], ensure_ascii=False), flush=True)
        return r, passed

    for name, cmd in [
        ('versions-cargo', ['cargo', '--version']), ('versions-node', ['node', '--version']),
        ('output-tests', ['cargo', 'test', '--offline', '--locked', '-p', 'code-explorer-output', '--lib']),
        ('generate-tests', ['cargo', 'test', '--offline', '--locked', '-p', 'code-explorer-cli', '--bin', 'code-explorer', 'commands::generate::']),
        ('dpapi-message', ['cargo', 'test', '--offline', '--locked', '-p', 'code-explorer-core', '--lib', 'dpapi_access_denied_is_actionable']),
        ('build', ['cargo', 'build', '--offline', '--locked', '-p', 'code-explorer-cli']),
    ]:
        _, passed = run(name, cmd)
        if not passed:
            return 1
    binary = Path(env['CARGO_TARGET_DIR']) / 'debug' / 'code-explorer.exe'
    package = qa / 'code-explorer-windows-export-candidat.zip'
    _, passed = run('assemble', [sys.executable, 'scripts/package-windows-export.py', '--binary', str(binary), '--output', str(package), '--runtime-archive', str(args.runtime_archive.resolve()), '--extra-licenses', str(args.extra_licenses.resolve())])
    if not passed: return 1
    installed = qa / 'Installation export Windows'
    with zipfile.ZipFile(package) as z:
        z.extractall(installed)
    cli = str(installed / 'code-explorer.exe')
    installer = f'"{os.environ["COMSPEC"]}" /d /s /c ""{installed / "install-export.cmd"}" --offline"'
    _, passed = run('install-offline', installer, contains=['Export OK', 'bac a sable actif'])
    if not passed: return 1
    depot = qa / 'Petit depot synthetique'
    depot.mkdir()
    (depot / 'names.py').write_text('def normalize_name(raw):\n    return raw.strip().lower()\n', encoding='utf-8')
    (depot / 'shop.py').write_text('from names import normalize_name\n\ndef find_product(raw):\n    return normalize_name(raw)\n', encoding='utf-8')
    (depot / 'lib').mkdir()
    (depot / 'lib' / 'helpers.py').write_text('def greet(name):\n    return "Bonjour " + name\n', encoding='utf-8')
    exports = qa / 'Exports Windows'
    for name, command, contains in [
        ('version', [cli, '--version'], ['0.2.2']),
        ('index', [cli, 'analyze', str(depot), '--skip-git'], ['Files:', '3']),
        ('query', [cli, 'query', 'normalize_name', '--repo', str(depot)], ['names.py', 'normalize_name']),
        ('docx', [cli, 'generate', 'docx', '--path', str(depot), '--output-dir', str(exports)], ['Mermaid: 2/2']),
        ('pdf', [cli, 'generate', 'pdf', '--path', str(depot), '--output-dir', str(exports)], ['Mermaid: 2/2']),
    ]:
        run(name, command, contains=contains)
    # Real prerequisite failures from the installed executable.
    pdf_command = [cli, 'generate', 'pdf', '--path', str(depot), '--output-dir', str(qa / 'Prerequis')]
    run('bad-runtime', pdf_command, expected=1, contains=["Runtime d'export incomplet", 'install-export.cmd'], overrides={'CODE_EXPLORER_EXPORT_RUNTIME':str(qa / 'absent')})
    runtime = installed / 'export-runtime'
    playwright = runtime / 'node_modules' / 'playwright'
    playwright.rename(playwright.with_name('playwright-missing'))
    try:
        run('missing-playwright', pdf_command, expected=1, contains=['Playwright absent du paquet', 'install-export.cmd'])
    finally:
        playwright.with_name('playwright-missing').rename(playwright)
    run('missing-chromium', pdf_command, expected=1, contains=['Chromium absent', 'install-export.cmd'], overrides={'PLAYWRIGHT_BROWSERS_PATH':str(qa / 'absent-browsers')})
    system_path = str(Path(os.environ['SystemRoot']) / 'System32')
    run('installer-missing-node', installer, expected=1, contains=['Node.js 20', 'nouveau terminal'], overrides={'PATH':system_path})
    run('export-missing-node', pdf_command, expected=1, contains=['Node.js not found', 'install-export.cmd'], overrides={'PATH':system_path})
    # Preserve strict native tests: a DPAPI denial is never converted to a pass.
    native, _ = run('dpapi-native', ['cargo', 'test', '--offline', '--locked', '-p', 'code-explorer-core', '--lib', 'secret_store::tests'])
    diagnostic, _ = run('dpapi-diagnostic', [cli, 'doctor', '--secrets', '--json'])
    summary = {'export_passed': all(r['passed'] for r in results if not r['name'].startswith('dpapi-native') and r['name'] != 'dpapi-diagnostic'),
               'dpapi_available':native.returncode == 0 and diagnostic.returncode == 0,
               'package_sha256':hashlib.sha256(package.read_bytes()).hexdigest(),
               'binary_sha256':hashlib.sha256(Path(cli).read_bytes()).hexdigest(),
               'sandbox_disabled':False, 'node_path_used':False}
    if diagnostic.returncode:
        data = json.loads(diagnostic.stdout)
        summary['dpapi_denial_actionable'] = data['ok'] is False and 'code 5' in data['message'] and 'session Windows interactive' in data['message']
    (qa / 'summary.json').write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding='utf-8')
    # Collect generated documents and logs; never transport the synthetic source tree.
    with zipfile.ZipFile(root / 'windows-export-evidence.zip', 'x', zipfile.ZIP_DEFLATED) as z:
        for file in qa.glob('*.log'): z.write(file, file.name)
        for file in qa.glob('*.json'): z.write(file, file.name)
        if exports.exists():
            for file in exports.rglob('*'):
                if file.is_file(): z.write(file, 'exports/' + file.relative_to(exports).as_posix())
    print('SUMMARY', json.dumps(summary, ensure_ascii=False), flush=True)
    return 0 if all(r['passed'] for r in results) else 1


if __name__ == '__main__':
    sys.exit(main())
