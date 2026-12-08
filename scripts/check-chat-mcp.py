#!/usr/bin/env python3
"""Vérifier le catalogue et chaque appel du vrai serveur serve-chat, sans LLM.

Tous les processus sont attendus et arrêtés avant la sortie. Les fixtures sont
créées sous /dev/shm et supprimées automatiquement. Aucun identifiant utilisateur.
"""
import argparse
import hashlib
import json
import os
import pwd
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

ARGUMENTS = {
    'list_repos': {},
    'query': {'query': 'route'},
    'context': {'name': 'route'},
    'impact': {'target': 'route'},
    'path': {'from': 'route', 'to': 'route'},
    'cypher': {'query': 'MATCH (n:Function) RETURN n.name LIMIT 1'},
    'search_code': {'query': 'route'},
    'read_file': {'path': 'api.py', 'start_line': 1, 'end_line': 2},
    'find_cycles': {}, 'get_complexity': {}, 'list_endpoints': {},
}
ESSENTIAL = set(ARGUMENTS) - {'find_cycles', 'get_complexity', 'list_endpoints'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    home = Path(os.environ['HOME']).resolve()
    if home == Path(pwd.getpwuid(os.getuid()).pw_dir).resolve():
        parser.error('HOME isolé requis')
    env = os.environ.copy()
    env['CODE_EXPLORER_HOME'] = str(home / 'ce-chat-contract')
    token = secrets.token_hex(32)
    env['CODE_EXPLORER_HTTP_TOKEN'] = token
    result = {'binary': str(binary), 'sha256': hashlib.sha256(binary.read_bytes()).hexdigest()}
    failures = []
    with tempfile.TemporaryDirectory(prefix='ce-chat-contract-', dir='/dev/shm') as folder:
        root = Path(folder)
        (root / 'api.py').write_text("def route():\n    return 'ok'\n")
        analyze = subprocess.run([str(binary), 'analyze', '.', '--skip-git', '--force'],
                                 cwd=root, env=env, capture_output=True, text=True, timeout=60)
        (output / 'analyze.log').write_text(analyze.stdout + analyze.stderr)
        if analyze.returncode:
            raise RuntimeError('analyse échouée, voir analyze.log')
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        command = [str(binary), 'serve-chat', '--repo', str(root), '--host', '127.0.0.1', '--port', str(port)]
        result['command'] = command
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def rpc(method, params):
            request = urllib.request.Request(f'http://127.0.0.1:{port}/mcp',
                data=json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params}).encode(),
                headers={'Authorization': f'Bearer {token}', 'Content-Type': 'application/json'})
            with opener.open(request, timeout=5) as response:
                return json.load(response)

        with (output / 'server.log').open('w') as log:
            child = subprocess.Popen(command, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 15
                while True:
                    try:
                        catalogue = rpc('tools/list', {})
                        break
                    except (urllib.error.URLError, TimeoutError):
                        if child.poll() is not None or time.monotonic() >= deadline:
                            raise RuntimeError('serve-chat indisponible, voir server.log')
                        time.sleep(0.05)
                (output / 'catalogue.json').write_text(json.dumps(catalogue, indent=2) + '\n')
                names = [tool['name'] for tool in catalogue['result']['tools']]
                result['published'] = names
                result['calls'] = {}
                if set(names) != ESSENTIAL:
                    failures.append(f'catalogue attendu : {len(ESSENTIAL)} outils essentiels ; obtenu : {len(names)}')
                for name in names:
                    data = rpc('tools/call', {'name': name, 'arguments': ARGUMENTS.get(name, {})})
                    (output / f'call-{name}.json').write_text(json.dumps(data, indent=2) + '\n')
                    ok = 'error' not in data and not data.get('result', {}).get('isError', False)
                    result['calls'][name] = {'ok': ok, 'error': data.get('error')}
                    if not ok:
                        failures.append(f'outil annoncé puis refusé : {name}')
                for name in ['find_cycles', 'get_complexity', 'list_endpoints']:
                    data = rpc('tools/call', {'name': name, 'arguments': {}})
                    (output / f'hidden-{name}.json').write_text(json.dumps(data, indent=2) + '\n')
                    if 'Unknown tool' not in data.get('error', {}).get('message', ''):
                        failures.append(f'outil hors profil non refusé : {name}')
            finally:
                if child.poll() is None:
                    child.send_signal(signal.SIGINT)
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
                result['server_stopped'] = child.poll() is not None
    result['fixtures_removed'] = not root.exists()
    result['failures'] = failures
    (output / 'summary.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps(result, ensure_ascii=False, indent=2))
    if failures:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
