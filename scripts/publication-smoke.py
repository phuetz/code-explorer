#!/usr/bin/env python3
"""Exercise the real CLI and MCP without credentials or network calls."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--output', type=Path, help='Write the detailed smoke report to this file')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    report = {'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(), 'commands': []}
    root = Path(__file__).resolve().parents[1]
    (root / '_qa').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='smoke-', dir=root / '_qa') as folder:
        sandbox = Path(folder)
        repo = sandbox / 'repo'
        repo.mkdir()
        env = dict(os.environ, HOME=str(sandbox / 'home'), CODE_EXPLORER_HOME=str(sandbox / 'home'))
        (repo / 'names.py').write_text('def normalize_name(name):\n    return name.strip().lower()\n')
        (repo / 'shop.py').write_text('from names import normalize_name\n\ndef find_product(name):\n    return normalize_name(name)\n')

        def run(*command, input=None):
            start = time.monotonic()
            result = subprocess.run([str(binary), *command], cwd=repo, env=env,
                                    input=input, text=True, capture_output=True, timeout=90)
            report['commands'].append({'args': command, 'exit_code': result.returncode,
                                       'seconds': round(time.monotonic() - start, 6),
                                       'stdout': result.stdout, 'stderr': result.stderr})
            return result

        try:
            assert run('--version').returncode == 0
            assert run('analyze', '.', '--skip-git').returncode == 0
            for command in [('query', 'normalize_name'), ('context', 'normalize_name'),
                            ('impact', 'normalize_name', '--direction', 'upstream')]:
                result = run(*command)
                assert result.returncode == 0, result.stderr
                assert ('normalize_name' if command[0] == 'query' else 'find_product') in result.stdout
                if command[0] == 'context':
                    assert 'Signature: def normalize_name(name):' in result.stdout, result.stdout
                    assert 'return name.strip()' not in result.stdout, result.stdout
            assert run('status').returncode == 0
            assert run('query', '').returncode == 1
            assert run('impact', '').returncode == 1
            # A directory at graph.bin must survive a failed persistence attempt.
            graph = repo / '.codeexplorer/graph.bin'
            graph.unlink()
            graph.mkdir()
            (graph / 'keep.txt').write_text('keep')
            blocked = run('analyze', '.', '--skip-git', '--force')
            assert blocked.returncode != 0
            assert (graph / 'keep.txt').read_text() == 'keep'
            (graph / 'keep.txt').unlink()
            graph.rmdir()
            assert run('analyze', '.', '--skip-git', '--force').returncode == 0
            messages = [
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
                    'protocolVersion': '2024-11-05', 'capabilities': {},
                    'clientInfo': {'name': 'publication-smoke', 'version': '1'}}},
                {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list', 'params': {}},
            ]
            for ident, tool, arg, value in [
                (3, 'query', 'query', 'normalize_name'),
                (4, 'search_code', 'query', ''),
                (5, 'impact', 'target', ''),
                (6, 'search_code', 'query', 'normalize_name'),
                (7, 'impact', 'target', 'normalize_name'),
                (8, 'context', 'name', 'normalize_name'),
            ]:
                messages.append({'jsonrpc': '2.0', 'id': ident, 'method': 'tools/call',
                                 'params': {'name': tool, 'arguments': {arg: value, 'repo': str(repo)}}})
            messages.append({'jsonrpc': '2.0', 'id': 9, 'method': 'tools/call', 'params': {
                'name': 'path', 'arguments': {'from': 'find_product', 'to': 'normalize_name', 'repo': str(repo)},
            }})
            result = run('mcp', input=''.join(json.dumps(m) + '\n' for m in messages))
            assert result.returncode == 0, result.stderr
            responses = {r['id']: r for line in result.stdout.splitlines() if line.strip()
                         for r in [json.loads(line)] if 'id' in r}
            catalog = responses[2]['result']
            report['essential_catalog_bytes'] = len(json.dumps(catalog, separators=(',', ':'), ensure_ascii=False).encode())
            assert report['essential_catalog_bytes'] < 4096, report['essential_catalog_bytes']
            tools = catalog['tools']
            assert len(tools) == 8 and {t['name'] for t in tools} == {
                'list_repos', 'query', 'context', 'impact', 'path', 'cypher', 'search_code', 'read_file'}
            for ident in [4, 5]:
                assert responses[ident]['error']['code'] == -32602, responses[ident]
            for ident in [3, 6, 7]:
                assert 'result' in responses[ident] and not responses[ident]['result'].get('isError'), responses[ident]
                assert 'normalize_name' in json.dumps(responses[ident])
            context = json.loads(responses[8]['result']['content'][0]['text'])[0]['n']
            assert context['signature'] == 'def normalize_name(name):', context
            assert 'source' not in context, context
            assert responses[9]['result']['_meta']['found'] is True, responses[9]
            report['passed'] = True
        except Exception as error:
            report['passed'] = False
            report['failure'] = str(error)
        finally:
            if args.output:
                # Avoid retaining host paths in the portable result.
                text = json.dumps(report, ensure_ascii=False, indent=2).replace(str(sandbox), '<sandbox>')
                args.output.parent.mkdir(parents=True, exist_ok=True)
                args.output.write_text(text + '\n')
    print(json.dumps({'passed': report['passed'], 'commands': len(report['commands']),
                      'binary_sha256': report['binary_sha256'],
                      'essential_catalog_bytes': report.get('essential_catalog_bytes')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
